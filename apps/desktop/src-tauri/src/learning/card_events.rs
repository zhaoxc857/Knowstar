use super::{
    QuestionView, grading,
    guide::{conflict, invalid},
    practice::question_get,
    review_api::*,
};
use crate::error::AppResult;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;
#[cfg(test)]
pub(super) mod tests;

pub(super) fn check_legacy(db: &Connection, id: &str) -> AppResult<()> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM rs_card_session WHERE question_id=?1)
 OR EXISTS(SELECT 1 FROM rs_guide_card WHERE question_id=?1)
 OR EXISTS(SELECT 1 FROM rs_retest WHERE question_id=?1 AND status IN ('reserved','started','done'))",
        [id], |r| r.get::<_, bool>(0),
    )? {
       return Err(conflict());
    }
    Ok(())
}

fn visible(db: &Connection, id: &str) -> AppResult<QuestionView> {
    if id.trim() != id
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM rs_retest WHERE question_id=? AND status='reserved')",
            [id],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(invalid());
    }
    question_get(db, id)
}

pub(super) fn snapshot(
    db: &Connection,
    q: &QuestionView,
    key: &str,
    sid: Option<&str>,
) -> AppResult<GuideCardState> {
    let mut state = GuideCardState {
        card_key: key.into(),
        question_id: q.id.clone(),
        session_id: None,
        attempt_id: None,
        status: "new".into(),
        assisted: false,
        grade_uncertain: false,
        score: None,
        source: None,
        feedback: None,
        answer_json: None,
        rubric: None,
        answer_key: None,
        explanation: None,
    };
    let mut stmt = db.prepare(
        "SELECT s.id,s.attempt_id,s.status,s.assisted,s.answer_json,a.score,a.grading_mode,a.feedback,
   EXISTS(SELECT 1 FROM rs_card_event WHERE session_id=s.id AND kind='reveal'),
   COALESCE((SELECT i.state='unknown' FROM rs_grade_item i
             WHERE i.attempt_id=s.attempt_id AND i.state IN ('unknown','done')
             ORDER BY i.rowid DESC LIMIT 1),0)
   FROM rs_card_session s LEFT JOIN attempt a ON a.id=s.attempt_id AND a.deleted_at IS NULL
   WHERE s.question_id=?1 AND (?2 IS NULL OR s.id=?2) AND (s.status<>'graded' OR a.id IS NOT NULL)
   ORDER BY s.status='graded',s.created_at DESC,s.rowid DESC LIMIT 1")?;
    let mut rows = stmt.query(params![q.id, sid])?;
    if let Some(row) = rows.next()? {
        state.session_id = row.get(0)?;
        state.attempt_id = row.get(1)?;
        state.status = row.get(2)?;
        state.assisted = row.get(3)?;
        // A claim expires all other outstanding quotes on this answer.
        // Compare receipt order even if the system clock moved backwards.
        state.grade_uncertain = !grading::is_objective_kind(&q.kind) && row.get(9)?;
        state.answer_json = row.get(4)?;
        state.score = row.get(5)?;
        state.source = row
            .get::<_, Option<String>>(6)?
            .map(|s| if s == "rubric" { "ai".into() } else { s });
        state.feedback = row
            .get::<_, Option<String>>(7)?
            .filter(|s| !s.trim().is_empty());
        if state.attempt_id.is_some() || row.get::<_, bool>(8)? {
            state.rubric = q.rubric.clone().filter(|s| !s.trim().is_empty());
            state.answer_key = Some(q.answer_key.clone()).filter(|s| !s.trim().is_empty());
            // Hints also mark a session as assisted. Only a submitted answer
            // or a reveal event in this session unlocks the worked solution.
            if state.answer_key.is_some() {
                state.explanation = q.explanation.clone().filter(|s| !s.trim().is_empty());
            }
        }
    } else if sid.is_some() {
        return Err(conflict());
    }
    Ok(state)
}

fn bindings(db: &Connection, id: &str) -> AppResult<Vec<(String, String)>> {
    let mut stmt = db.prepare(
        "SELECT g.card_key,g.question_id FROM rs_guide_card g JOIN artifact a ON a.id=g.artifact_id
 JOIN question q ON q.id=g.question_id AND q.course_id=a.course_id
 WHERE g.artifact_id=? AND g.purpose='selfTest' AND a.deleted_at IS NULL AND q.deleted_at IS NULL
 AND NOT EXISTS(SELECT 1 FROM rs_retest WHERE question_id=q.id AND status='reserved')
 ORDER BY g.rowid",
    )?;
    Ok(stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub(super) fn cards(db: &Connection, req: &ReviewGuideStateReq) -> AppResult<Vec<GuideCardState>> {
    let pairs = match (&req.artifact_id, &req.question_ids) {
        (Some(id), None) if !id.trim().is_empty() => bindings(db, id)?,
        (None, Some(ids))
            if ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len() =>
        {
            ids.iter().map(|id| (id.clone(), id.clone())).collect()
        }
        _ => return Err(invalid()),
    };
    pairs
        .into_iter()
        .map(|(key, id)| snapshot(db, &visible(db, &id)?, &key, None))
        .collect()
}

pub(super) struct Verdict<'a> {
    pub correct: bool,
    pub score: f64,
    pub feedback: &'a str,
    pub mode: &'a str,
    pub rubric: &'a str,
}
pub(super) fn grade(
    tx: &Transaction<'_>,
    q: &QuestionView,
    sid: &str,
    v: Verdict<'_>,
    now: i64,
) -> AppResult<()> {
    let (id, answer, when, status): (String, String, i64, String) = tx.query_row(
        "SELECT attempt_id,answer_json,submitted_at,status
         FROM rs_card_session WHERE id=? AND question_id=?",
        params![sid, q.id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if status == "submitted" {
        tx.execute(
            "INSERT INTO attempt(id,question_id,answer_json,is_correct,score,feedback,
                    grading_mode,rubric_breakdown_json,created_at,updated_at)
      VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                id, q.id, answer, v.correct, v.score, v.feedback, v.mode, v.rubric, when, now
            ],
        )?;
    } else if status != "graded"
        || v.mode != "rubric"
        || tx.execute(
            "UPDATE attempt SET score=?,is_correct=?,feedback=?,grading_mode='rubric',
                rubric_breakdown_json=?,updated_at=?
    WHERE id=? AND deleted_at IS NULL AND question_id=?",
            params![v.score, v.correct, v.feedback, v.rubric, now, id, q.id],
        )? != 1
    {
        return Err(conflict());
    }
    tx.execute(
        "UPDATE rs_card_session SET status='graded',updated_at=? WHERE id=?",
        params![now, sid],
    )?;
    let finished:Option<String>=tx.query_row(
        "UPDATE rs_retest SET status='done',updated_at=? WHERE question_id=? AND status='started'
         RETURNING batch_id",params![now,q.id],|r|r.get(0)).optional()?;
    if let Some(batch) = finished {
        super::plan_store::finish_retest(tx, &batch, now)?;
    }
    grading::reconcile_mistake(
        tx,
        q,
        &id,
        v.correct,
        grading::grade_language_is_zh(tx),
        now,
    )?;
    let payload = serde_json::json!({
        "mode":v.mode, "score":v.score, "correct":v.correct,
        "feedback":v.feedback, "rubric":serde_json::from_str::<serde_json::Value>(v.rubric)?
    });
    tx.execute(
        "INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
         VALUES(?,?,'grade',?,?)",
        params![Uuid::now_v7().to_string(), sid, payload.to_string(), now],
    )?;
    Ok(())
}

pub(super) fn record(
    tx: &Transaction<'_>,
    req: &ReviewAttemptEventReq,
    now: i64,
) -> AppResult<GuideCardState> {
    let q = visible(tx, &req.question_id)?;
    let key = match (&req.artifact_id, &req.card_key) {
        (Some(a), Some(k)) if bindings(tx, a)?.contains(&(k.clone(), q.id.clone())) => k,
        (None, None) => &q.id,
        _ => return Err(invalid()),
    };
    let sid = &req.session_id;
    let submit = req.kind == "submit";
    let self_grade = req.kind == "selfGrade";
    if sid.trim().is_empty()
        || req.event_id.trim().is_empty()
        || (!matches!(
            req.kind.as_str(),
            "read" | "hint" | "reveal" | "submit" | "selfGrade"
        ))
        || submit != req.answer_json.is_some()
        || self_grade != req.score.is_some()
        || req.score.is_some_and(|s| !(0.0..=1.0).contains(&s))
    {
        return Err(invalid());
    }
    if let Some(answer) = &req.answer_json {
        serde_json::from_str::<serde_json::Value>(answer)?;
        if grading::extract_answer_strings(answer).is_empty() {
            return Err(invalid());
        }
    }
    let digest =
        serde_json::json!({"digest":format!("{:x}",Sha256::digest(serde_json::to_vec(req)?))})
            .to_string();
    if let Some(old) = tx
        .query_row(
            "SELECT payload_json FROM rs_card_event WHERE event_id=?",
            [&req.event_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return if old == digest {
            snapshot(tx, &q, key, Some(sid))
        } else {
            Err(conflict())
        };
    }
    let session = tx
        .query_row(
            "SELECT question_id,status,answer_json FROM rs_card_session WHERE id=?",
            [sid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    if let Some((owner, status, answer)) = session {
        if owner != q.id || (self_grade && status != "submitted") {
            return Err(conflict());
        }
        if submit && status != "started" {
            return if answer == req.answer_json {
                // Remember the new id without adding another submit observation.
                tx.execute(
                    "INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
                     VALUES(?,?,'replay',?,?)",
                    params![req.event_id, sid, digest, now],
                )?;
                snapshot(tx, &q, key, Some(sid))
            } else {
                Err(conflict())
            };
        }
    } else {
        if self_grade
            || tx.execute(
                "INSERT OR IGNORE INTO rs_card_session(
                id,question_id,artifact_id,card_key,status,assisted,created_at,updated_at)
     VALUES(?,?,?,?,'started',0,?,?)",
                params![sid, q.id, req.artifact_id, req.card_key, now, now],
            )? != 1
        {
            return Err(conflict());
        }
    }
    tx.execute(
        "INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
         VALUES(?,?,?,?,?)",
        params![req.event_id, sid, req.kind, digest, now],
    )?;
    if let Some(answer) = &req.answer_json {
        let seq = tx.last_insert_rowid();
        if tx.execute(
            "UPDATE rs_card_session SET answer_json=?1,submitted_at=?2,attempt_id=?3,
                status='submitted',updated_at=?2,assisted=EXISTS(
                    SELECT 1 FROM rs_card_event WHERE session_id=?4
                    AND kind IN ('hint','reveal') AND seq<?5)
     WHERE id=?4 AND status='started'",
            params![answer, now, Uuid::now_v7().to_string(), sid, seq],
        )? != 1
        {
            return Err(conflict());
        }
        crate::learning_activity::events::submission(tx, sid);
        if grading::is_objective_kind(&q.kind) {
            let (correct, score, feedback) =
                grading::grade_objective_with_lang(&q, answer, grading::grade_language_is_zh(tx))?;
            grade(
                tx,
                &q,
                sid,
                Verdict {
                    correct,
                    score,
                    feedback: &feedback,
                    mode: "objective",
                    rubric: "[]",
                },
                now,
            )?;
        }
    } else if let Some(score) = req.score {
        grade(
            tx,
            &q,
            sid,
            Verdict {
                correct: score >= 0.8,
                score,
                feedback: "",
                mode: "self",
                rubric: "[]",
            },
            now,
        )?;
    } else if matches!(req.kind.as_str(), "hint" | "reveal") {
        tx.execute(
            "UPDATE rs_card_session SET assisted=1,updated_at=? WHERE id=? AND status='started'",
            params![now, sid],
        )?;
    }
    snapshot(tx, &q, key, Some(sid))
}
