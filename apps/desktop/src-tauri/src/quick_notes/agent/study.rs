//! One draft per operation. Use native review/variant relationships; grading,
//! attempts, mastery and review ratings are exclusively owned by their flows.
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{AppResult, Target, blocks, conflict, digest, invalid, repo};
use crate::learning::{mistakes, practice, review, visual::CardPageSource};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Item {
    front: String,
    back: String,
    mistake_id: Option<String>,
}

pub(super) struct Draft {
    item: Item,
    practice: bool,
    kp_id: Option<String>,
    material: Option<String>,
    pub(super) version: String,
}

impl Draft {
    pub(super) fn prepare(
        db: &Connection,
        target: &Target<'_>,
        plan: Option<&str>,
        mut item: Item,
        practice: bool,
    ) -> AppResult<Self> {
        blocks::validate_new(&item.front)?;
        blocks::validate_new(&item.back)?;
        item.front = item.front.trim().to_owned();
        item.back = item.back.trim().to_owned();
        let mut kp_id = None;
        let mut version = String::new();
        let mut material = target.material.map(str::to_owned);
        if let Some(id) = item.mistake_id.as_deref() {
            repo::valid_id(id)?;
            let source = mistakes::mistake_get_scoped(db, id, target.material)?;
            if source.course_id != target.course {
                return Err(invalid());
            }
            let question = source
                .question_id
                .as_deref()
                .map(|id| practice::question_get(db, id))
                .transpose()?;
            if let Some(ref q) = question
                && (q.course_id != target.course
                    || target
                        .material
                        .zip(q.material_id.as_deref())
                        .is_some_and(|(a, b)| a != b))
            {
                return Err(invalid());
            }
            // In course/plan views inherit only the native unambiguous file.
            // Otherwise a variant vanishes from the source file's mistake list.
            if material.is_none() {
                let owner = mistakes::MISTAKE_MATERIAL_SQL;
                material = db.query_row(
                    &format!(
                        "SELECT {owner} FROM mistake m
                        LEFT JOIN question q_raw ON q_raw.id=m.question_id
                        LEFT JOIN knowledge_point kp ON kp.id=m.kp_id AND kp.deleted_at IS NULL
                        WHERE m.id=?1 AND m.course_id=?2 AND m.deleted_at IS NULL"
                    ),
                    params![id, target.course],
                    |r| r.get(0),
                )?;
            }
            kp_id = source.kp_id.or_else(|| source.kp_ids.first().cloned());
            if let Some(kp) = kp_id.as_deref() && !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM knowledge_point k LEFT JOIN material m ON m.id=k.material_id
                   WHERE k.id=?1 AND k.course_id=?2 AND k.deleted_at IS NULL
                     AND (k.material_id IS NULL OR (m.course_id=?2 AND m.deleted_at IS NULL
                         AND (?3 IS NULL OR k.material_id=?3))))",
                params![kp, target.course, material], |r| r.get::<_, bool>(0),
            )? {
                return Err(invalid());
            }
            // A second independently proposed variant does not change the
            // original problem. Do not bind unrelated variant IDs or file paths.
            version = digest(&(
                source.id,
                source.updated_at,
                source.status,
                source.stem,
                source.error_reason,
                source.diagnosis,
                source.attempt_id,
                &kp_id,
                question,
            ))?;
        }
        if let Some(mid) = material.as_deref() {
            let doc = repo::source(db, mid)?;
            if doc.course_id != target.course {
                return Err(invalid());
            }
            version = digest(&(version, mid, doc.sha))?;
        }
        if let Some(pid) = plan {
            let updated = db.query_row(
                "SELECT updated_at FROM study_plan p WHERE id=?1 AND course_id=?2 AND deleted_at IS NULL
                  AND (NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id)
                    OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=p.id AND material_id=?3))",
                params![pid,target.course,material],|r|r.get::<_,i64>(0),
            ).optional()?.ok_or_else(invalid)?;
            version = digest(&(version, pid, updated))?;
        }
        Ok(Self {
            item,
            practice,
            kp_id,
            material,
            version,
        })
    }

    fn kind(&self) -> &'static str {
        if self.practice {
            "practice"
        } else {
            "flashcard"
        }
    }

    pub(super) fn changes(&self) -> Value {
        json!([{"id":"new","type":self.kind(),"before":null,
            "after":format!("{}\n\n{}",self.item.front,self.item.back)}])
    }

    pub(super) fn insert(
        self,
        tx: &Transaction<'_>,
        target: &Target<'_>,
        now: i64,
    ) -> AppResult<Value> {
        let kind = self.kind();
        let Item {
            front,
            back,
            mistake_id,
        } = self.item;
        let mut tags = vec!["workspace-agent".to_owned(), "unverified".to_owned()];
        if let Some(id) = &mistake_id {
            tags.push(format!("mistake:{id}"));
        }
        if let Some(page) = target.page {
            tags.push(format!("P{page}"));
        }
        let id = if self.practice {
            let saved = practice::insert_short_answer_in_tx(
                tx,
                practice::ShortAnswerDraft {
                    course: target.course,
                    material: self.material.as_deref(),
                    kp_id: self.kp_id.as_deref(),
                    mistake_id: mistake_id.as_deref(),
                    stem: &front,
                    answer: &back,
                    tags: &tags,
                },
                now,
            )?;
            if saved.stem != front
                || saved.answer_key != back
                || saved.tags != tags
                || saved.kp_id != self.kp_id
            {
                return Err(conflict());
            }
            saved.id
        } else {
            let input = review::CreateFlashcardInput {
                course_id: Some(target.course.to_owned()),
                material_id: self.material.clone(),
                plan_id: None,
                kp_id: self.kp_id,
                front,
                back,
                tags: Some(tags),
            };
            let source =
                target
                    .page
                    .zip(target.source.as_ref())
                    .map(|(page, src)| CardPageSource {
                        page,
                        source_hash: src.sha.clone(),
                    });
            let (card, review_id) = review::create_flashcard_in_tx(tx, input, source, now)?;
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM flashcard f JOIN review_card r ON r.flashcard_id=f.id
                 WHERE f.id=?1 AND r.id=?2 AND f.front=?3 AND f.back=?4 AND f.tags_json=?5
                   AND (SELECT page FROM flashcard_page WHERE flashcard_id=f.id) IS ?6)",
                params![
                    card.id,
                    review_id,
                    card.front,
                    card.back,
                    serde_json::to_string(&card.tags)?,
                    target.page
                ],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(conflict());
            }
            card.id
        };
        let snapshot = snapshot(tx, target.course, self.material.as_deref(), kind, &id)?
            .ok_or_else(conflict)?;
        Ok(
            json!({"refs":[{"type":kind,"id":id}],"snapshot":snapshot,"mistakeId":mistake_id,"materialId":self.material}),
        )
    }
}

// Capture all mutable fields, including native links, independent of the
// timestamp precision used by other editors. A dependent record disallows
// compensation even if it did not update the original question/card row.
const QUESTION: &str = "SELECT json_array(q.id,q.source,q.kind,q.difficulty,q.stem,q.answer_key,q.options_json,
    q.rubric,q.explanation,q.tags_json,q.source_task_id,q.section_id,q.created_at,q.updated_at,
    (SELECT json_group_array(json_array(kp_id,weight)) FROM question_kp WHERE question_id=q.id),
    (SELECT json_group_array(json_array(mistake_id,created_at)) FROM mistake_variant WHERE question_id=q.id))
    FROM question q WHERE q.id=?1 AND q.course_id=?2 AND q.material_id IS ?3 AND q.deleted_at IS NULL
      AND NOT EXISTS(SELECT 1 FROM attempt WHERE question_id=q.id)
      AND NOT EXISTS(SELECT 1 FROM mistake WHERE question_id=q.id)
      AND NOT EXISTS(SELECT 1 FROM rs_card_session WHERE question_id=q.id)
      AND NOT EXISTS(SELECT 1 FROM rs_guide_card WHERE question_id=q.id)
      AND NOT EXISTS(SELECT 1 FROM rs_retest WHERE question_id=q.id)
      AND NOT EXISTS(SELECT 1 FROM learning_evidence WHERE review_question_id=q.id)";
const CARD: &str = "SELECT json_array(f.id,f.kp_id,f.front,f.back,f.tags_json,f.source_task_id,
    f.created_at,f.updated_at,r.id,r.created_at,r.updated_at,r.due_at,p.material_id,p.source_hash,p.page)
    FROM flashcard f JOIN review_card r ON r.flashcard_id=f.id
    LEFT JOIN flashcard_page p ON p.flashcard_id=f.id
    WHERE f.id=?1 AND f.course_id=?2 AND f.material_id IS ?3 AND f.deleted_at IS NULL
      AND r.course_id=f.course_id AND r.kp_id IS f.kp_id AND r.front=f.front AND r.back=f.back
      AND r.deleted_at IS NULL AND r.state='new' AND r.reps=0 AND r.lapses=0
      AND r.last_review_at IS NULL AND r.stability=0 AND r.difficulty=0
      AND NOT EXISTS(SELECT 1 FROM review_card x WHERE x.flashcard_id=f.id AND x.id<>r.id)
      AND NOT EXISTS(SELECT 1 FROM review_log WHERE card_id=r.id)
      AND NOT EXISTS(SELECT 1 FROM figure_attempt WHERE card_id=r.id)
      AND NOT EXISTS(SELECT 1 FROM figure_card WHERE flashcard_id=f.id)";

fn snapshot(
    db: &Connection,
    course: &str,
    material: Option<&str>,
    kind: &str,
    id: &str,
) -> AppResult<Option<String>> {
    let sql = match kind {
        "practice" => QUESTION,
        "flashcard" => CARD,
        _ => return Err(invalid()),
    };
    db.query_row(sql, params![id, course, material], |r| {
        r.get::<_, String>(0)
    })
    .optional()?
    .as_ref()
    .map(digest)
    .transpose()
}

pub(super) fn undo(
    tx: &Transaction<'_>,
    target: &Target<'_>,
    receipt: &Value,
    now: i64,
    commit: bool,
) -> AppResult<bool> {
    let reference = &receipt["refs"][0];
    let kind = reference["type"].as_str().ok_or_else(invalid)?;
    let id = reference["id"].as_str().ok_or_else(invalid)?;
    let material = receipt["materialId"].as_str();
    if target.material.is_some() && target.material != material {
        return Ok(false);
    }
    if let Some(mid) = material
        && repo::source(tx, mid)?.course_id != target.course
    {
        return Ok(false);
    }
    if snapshot(tx, target.course, material, kind, id)?
        .is_none_or(|value| receipt["snapshot"] != value)
    {
        return Ok(false);
    }
    if !commit {
        return Ok(true);
    }
    if kind == "practice" {
        practice::question_delete_at(tx, id, now)?;
        if let Some(mistake) = receipt["mistakeId"].as_str()
            && tx.execute(
                "DELETE FROM mistake_variant WHERE mistake_id=?1 AND question_id=?2",
                params![mistake, id],
            )? != 1
        {
            return Err(conflict());
        }
    } else if tx.execute(
        "UPDATE review_card SET deleted_at=?1,updated_at=?1 WHERE flashcard_id=?2 AND deleted_at IS NULL",
        params![now, id],
    )? != 1 || tx.execute(
        "UPDATE flashcard SET deleted_at=?1,updated_at=?1 WHERE id=?2 AND deleted_at IS NULL",
        params![now, id],
    )? != 1 {
        return Err(conflict());
    }
    if snapshot(tx, target.course, material, kind, id)?.is_some() {
        return Err(conflict());
    }
    Ok(true)
}
