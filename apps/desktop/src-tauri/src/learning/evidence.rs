use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LearningEvidenceSource {
    Attempt,
    Teachback,
    Scaffolding,
    Transfer,
    Review,
}

impl LearningEvidenceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Attempt => "attempt",
            Self::Teachback => "teachback",
            Self::Scaffolding => "scaffolding",
            Self::Transfer => "transfer",
            Self::Review => "review",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "attempt" => Ok(Self::Attempt),
            "teachback" => Ok(Self::Teachback),
            "scaffolding" => Ok(Self::Scaffolding),
            "transfer" => Ok(Self::Transfer),
            "review" => Ok(Self::Review),
            other => Err(AppError::db(format!(
                "Unknown learning_evidence source_kind: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningEvidenceInput {
    pub kp_id: String,
    pub source_kind: LearningEvidenceSource,
    pub score: f64,
    #[serde(default)]
    pub difficulty_weight: Option<f64>,
    #[serde(default)]
    pub hints_used: Option<i64>,
    #[serde(default)]
    pub confidence: Option<i64>,
    #[serde(default)]
    pub metadata_json: Option<String>,
    #[serde(default)]
    pub created_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LearningEvidenceRecord {
    pub id: String,
    pub kp_id: String,
    pub source_kind: LearningEvidenceSource,
    pub score: f64,
    pub difficulty_weight: f64,
    pub hints_used: i64,
    pub confidence: Option<i64>,
    pub metadata_json: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KpEvidenceSummary {
    pub kp_id: String,
    pub total_count: i64,
    pub teachback_count: i64,
    pub transfer_count: i64,
    pub scaffolding_count: i64,
    pub attempt_count: i64,
    pub review_count: i64,
    pub latest_score: Option<f64>,
    pub weighted_avg_score: Option<f64>,
    pub effective_weighted_avg_score: Option<f64>,
    pub avg_hints_used: Option<f64>,
    pub latest_confidence: Option<i64>,
    pub last_recorded_at: Option<i64>,
}

/// Apply a fair, smooth hint discount to evidence scores.
///
/// - `scaffolding`: exponential decay `0.85^hints` (capped at 6 hints, floor ~0.377) so
///   heavily guided solutions still grant positive learning credit without falsely claiming
///   independent mastery.
/// - Other sources (`teachback`, `transfer`, `attempt`, `review`): mild `0.92^hints` discount
///   only when `hints_used > 0`.
pub fn effective_evidence_score(
    source_kind: LearningEvidenceSource,
    raw_score: f64,
    hints_used: i64,
) -> f64 {
    let clamped = raw_score.clamp(0.0, 1.0);
    let hints = hints_used.max(0);
    if hints == 0 {
        return clamped;
    }
    let multiplier = match source_kind {
        LearningEvidenceSource::Scaffolding => 0.85_f64.powi(hints.min(6) as i32),
        LearningEvidenceSource::Teachback
        | LearningEvidenceSource::Transfer
        | LearningEvidenceSource::Attempt
        | LearningEvidenceSource::Review => 0.92_f64.powi(hints.min(5) as i32),
    };
    (clamped * multiplier).clamp(0.0, 1.0)
}

/// Relative pedagogical weight of each evidence source when aggregating mastery.
pub fn evidence_source_weight(source_kind: LearningEvidenceSource) -> f64 {
    match source_kind {
        LearningEvidenceSource::Transfer => 1.3,
        LearningEvidenceSource::Teachback => 1.2,
        LearningEvidenceSource::Attempt => 1.0,
        LearningEvidenceSource::Review => 0.9,
        LearningEvidenceSource::Scaffolding => 0.8,
    }
}

fn map_evidence_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LearningEvidenceRecord> {
    let kind_raw: String = row.get(2)?;
    let source_kind = LearningEvidenceSource::from_db(&kind_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            2,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    Ok(LearningEvidenceRecord {
        id: row.get(0)?,
        kp_id: row.get(1)?,
        source_kind,
        score: row.get(3)?,
        difficulty_weight: row.get(4)?,
        hints_used: row.get(5)?,
        confidence: row.get::<_, Option<i64>>(6)?.map(|c| c.clamp(1, 5)),
        metadata_json: row.get(7)?,
        created_at: row.get(8)?,
    })
}

pub fn record_learning_evidence(
    conn: &Connection,
    input: LearningEvidenceInput,
) -> AppResult<LearningEvidenceRecord> {
    let kp_id = input.kp_id.trim();
    if kp_id.is_empty() {
        return Err(AppError::invalid_input("kpId cannot be empty"));
    }

    let kp_exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL)",
            [kp_id],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !kp_exists {
        return Err(AppError::invalid_input(format!(
            "Knowledge point not found: {kp_id}"
        )));
    }

    if !input.score.is_finite() {
        return Err(AppError::invalid_input("score must be a finite number"));
    }
    let score = input.score.clamp(0.0, 1.0);

    let difficulty_weight = input.difficulty_weight.unwrap_or(1.0);
    if !difficulty_weight.is_finite() || difficulty_weight <= 0.0 {
        return Err(AppError::invalid_input(
            "difficultyWeight must be a finite positive number",
        ));
    }

    let hints_used = input.hints_used.unwrap_or(0);
    if hints_used < 0 {
        return Err(AppError::invalid_input("hintsUsed cannot be negative"));
    }
    let confidence = input.confidence.map(|c| c.clamp(1, 5));

    let metadata_json = match input.metadata_json {
        Some(raw) if !raw.trim().is_empty() => {
            let trimmed = raw.trim();
            serde_json::from_str::<serde_json::Value>(trimmed).map_err(|e| {
                AppError::json_invalid(format!("Invalid learning_evidence metadata_json: {e}"))
            })?;
            trimmed.to_string()
        }
        _ => "{}".to_string(),
    };

    let id = Uuid::now_v7().to_string();
    let created_at = input.created_at.unwrap_or_else(now_millis);

    conn.execute(
        "INSERT INTO learning_evidence (
            id, kp_id, source_kind, score, difficulty_weight, hints_used,
            confidence, metadata_json, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            &id,
            kp_id,
            input.source_kind.as_str(),
            score,
            difficulty_weight,
            hints_used,
            confidence,
            &metadata_json,
            created_at
        ],
    )?;

    Ok(LearningEvidenceRecord {
        id,
        kp_id: kp_id.to_string(),
        source_kind: input.source_kind,
        score,
        difficulty_weight,
        hints_used,
        confidence,
        metadata_json,
        created_at,
    })
}

pub fn list_learning_evidence_for_kp(
    conn: &Connection,
    kp_id: &str,
    limit: Option<usize>,
) -> AppResult<Vec<LearningEvidenceRecord>> {
    let trimmed = kp_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("kpId cannot be empty"));
    }

    let mut out = Vec::new();
    if let Some(lim) = limit {
        let mut stmt = conn.prepare(
            "SELECT id, kp_id, source_kind, score, difficulty_weight, hints_used,
                    confidence, metadata_json, created_at
             FROM learning_evidence
             WHERE kp_id = ?1
             ORDER BY created_at DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![trimmed, lim as i64], map_evidence_row)?;
        for row in rows {
            out.push(row?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, kp_id, source_kind, score, difficulty_weight, hints_used,
                    confidence, metadata_json, created_at
             FROM learning_evidence
             WHERE kp_id = ?1
             ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([trimmed], map_evidence_row)?;
        for row in rows {
            out.push(row?);
        }
    }

    Ok(out)
}

pub fn summarize_kp_evidence(conn: &Connection, kp_id: &str) -> AppResult<KpEvidenceSummary> {
    let trimmed = kp_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("kpId cannot be empty"));
    }

    let records = list_learning_evidence_for_kp(conn, trimmed, None)?;
    if records.is_empty() {
        return Ok(KpEvidenceSummary {
            kp_id: trimmed.to_string(),
            total_count: 0,
            teachback_count: 0,
            transfer_count: 0,
            scaffolding_count: 0,
            attempt_count: 0,
            review_count: 0,
            latest_score: None,
            weighted_avg_score: None,
            effective_weighted_avg_score: None,
            avg_hints_used: None,
            latest_confidence: None,
            last_recorded_at: None,
        });
    }

    let mut teachback_count = 0i64;
    let mut transfer_count = 0i64;
    let mut scaffolding_count = 0i64;
    let mut attempt_count = 0i64;
    let mut review_count = 0i64;
    let mut raw_weighted_sum = 0.0_f64;
    let mut eff_weighted_sum = 0.0_f64;
    let mut weight_sum = 0.0_f64;
    let mut hints_sum = 0i64;

    let latest_score = Some(records[0].score);
    let last_recorded_at = Some(records[0].created_at);
    let latest_confidence = records.iter().find_map(|r| r.confidence);

    for rec in &records {
        match rec.source_kind {
            LearningEvidenceSource::Teachback => teachback_count += 1,
            LearningEvidenceSource::Transfer => transfer_count += 1,
            LearningEvidenceSource::Scaffolding => scaffolding_count += 1,
            LearningEvidenceSource::Attempt => attempt_count += 1,
            LearningEvidenceSource::Review => review_count += 1,
        }
        let w = rec.difficulty_weight * evidence_source_weight(rec.source_kind);
        let eff = effective_evidence_score(rec.source_kind, rec.score, rec.hints_used);
        raw_weighted_sum += rec.score * w;
        eff_weighted_sum += eff * w;
        weight_sum += w;
        hints_sum += rec.hints_used;
    }

    let total_count = records.len() as i64;
    let weighted_avg_score = if weight_sum > 0.0 {
        Some((raw_weighted_sum / weight_sum).clamp(0.0, 1.0))
    } else {
        None
    };
    let effective_weighted_avg_score = if weight_sum > 0.0 {
        Some((eff_weighted_sum / weight_sum).clamp(0.0, 1.0))
    } else {
        None
    };
    let avg_hints_used = Some(hints_sum as f64 / total_count as f64);

    Ok(KpEvidenceSummary {
        kp_id: trimmed.to_string(),
        total_count,
        teachback_count,
        transfer_count,
        scaffolding_count,
        attempt_count,
        review_count,
        latest_score,
        weighted_avg_score,
        effective_weighted_avg_score,
        avg_hints_used,
        latest_confidence,
        last_recorded_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::materials::course_create;

    fn seed_kp(conn: &Connection) -> String {
        let now = now_millis();
        let course = course_create(conn, "Evidence Course", None).unwrap();
        let kp_id = "kp_ev_1".to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, 'Bayes Theorem', 'Conditional probability inversion', ?3, ?3)",
            params![&kp_id, course.id, now],
        )
        .unwrap();
        kp_id
    }

    #[test]
    fn record_list_and_summarize_learning_evidence_roundtrip() {
        let conn = open_memory().unwrap();
        let kp_id = seed_kp(&conn);
        let now = now_millis();

        let empty = summarize_kp_evidence(&conn, &kp_id).unwrap();
        assert_eq!(empty.total_count, 0);
        assert!(empty.latest_score.is_none());

        let r1 = record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: kp_id.clone(),
                source_kind: LearningEvidenceSource::Scaffolding,
                score: 0.9,
                difficulty_weight: Some(1.0),
                hints_used: Some(2),
                confidence: Some(3),
                metadata_json: Some("{\"steps\":4}".to_string()),
                created_at: Some(now - 5_000),
            },
        )
        .unwrap();

        let r2 = record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: kp_id.clone(),
                source_kind: LearningEvidenceSource::Teachback,
                score: 0.95,
                difficulty_weight: Some(1.2),
                hints_used: Some(0),
                confidence: Some(5),
                metadata_json: None,
                created_at: Some(now),
            },
        )
        .unwrap();

        let listed = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, r2.id);
        assert_eq!(listed[1].id, r1.id);

        let limited = list_learning_evidence_for_kp(&conn, &kp_id, Some(1)).unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].id, r2.id);

        let summary = summarize_kp_evidence(&conn, &kp_id).unwrap();
        assert_eq!(summary.total_count, 2);
        assert_eq!(summary.scaffolding_count, 1);
        assert_eq!(summary.teachback_count, 1);
        assert_eq!(summary.latest_score, Some(0.95));
        assert_eq!(summary.latest_confidence, Some(5));
        assert!((summary.avg_hints_used.unwrap() - 1.0).abs() < 1e-6);
        assert!(
            summary.effective_weighted_avg_score.unwrap() < summary.weighted_avg_score.unwrap(),
            "hints discount must make effective score lower than raw score"
        );
    }

    #[test]
    fn hints_discount_monotonically_reduces_scaffolding_score() {
        let h0 = effective_evidence_score(LearningEvidenceSource::Scaffolding, 1.0, 0);
        let h1 = effective_evidence_score(LearningEvidenceSource::Scaffolding, 1.0, 1);
        let h2 = effective_evidence_score(LearningEvidenceSource::Scaffolding, 1.0, 2);
        let h4 = effective_evidence_score(LearningEvidenceSource::Scaffolding, 1.0, 4);
        assert!((h0 - 1.0).abs() < 1e-6);
        assert!(h0 > h1 && h1 > h2 && h2 > h4);
        assert!(h4 > 0.35, "discount should remain fair and non-zero");
    }

    #[test]
    fn rejects_invalid_inputs_and_missing_kp() {
        let conn = open_memory().unwrap();
        let kp_id = seed_kp(&conn);

        assert!(
            record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: "kp_nonexistent".to_string(),
                    source_kind: LearningEvidenceSource::Transfer,
                    score: 0.8,
                    difficulty_weight: None,
                    hints_used: None,
                    confidence: None,
                    metadata_json: None,
                    created_at: None,
                },
            )
            .is_err()
        );

        assert!(
            record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: kp_id.clone(),
                    source_kind: LearningEvidenceSource::Transfer,
                    score: 0.8,
                    difficulty_weight: Some(-1.0),
                    hints_used: None,
                    confidence: None,
                    metadata_json: None,
                    created_at: None,
                },
            )
            .is_err()
        );

        let clamped_low = record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: kp_id.clone(),
                source_kind: LearningEvidenceSource::Transfer,
                score: 1.5,
                difficulty_weight: Some(1.0),
                hints_used: Some(0),
                confidence: Some(-4),
                metadata_json: None,
                created_at: None,
            },
        )
        .unwrap();
        assert_eq!(clamped_low.score, 1.0);
        assert_eq!(clamped_low.confidence, Some(1));

        let clamped_high = record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id,
                source_kind: LearningEvidenceSource::Transfer,
                score: -0.3,
                difficulty_weight: Some(1.0),
                hints_used: Some(0),
                confidence: Some(99),
                metadata_json: None,
                created_at: None,
            },
        )
        .unwrap();
        assert_eq!(clamped_high.score, 0.0);
        assert_eq!(clamped_high.confidence, Some(5));
    }
}
