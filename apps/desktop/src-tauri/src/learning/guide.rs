use crate::error::{AppError, AppResult};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};

#[cfg(test)]
pub(super) mod tests;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideCardSeed {
    pub card_key: String,
    pub material_id: Option<String>,
    pub section_id: Option<String>,
    pub kp_ids: Vec<String>,
    pub kind: String,
    pub difficulty: String,
    pub stem: String,
    pub options: Vec<String>,
    pub answer_key: String,
    pub rubric: Option<String>,
    pub explanation: Option<String>,
    pub purpose: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardRef {
    pub card_key: String,
    pub question_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonalAttempt {
    pub attempt_id: String,
    pub question_id: String,
    pub section_id: String,
    pub stem: String,
    pub answer_json: String,
    pub source: String,
    pub score: f64,
    pub created_at: i64,
}

use crate::db::now_millis;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub(super) fn invalid() -> AppError {
    AppError::new("review_scope_invalid", "")
}
pub(super) fn conflict() -> AppError {
    AppError::new("review_request_conflict", "")
}

impl GuideCardSeed {
    pub(super) fn fingerprint(&self, course: &str) -> AppResult<String> {
        let mut ids = self.kp_ids.clone();
        ids.sort();
        ids.dedup();
        let bytes = serde_json::to_vec(&(
            course,
            &self.material_id,
            ids,
            &self.kind,
            self.stem.replace("\r\n", "\n"),
            &self.options,
            &self.answer_key,
            &self.rubric,
        ))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub(super) fn validate(&self, db: &Connection, course: &str) -> AppResult<()> {
        if self.card_key.trim().is_empty()
            || self.kp_ids.is_empty()
            || self.stem.trim().is_empty()
            || self.answer_key.trim().is_empty()
            || !matches!(self.purpose.as_str(), "selfTest" | "retest")
            || !matches!(
                self.kind.as_str(),
                "mcq"
                    | "tf"
                    | "single_choice"
                    | "multi_choice"
                    | "fill_blank"
                    | "short_answer"
                    | "calculation"
                    | "proof"
            )
            || !matches!(
                self.difficulty.as_str(),
                "basic" | "intermediate" | "challenge"
            )
            || (matches!(self.kind.as_str(), "mcq" | "single_choice" | "multi_choice")
                && self.options.len() < 2)
            || self.options.iter().any(|s| s.trim().is_empty())
        {
            return Err(invalid());
        }
        let valid:bool=db.query_row("SELECT
          (?1 IS NULL OR EXISTS(SELECT 1 FROM material WHERE id=?1 AND course_id=?3 AND deleted_at IS NULL))
          AND (?2 IS NULL OR EXISTS(SELECT 1 FROM section WHERE id=?2 AND material_id=?1))
          AND NOT EXISTS(SELECT 1 FROM json_each(?4) j LEFT JOIN knowledge_point k ON k.id=j.value
            LEFT JOIN material m ON m.id=k.material_id
            WHERE k.id IS NULL OR k.deleted_at IS NOT NULL OR k.course_id<>?3
              OR (k.material_id IS NOT NULL AND (m.course_id<>?3 OR m.deleted_at IS NOT NULL OR (?1 IS NOT NULL AND m.id<>?1)))
              OR (k.section_id IS NOT NULL AND NOT EXISTS(
                  SELECT 1 FROM section s JOIN material sm ON sm.id=s.material_id
                  WHERE s.id=k.section_id AND sm.course_id=?3 AND sm.deleted_at IS NULL AND (?1 IS NULL OR sm.id=?1))))",
          params![self.material_id,self.section_id,course,serde_json::to_string(&self.kp_ids)?],|r|r.get(0))?;
        if !valid {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn insert(&self, tx: &Transaction<'_>, course: &str, now: i64) -> AppResult<String> {
        let id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO question(id,course_id,material_id,section_id,source,kind,difficulty,stem,
          options_json,answer_key,rubric,explanation,created_at,updated_at)
          VALUES(?1,?2,?3,?4,'ai',?5,?6,?7,?8,?9,?10,?11,?12,?12)",
            params![
                id,
                course,
                self.material_id,
                self.section_id,
                self.kind,
                self.difficulty,
                self.stem,
                serde_json::to_string(&self.options)?,
                self.answer_key,
                self.rubric,
                self.explanation,
                now
            ],
        )?;
        tx.execute("INSERT INTO question_kp(question_id,kp_id) SELECT DISTINCT ?1,value FROM json_each(?2)",
          params![id,serde_json::to_string(&self.kp_ids)?])?;
        Ok(id)
    }
}

// Reconstruct identities from authoritative fields, including ordinary bank
// questions. An old/stale guide fingerprint alone cannot prove equivalence.
pub(super) struct Existing {
    pub id: String,
    pub seed: GuideCardSeed,
    pub reserved: bool,
    pub mapped: bool,
    pub deleted: bool,
}
pub(super) fn catalog(db: &Connection, course: &str) -> AppResult<Vec<Existing>> {
    let mut stmt = db.prepare(
        "SELECT q.id,q.material_id,q.section_id,q.kind,q.difficulty,q.stem,
      q.options_json,q.answer_key,q.rubric,q.explanation,
      (SELECT json_group_array(kp_id) FROM question_kp WHERE question_id=q.id),
      EXISTS(SELECT 1 FROM rs_retest r WHERE r.question_id=q.id AND r.status='reserved'),
      EXISTS(SELECT 1 FROM rs_guide_card g WHERE g.question_id=q.id),
      q.deleted_at IS NOT NULL FROM question q WHERE q.course_id=? ORDER BY q.created_at,q.id",
    )?;
    let mut result = Vec::new();
    let mut rows = stmt.query([course])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let Ok(options) = serde_json::from_str(&row.get::<_, String>(6)?) else {
            if row.get::<_, bool>(12)? && !row.get::<_, bool>(13)? {
                return Err(conflict());
            }
            continue;
        };
        let seed = GuideCardSeed {
            card_key: id.clone(),
            material_id: row.get(1)?,
            section_id: row.get(2)?,
            kp_ids: serde_json::from_str(&row.get::<_, String>(10)?)?,
            kind: row.get(3)?,
            difficulty: row.get(4)?,
            stem: row.get(5)?,
            options,
            answer_key: row.get(7)?,
            rubric: row.get(8)?,
            explanation: row.get(9)?,
            purpose: "selfTest".into(),
        };
        result.push(Existing {
            id,
            seed,
            reserved: row.get(11)?,
            mapped: row.get(12)?,
            deleted: row.get(13)?,
        });
    }
    Ok(result)
}

pub(crate) fn refresh_moved_fingerprints(
    tx: &Transaction<'_>,
    material_id: &str,
    course_id: &str,
) -> AppResult<()> {
    for item in catalog(tx, course_id)?
        .into_iter()
        .filter(|item| item.mapped && !item.deleted)
    {
        if item.seed.material_id.as_deref() != Some(material_id)
            && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM question q LEFT JOIN section s ON s.id=q.section_id
           LEFT JOIN question_kp x ON x.question_id=q.id LEFT JOIN knowledge_point k ON k.id=x.kp_id
           LEFT JOIN section ks ON ks.id=k.section_id WHERE q.id=?1 AND (s.material_id=?2 OR k.material_id=?2 OR ks.material_id=?2))",
                params![item.id, material_id],
                |r| r.get::<_, bool>(0),
            )?
        {
            continue;
        }
        item.seed.validate(tx, course_id).map_err(|_| conflict())?;
        tx.execute(
            "UPDATE rs_guide_card SET fingerprint=? WHERE question_id=?",
            params![item.seed.fingerprint(course_id)?, item.id],
        )?;
    }
    Ok(())
}

pub fn bind_questions(
    tx: &Transaction<'_>,
    artifact_id: &str,
    course_id: &str,
    cards: &[GuideCardSeed],
) -> AppResult<Vec<CardRef>> {
    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM artifact a JOIN course c ON a.course_id=c.id
      WHERE a.id=?1 AND a.course_id=?2 AND a.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2
      AND (a.material_id IS NULL OR EXISTS(SELECT 1 FROM material m WHERE m.id=a.material_id AND m.course_id=c.id AND m.deleted_at IS NULL)))",
      params![artifact_id,course_id],|r|r.get::<_,bool>(0))?{return Err(invalid())}
    let mut keys = HashSet::new();
    let mut existing = HashMap::<String, Vec<Existing>>::new();
    for item in catalog(tx, course_id)? {
        existing
            .entry(item.seed.fingerprint(course_id)?)
            .or_default()
            .push(item);
    }
    let mut seen = HashMap::new();
    let mut prepared = Vec::new();
    for s in cards {
        s.validate(tx, course_id)?;
        let hidden = s.purpose == "retest";
        let fp = s.fingerprint(course_id)?;
        if !keys.insert(&s.card_key) || tx.query_row("SELECT EXISTS(SELECT 1 FROM rs_guide_card WHERE artifact_id=?1 AND card_key=?2)
          OR EXISTS(SELECT 1 FROM artifact WHERE id=?1 AND material_id IS NOT NULL AND material_id IS NOT ?3)",
          params![artifact_id,s.card_key,s.material_id],|r|r.get::<_,bool>(0))?
          || seen.insert(fp.clone(),hidden).is_some_and(|prev|prev||hidden){return Err(conflict())}
        let known = existing.get(&fp).map(Vec::as_slice).unwrap_or_default();
        if known.iter().any(|x| hidden || x.reserved) {
            return Err(conflict());
        }
        let matched = known
            .iter()
            .find(|x| x.mapped && !x.deleted && x.seed.section_id == s.section_id);
        prepared.push((s, fp, matched.map(|x| x.id.clone())));
    }
    let now = now_millis();
    let mut out = Vec::new();
    let mut inserted = HashMap::new();
    for (s, fp, id) in prepared {
        let key = (fp.clone(), s.section_id.clone());
        let question_id = match id.or_else(|| inserted.get(&key).cloned()) {
            Some(id) => id,
            None => {
                let id = s.insert(tx, course_id, now)?;
                inserted.insert(key, id.clone());
                id
            }
        };
        tx.execute("INSERT INTO rs_guide_card(artifact_id,card_key,question_id,fingerprint,purpose) VALUES(?,?,?,?,?)",
          params![artifact_id,s.card_key,question_id,fp,s.purpose])?;
        if s.purpose == "retest" {
            tx.execute("INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,status,updated_at) VALUES(?,?,?,?,?,'reserved',?)",
              params![Uuid::now_v7().to_string(),Uuid::now_v7().to_string(),course_id,s.kp_ids[0],question_id,now])?;
        }
        out.push(CardRef {
            card_key: s.card_key.clone(),
            question_id,
        });
    }
    Ok(out)
}

pub fn attempts_for_sections(
    conn: &Connection,
    course_id: &str,
    section_ids: &[String],
) -> AppResult<Vec<PersonalAttempt>> {
    if section_ids.is_empty() {
        return Ok(vec![]);
    }
    // Authorize the entire provenance before selecting sensitive columns.
    let mut stmt=conn.prepare("
      WITH allowed AS (
        SELECT s.id FROM section s JOIN material m ON m.id=s.material_id
        WHERE m.course_id=?1 AND m.deleted_at IS NULL AND s.id IN (SELECT value FROM json_each(?2))
      ), candidates AS (
        SELECT q.id,q.section_id FROM question q JOIN course c ON c.id=q.course_id
        WHERE c.id=?1 AND c.deleted_at IS NULL AND c.is_implicit<>2 AND q.deleted_at IS NULL
        AND (q.material_id IS NULL OR EXISTS(SELECT 1 FROM material m WHERE m.id=q.material_id AND m.course_id=?1 AND m.deleted_at IS NULL))
        AND (q.section_id IS NULL OR EXISTS(SELECT 1 FROM section s WHERE s.id=q.section_id
            AND (q.material_id IS NULL OR s.material_id=q.material_id)))
        AND NOT EXISTS(SELECT 1 FROM question_kp x JOIN knowledge_point k ON k.id=x.kp_id
          LEFT JOIN material m ON m.id=k.material_id LEFT JOIN section ks ON ks.id=k.section_id
          LEFT JOIN knowledge_point_chunk kc ON kc.kp_id=k.id LEFT JOIN chunk ch ON ch.id=kc.chunk_id
          LEFT JOIN section cs ON cs.id=ch.section_id
          WHERE x.question_id=q.id AND
           (k.course_id<>?1 OR k.deleted_at IS NOT NULL OR m.deleted_at IS NOT NULL OR m.course_id<>?1
           OR (k.material_id IS NOT NULL AND k.section_id IS NOT NULL AND k.material_id IS NOT ks.material_id)
           OR (kc.chunk_id IS NOT NULL AND (ch.section_id IS NULL OR cs.material_id IS NOT ch.material_id))))
        AND NOT EXISTS(SELECT 1 FROM rs_retest r WHERE r.question_id=q.id AND r.status='reserved')
      ), provenance AS (
        SELECT id,section_id FROM candidates
        UNION ALL SELECT q.id,k.section_id FROM candidates q JOIN question_kp x ON x.question_id=q.id JOIN knowledge_point k ON k.id=x.kp_id
        UNION ALL SELECT q.id,c.section_id FROM candidates q JOIN question_kp x ON x.question_id=q.id
          JOIN knowledge_point_chunk kc ON kc.kp_id=x.kp_id JOIN chunk c ON c.id=kc.chunk_id
      ), authorized AS (
        SELECT p.id,min(p.section_id) AS sid FROM provenance p LEFT JOIN allowed a ON p.section_id=a.id
        WHERE p.section_id IS NOT NULL GROUP BY p.id HAVING count(*)=count(a.id)
      )
      SELECT a.id,q.id,s.sid,q.stem,a.answer_json,a.grading_mode,a.score,a.created_at FROM authorized s
      JOIN question q ON s.id=q.id JOIN attempt a ON a.question_id=q.id WHERE a.deleted_at IS NULL ORDER BY a.created_at,a.id")?;
    Ok(stmt
        .query_map(
            params![course_id, serde_json::to_string(section_ids)?],
            |r| {
                Ok(PersonalAttempt {
                    attempt_id: r.get(0)?,
                    question_id: r.get(1)?,
                    section_id: r.get(2)?,
                    stem: r.get(3)?,
                    answer_json: r.get(4)?,
                    source: r.get(5)?,
                    score: r.get(6)?,
                    created_at: r.get(7)?,
                })
            },
        )?
        .collect::<Result<Vec<_>, _>>()?)
}
