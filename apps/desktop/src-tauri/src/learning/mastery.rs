mod guidance;
mod profile;
mod root_cause;
pub(crate) use root_cause::{RootCause, root_cause_summary};
pub(crate) use profile::LearningProfile;
pub(crate) use guidance::Guidance;
use guidance::RecentWork;
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::Serialize;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::evidence::{
    LearningEvidenceSource, effective_evidence_score, evidence_source_weight,
};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KpMasteryMetric {
    pub kp_id: String,
    pub course_id: String,
    pub title: String,
    pub summary: String,
    pub difficulty: i32,
    pub importance: i32,
    pub mastery_score: f64,
    pub mastery_pct: i64,
    pub tier: String,
    pub attempt_count: i64,
    pub accuracy: Option<f64>,
    pub open_mistake_count: i64,
    pub due_card_count: i64,
    pub chunk_ids: Vec<String>,
    pub(crate) guidance: Guidance,
    pub(crate) profile: LearningProfile,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) root_causes: Vec<RootCause>,
    #[serde(skip)]
    pub(crate) section_ids: HashSet<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeGraphNode {
    pub course_id: String,
    pub id: String,
    pub title: String,
    pub summary: String,
    pub difficulty: i32,
    pub importance: i32,
    pub mastery_score: f64,
    pub tier: String,
    pub attempt_count: i64,
    pub accuracy: Option<f64>,
    pub open_mistake_count: i64,
    pub due_card_count: i64,
    pub chunk_ids: Vec<String>,
    practice_insight: profile::PracticeInsight,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeGraphEdge {
    pub from_id: String,
    pub to_id: String,
    pub strength: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgeGraph {
    pub course_id: String,
    pub nodes: Vec<KnowledgeGraphNode>,
    pub edges: Vec<KnowledgeGraphEdge>,
}

const ATTEMPT_RECENCY_HALF_LIFE_DAYS: f64 = 14.0;
const BASIC_ONLY_ATTEMPT_CAP: f64 = 0.75;
const SCAFFOLDING_ONLY_EVIDENCE_CAP: f64 = 0.72;
const PREREQ_GATED_MAX_SCORE: f64 = 0.75;
const SQLITE_IN_BATCH_SIZE: usize = 200;

pub fn tier_for_score(score: f64) -> &'static str {
    if score >= 0.78 {
        "mastered"
    } else if score >= 0.45 {
        "learning"
    } else {
        "weak"
    }
}

fn attempt_difficulty_weight(difficulty: &str) -> f64 {
    match difficulty.trim().to_ascii_lowercase().as_str() {
        "basic" | "easy" => 0.7,
        "intermediate" | "medium" => 1.0,
        "challenge" | "hard" => 1.3,
        _ => 1.0,
    }
}

fn attempt_recency_weight(now_ms: i64, created_at: i64) -> f64 {
    let age_days = ((now_ms - created_at).max(0) as f64) / 86_400_000.0;
    0.5_f64.powf(age_days / ATTEMPT_RECENCY_HALF_LIFE_DAYS)
}

#[derive(Default)]
struct AttemptAccumulator {
    recent_work: RecentWork,
    history: profile::ProfileBuilder,
    count: i64,
    weighted_score_sum: f64,
    weight_sum: f64,
    has_non_basic: bool,
}

#[derive(Default)]
struct EvidenceAccumulator {
    count: i64,
    weighted_score_sum: f64,
    weight_sum: f64,
    has_non_scaffolding: bool,
}

#[derive(Clone, Copy, Default)]
struct CardAccumulator {
    reviewed_count: i64,
    avg_reps: f64,
    avg_stability: f64,
    due_count: i64,
    adverse_reviewed_count: i64,
}

struct KpRawRow {
    id: String,
    section_id: Option<String>,
    course_id: String,
    title: String,
    summary: String,
    difficulty: i32,
    importance: i32,
    created_at: i64,
}

fn compute_raw_kp_mastery_for_ids(
    conn: &Connection,
    kp_ids: &[String],
    now_ms: i64,
    material_id: Option<&str>,
) -> AppResult<HashMap<String, KpMasteryMetric>> {
    let mut unique_ids = Vec::with_capacity(kp_ids.len());
    let mut seen_ids = HashSet::with_capacity(kp_ids.len());
    for id in kp_ids {
        if seen_ids.insert(id.clone()) {
            unique_ids.push(id.clone());
        }
    }
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut raw_kps: Vec<KpRawRow> = Vec::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let kp_sql = format!(
            "SELECT kp.id, kp.course_id, kp.title, kp.summary, kp.difficulty, kp.importance, kp.created_at, kp.section_id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.id IN ({placeholders})
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)"
        );
        let mut kp_stmt = conn.prepare(&kp_sql)?;
        let rows = kp_stmt.query_map(params_from_iter(bind), |r| {
            Ok(KpRawRow {
                id: r.get(0)?,
                course_id: r.get(1)?,
                title: r.get(2)?,
                summary: r.get(3)?,
                difficulty: r.get(4)?,
                importance: r.get(5)?,
                created_at: r.get(6)?,
                section_id: r.get(7)?,
            })
        })?;
        for r in rows {
            raw_kps.push(r?);
        }
    }

    if raw_kps.is_empty() {
        return Ok(HashMap::new());
    }
    raw_kps.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    let active_kp_ids: Vec<String> = raw_kps.iter().map(|k| k.id.clone()).collect();

    let mut attempt_stats: HashMap<String, AttemptAccumulator> = HashMap::new();
    for batch in active_kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT qk.kp_id,
                    q.difficulty,
                    a.score,
                    a.max_score,
                    a.created_at,
                    qk.weight, a.rowid, q.rowid, a.is_correct, coalesce(cs.assisted,0)
             FROM question_kp qk
             JOIN question q ON q.id = qk.question_id
             JOIN knowledge_point target ON target.id = qk.kp_id AND target.course_id = q.course_id
             JOIN course c ON c.id = q.course_id
             LEFT JOIN material qm ON qm.id = q.material_id
             JOIN attempt a ON a.question_id = q.id
             LEFT JOIN rs_card_session cs ON cs.attempt_id=a.id AND cs.question_id=q.id
             WHERE qk.kp_id IN ({placeholders})
               AND q.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (q.material_id IS NULL OR qm.deleted_at IS NULL)
               AND a.deleted_at IS NULL"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<f64>>(5)?.unwrap_or(1.0),
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, bool>(8)?,
                r.get::<_, bool>(9)?,
            ))
        })?;
        for row in rows {
            let (
                kp_id,
                difficulty,
                score,
                max_score,
                created_at,
                qk_weight,
                rowid,
                question,
                correct,
                assisted,
            ) = row?;
            let norm_score = if max_score > 0.0 {
                (score / max_score).clamp(0.0, 1.0)
            } else {
                score.clamp(0.0, 1.0)
            };
            let diff_w = attempt_difficulty_weight(&difficulty);
            let recency_w = attempt_recency_weight(now_ms, created_at);
            let kp_w = if qk_weight.is_finite() && qk_weight > 0.0 {
                qk_weight.clamp(0.05, 5.0)
            } else {
                1.0
            };
            let w = recency_w * diff_w * kp_w;

            let entry = attempt_stats.entry(kp_id).or_default();
            entry
                .recent_work
                .attempt(now_ms, (created_at, rowid), question, correct);
            entry.history.attempt(
                now_ms,
                (created_at, rowid),
                question,
                correct,
                diff_w >= 1.0,
            );
            if assisted {
                entry.history.assisted((created_at, rowid), question);
            }
            entry.count += 1;
            entry.weighted_score_sum += norm_score * w;
            entry.weight_sum += w;
            if diff_w >= 1.0 {
                entry.has_non_basic = true;
            }
        }
    }

    let mut card_stats: HashMap<String, CardAccumulator> = HashMap::new();
    for batch in active_kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders_shifted = (0..batch.len())
            .map(|idx| format!("?{}", idx + 2))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT COALESCE(rc.kp_id, fc.kp_id) AS effective_kp_id,
                    SUM(CASE WHEN rc.reps > 0 THEN 1 ELSE 0 END),
                    AVG(CASE WHEN rc.reps > 0 THEN CAST(rc.reps AS REAL) ELSE NULL END),
                    AVG(CASE WHEN rc.reps > 0 THEN rc.stability ELSE NULL END),
                    SUM(CASE WHEN rc.due_at <= ?1 THEN 1 ELSE 0 END),
                    SUM(CASE WHEN rc.reps > 0 AND (rc.due_at <= ?1 OR rc.state != 'review') THEN 1 ELSE 0 END)
             FROM review_card rc
             JOIN course c ON c.id = rc.course_id
             LEFT JOIN flashcard fc ON fc.id = rc.flashcard_id
             LEFT JOIN knowledge_point fkp ON fkp.id = fc.kp_id
             LEFT JOIN material fkm ON fkm.id = fkp.material_id
             WHERE COALESCE(rc.kp_id, fc.kp_id) IN ({placeholders_shifted})
               AND rc.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
               AND {active_material}
               AND (fc.id IS NULL OR fkp.id IS NULL OR fkp.material_id IS NULL OR fkm.deleted_at IS NULL)
             GROUP BY COALESCE(rc.kp_id, fc.kp_id)",
            active_material = super::review::ACTIVE_CARD_MATERIAL_SQL,
        );
        let mut all_bind = Vec::with_capacity(batch.len() + 1);
        all_bind.push(SqlValue::Integer(now_ms));
        all_bind.extend(batch.iter().cloned().map(SqlValue::Text));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(all_bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                CardAccumulator {
                    reviewed_count: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    avg_reps: r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                    avg_stability: r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                    due_count: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    adverse_reviewed_count: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                },
            ))
        })?;
        for row in rows {
            let (kp_id, acc) = row?;
            card_stats.insert(kp_id, acc);
        }
    }

    profile::add_retention(conn, &active_kp_ids, now_ms, &mut attempt_stats)?;

    let mut mistake_stats: HashMap<String, (i64, f64)> = HashMap::new();
    for batch in active_kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let kp_placeholders = (1..=batch.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT DISTINCT kp_id, id, updated_at, question, category, entry_id FROM (
                SELECT m.kp_id AS kp_id, m.id AS id, m.updated_at AS updated_at,
                       q_raw.rowid AS question,
                       CASE WHEN q_raw.deleted_at IS NULL THEN m.rowid END AS entry_id,
                       CASE WHEN q_raw.deleted_at IS NULL AND (length(trim(m.diagnosis)) > 0 OR length(trim(m.error_reason)) > 0)
                            THEN m.error_type END AS category
                FROM mistake m
                JOIN knowledge_point target ON target.id = m.kp_id AND target.course_id = m.course_id
                JOIN course c ON c.id = m.course_id
                LEFT JOIN question q_raw ON q_raw.id = m.question_id
                LEFT JOIN material qm ON qm.id = q_raw.material_id
                WHERE m.kp_id IN ({kp_placeholders})
                  AND (q_raw.id IS NULL OR q_raw.course_id = m.course_id)
                  AND m.deleted_at IS NULL
                  AND c.deleted_at IS NULL AND c.is_implicit <> 2
                  AND (q_raw.id IS NULL OR q_raw.material_id IS NULL OR qm.deleted_at IS NULL)
                  AND m.status != 'resolved'
                UNION
                SELECT qk.kp_id AS kp_id, m.id AS id, m.updated_at AS updated_at,
                       q_raw.rowid AS question,
                       CASE WHEN q_raw.deleted_at IS NULL THEN m.rowid END AS entry_id,
                       CASE WHEN q_raw.deleted_at IS NULL AND (length(trim(m.diagnosis)) > 0 OR length(trim(m.error_reason)) > 0)
                            THEN m.error_type END AS category
                FROM mistake m
                JOIN course c ON c.id = m.course_id
                JOIN question_kp qk ON qk.question_id = m.question_id
                JOIN knowledge_point target ON target.id = qk.kp_id AND target.course_id = m.course_id
                LEFT JOIN knowledge_point kp_raw ON kp_raw.id = m.kp_id
                LEFT JOIN material km ON km.id = kp_raw.material_id
                LEFT JOIN question q_raw ON q_raw.id = m.question_id
                LEFT JOIN material qm ON qm.id = q_raw.material_id
                WHERE qk.kp_id IN ({kp_placeholders})
                  AND q_raw.course_id = m.course_id
                  AND m.question_id IS NOT NULL
                  AND m.deleted_at IS NULL
                  AND c.deleted_at IS NULL AND c.is_implicit <> 2
                  AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)
                  AND (q_raw.id IS NULL OR q_raw.material_id IS NULL OR qm.deleted_at IS NULL)
                  AND m.status != 'resolved'
            )"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        })?;
        for row in rows {
            let (kp_id, updated_at, question, category, entry) = row?;
            if let Some(entry) = entry
                && updated_at <= now_ms
            {
                attempt_stats
                    .entry(kp_id.clone())
                    .or_default()
                    .history
                    .mistake(question, entry, category.as_deref(), updated_at);
            }
            let days_since = ((now_ms - updated_at).max(0) as f64) / 86_400_000.0;
            let recency = (-days_since / 7.0).exp();
            let entry = mistake_stats.entry(kp_id).or_insert((0, 0.0));
            entry.0 += 1;
            if recency > entry.1 {
                entry.1 = recency;
            }
        }
    }

    let mut evidence_stats: HashMap<String, EvidenceAccumulator> = HashMap::new();
    for batch in active_kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = profile::evidence_query(&placeholders, now_ms);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                profile::EvidenceContext {
                    valid: r.get(7)?,
                    question: r.get(8)?,
                    session: r.get(9)?,
                },
            ))
        })?;
        for row in rows {
            let (
                kp_id,
                source_raw,
                score,
                difficulty_weight,
                hints_used,
                created_at,
                rowid,
                context,
            ) = row?;
            let Ok(source_kind) = LearningEvidenceSource::from_db(&source_raw) else {
                continue;
            };
            let item = attempt_stats.entry(kp_id.clone()).or_default();
            item.recent_work
                .exercise(now_ms, (created_at, rowid), hints_used);
            item.history
                .exercise(now_ms, source_kind, created_at, hints_used, score);
            item.history.observe_context(
                now_ms,
                source_kind,
                (created_at, rowid),
                hints_used,
                context,
            );
            let eff_score = effective_evidence_score(source_kind, score, hints_used);
            let recency_w = attempt_recency_weight(now_ms, created_at);
            let source_w = evidence_source_weight(source_kind);
            let diff_w = if difficulty_weight.is_finite() && difficulty_weight > 0.0 {
                difficulty_weight
            } else {
                1.0
            };
            let w = recency_w * diff_w * source_w;

            let entry = evidence_stats.entry(kp_id).or_default();
            entry.count += 1;
            entry.weighted_score_sum += eff_score * w;
            entry.weight_sum += w;
            if source_kind != LearningEvidenceSource::Scaffolding {
                entry.has_non_scaffolding = true;
            }
        }
    }

    let mut sections_by_kp: HashMap<String, HashSet<String>> = HashMap::new();
    let mut chunk_map: HashMap<String, Vec<String>> = HashMap::new();
    for batch in active_kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let mut bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let file_filter = if let Some(mid) = material_id {
            bind.push(SqlValue::Text(mid.to_string()));
            "AND c.material_id = ?"
        } else {
            ""
        };
        let sql = format!(
            "SELECT kpc.kp_id, kpc.chunk_id, c.section_id
             FROM knowledge_point_chunk kpc
             JOIN chunk c ON c.id = kpc.chunk_id
             JOIN material cm ON cm.id = c.material_id
             WHERE kpc.kp_id IN ({placeholders})
               AND cm.deleted_at IS NULL
               {file_filter}
             ORDER BY c.ord ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (kp_id, chunk_id, section_id) = row?;
            if let Some(id) = section_id {
                sections_by_kp.entry(kp_id.clone()).or_default().insert(id);
            }
            let list = chunk_map.entry(kp_id).or_default();
            if !list.contains(&chunk_id) {
                list.push(chunk_id);
            }
        }
    }

    let mut out = HashMap::with_capacity(raw_kps.len());
    for kp in raw_kps {
        let (attempt_count, accuracy_opt, attempt_component) = match attempt_stats.get(&kp.id) {
            Some(acc) if acc.count > 0 && acc.weight_sum > 0.0 => {
                let weighted_acc = (acc.weighted_score_sum / acc.weight_sum).clamp(0.0, 1.0);
                // Scale by recency+difficulty+kp_weight evidence so 1 basic MCQ (weight 0.7) or stale-only
                // attempts cannot trivially yield mastered, and cap basic-only attempt evidence.
                let evidence_factor = acc.weight_sum.clamp(0.0, 1.0);
                let mut component = weighted_acc * evidence_factor;
                if !acc.has_non_basic {
                    component = component.min(BASIC_ONLY_ATTEMPT_CAP);
                }
                (acc.count, Some(weighted_acc), component)
            }
            _ => (0, None, 0.0),
        };
        let card_acc = card_stats.get(&kp.id).copied().unwrap_or_default();
        let reviewed_card_count = card_acc.reviewed_count;
        let due_card_count = card_acc.due_count;
        let (open_mistake_count, max_recency) =
            mistake_stats.get(&kp.id).copied().unwrap_or((0, 0.0));

        let stability_norm = if reviewed_card_count > 0 && card_acc.avg_stability > 0.0 {
            card_acc.avg_stability / (card_acc.avg_stability + 7.0)
        } else {
            0.0
        };

        let (evidence_count, evidence_component) = match evidence_stats.get(&kp.id) {
            Some(acc) if acc.count > 0 && acc.weight_sum > 0.0 => {
                let weighted_score = (acc.weighted_score_sum / acc.weight_sum).clamp(0.0, 1.0);
                let evidence_factor = acc.weight_sum.clamp(0.0, 1.0);
                let mut component = weighted_score * evidence_factor;
                if !acc.has_non_scaffolding {
                    component = component.min(SCAFFOLDING_ONLY_EVIDENCE_CAP);
                }
                (acc.count, component)
            }
            _ => (0, 0.0),
        };

        let has_empirical = attempt_count > 0 || evidence_count > 0;
        let empirical_score = match (attempt_count > 0, evidence_count > 0) {
            (true, false) => attempt_component,
            (false, true) => evidence_component,
            (true, true) => 0.60 * attempt_component + 0.40 * evidence_component,
            (false, false) => 0.0,
        };

        let base_score = if !has_empirical {
            if reviewed_card_count > 0 {
                stability_norm
            } else {
                0.0
            }
        } else if reviewed_card_count == 0 {
            empirical_score
        } else {
            let reps_maturity = (card_acc.avg_reps / (card_acc.avg_reps + 3.0)).clamp(0.0, 1.0);
            let stab_maturity =
                (card_acc.avg_stability / (card_acc.avg_stability + 14.0)).clamp(0.0, 1.0);
            let card_maturity = (0.5 * reps_maturity + 0.5 * stab_maturity).clamp(0.08, 1.0);
            let max_card_w = if attempt_count > 0 && evidence_count > 0 {
                0.30
            } else {
                0.45
            };
            let w_card = max_card_w * card_maturity;
            let blended = (1.0 - w_card) * empirical_score + w_card * stability_norm;
            if card_acc.adverse_reviewed_count == 0 {
                if blended >= empirical_score {
                    blended
                } else {
                    (empirical_score
                        + 0.10 * w_card * stability_norm * (1.0 - empirical_score))
                        .min(1.0)
                }
            } else {
                blended
            }
        };

        let mistake_penalty = if open_mistake_count > 0 {
            (0.20 * max_recency + 0.05 * (open_mistake_count as f64).min(3.0)).min(0.35)
        } else {
            0.0
        };

        let mastery_score = (base_score - mistake_penalty).clamp(0.0, 1.0);
        let stats = attempt_stats.remove(&kp.id).unwrap_or_default();
        let profile = stats.history.finish();
        let guidance = stats.recent_work.decide(
            now_ms,
            open_mistake_count,
            reviewed_card_count,
            due_card_count,
        );
        let mastery_pct = (mastery_score * 100.0).round() as i64;
        let tier = tier_for_score(mastery_score).to_string();

        out.insert(
            kp.id.clone(),
            KpMasteryMetric {
                guidance,
                profile,
                root_causes: Vec::new(),
                // Some imported topics are connected only through their source chunks.
                section_ids: match kp.section_id {
                    Some(id) => HashSet::from([id]),
                    None => sections_by_kp.remove(&kp.id).unwrap_or_default(),
                },
                kp_id: kp.id.clone(),
                course_id: kp.course_id,
                title: kp.title,
                summary: kp.summary,
                difficulty: kp.difficulty,
                importance: kp.importance,
                mastery_score,
                mastery_pct,
                tier,
                attempt_count,
                accuracy: accuracy_opt,
                open_mistake_count,
                due_card_count,
                chunk_ids: chunk_map.remove(&kp.id).unwrap_or_default(),
            },
        );
    }

    Ok(out)
}

pub fn compute_kp_mastery_for_ids(
    conn: &Connection,
    kp_ids: &[String],
    now_ms: i64,
) -> AppResult<HashMap<String, KpMasteryMetric>> {
    compute_scoped_mastery(conn, kp_ids, now_ms, None)
}

fn compute_scoped_mastery(
    conn: &Connection,
    kp_ids: &[String],
    now_ms: i64,
    material_id: Option<&str>,
) -> AppResult<HashMap<String, KpMasteryMetric>> {
    let mut out = compute_raw_kp_mastery_for_ids(conn, kp_ids, now_ms, material_id)?;
    if out.is_empty() {
        return Ok(out);
    }

    // Prerequisite gating cap: query active direct prerequisites for all computed KPs.
    // If any direct prerequisite is weak (raw score < 0.45), cap dependent KP below mastered.
    let active_ids: Vec<String> = out.keys().cloned().collect();
    let mut prereq_map = root_cause::links(conn, &active_ids, false)?;
    // For a document snapshot, the input already contains every local topic.
    // Do not let a prerequisite in a different file affect mastery or diagnosis.
    if material_id.is_some() {
        prereq_map.retain(|_, ids| {
            ids.retain(|id| out.contains_key(id));
            !ids.is_empty()
        });
    }
    if !prereq_map.is_empty() {
        let missing_prereq_ids: Vec<_> = prereq_map
            .values()
            .flatten()
            .filter(|id| !out.contains_key(*id))
            .collect::<HashSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        let mut external_prereq_metrics =
            compute_raw_kp_mastery_for_ids(conn, &missing_prereq_ids, now_ms, material_id)?;
        root_cause::attach(
            conn,
            &mut out,
            &mut prereq_map,
            &mut external_prereq_metrics,
            now_ms,
        )?;

        // Snapshot weak status before applying any caps (capping never creates a weak KP,
        // so weak membership is invariant to prerequisite gating).
        let weak_prereqs: HashSet<String> = out
            .iter()
            .chain(external_prereq_metrics.iter())
            .filter(|(_, m)| m.tier == "weak")
            .map(|(id, _)| id.clone())
            .collect();

        for (kp_id, prereqs) in prereq_map {
            if prereqs.iter().any(|pid| weak_prereqs.contains(pid))
                && let Some(metric) = out.get_mut(&kp_id)
                && (metric.tier == "mastered" || metric.mastery_score > PREREQ_GATED_MAX_SCORE)
            {
                metric.mastery_score = metric.mastery_score.min(PREREQ_GATED_MAX_SCORE);
                metric.mastery_pct = (metric.mastery_score * 100.0).round() as i64;
                metric.tier = tier_for_score(metric.mastery_score).to_string();
            }
        }
    }

    Ok(out)
}

pub fn knowledge_graph_get_scoped(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
) -> AppResult<KnowledgeGraph> {
    let c_opt = course_id.map(str::trim).filter(|s| !s.is_empty());
    let m_opt = material_id.map(str::trim).filter(|s| !s.is_empty());
    let p_opt = plan_id.map(str::trim).filter(|s| !s.is_empty());

    if c_opt.is_none() && m_opt.is_none() && p_opt.is_none() {
        return Err(AppError::invalid_input(
            "courseId, planId, or materialId cannot all be empty",
        ));
    }

    let resolved_course_id = if let Some(mid) = m_opt {
        let mat_course: Option<String> = conn
            .query_row(
                "SELECT m.course_id
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit <> 2",
                [mid],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        match mat_course {
            Some(cid) => cid,
            None => return Err(AppError::material_not_found(mid)),
        }
    } else if let Some(pid) = p_opt {
        let plan_course: Option<Option<String>> = conn
            .query_row(
                "SELECT sp.course_id
                 FROM study_plan sp
                 WHERE sp.id = ?1 AND sp.deleted_at IS NULL",
                [pid],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?;
        match plan_course {
            Some(cid_opt) => cid_opt.unwrap_or_else(|| c_opt.unwrap_or("").to_string()),
            None => return Err(AppError::plan_not_found(pid)),
        }
    } else if let Some(cid) = c_opt {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM course WHERE id = ?1 AND deleted_at IS NULL AND is_implicit <> 2)",
                [cid],
                |r| r.get::<_, i64>(0),
            )
            .map(|v| v != 0)?;
        if !exists {
            return Err(AppError::course_not_found(cid));
        }
        cid.to_string()
    } else {
        String::new()
    };

    let kp_ids = collect_scoped_kp_ids(conn, c_opt, m_opt, p_opt)?;
    if kp_ids.is_empty() {
        return Ok(KnowledgeGraph {
            course_id: resolved_course_id,
            nodes: Vec::new(),
            edges: Vec::new(),
        });
    }

    let now = now_millis();
    let metrics = compute_scoped_mastery(conn, &kp_ids, now, m_opt)?;
    let kp_set: HashSet<String> = kp_ids.iter().cloned().collect();

    let mut nodes = Vec::with_capacity(kp_ids.len());
    for id in &kp_ids {
        if let Some(m) = metrics.get(id) {
            nodes.push(KnowledgeGraphNode {
                course_id: m.course_id.clone(),
                id: m.kp_id.clone(),
                title: m.title.clone(),
                summary: m.summary.clone(),
                difficulty: m.difficulty,
                importance: m.importance,
                mastery_score: m.mastery_score,
                tier: m.tier.clone(),
                attempt_count: m.attempt_count,
                accuracy: m.accuracy,
                open_mistake_count: m.open_mistake_count,
                due_card_count: m.due_card_count,
                chunk_ids: m.chunk_ids.clone(),
                practice_insight: m.into(),
            });
        }
    }
    nodes.sort_by_key(|b| std::cmp::Reverse(b.importance));

    let mut edges = Vec::new();
    let mut seen_edges: HashSet<(String, String)> = HashSet::new();
    for batch in kp_ids.chunks(SQLITE_IN_BATCH_SIZE) {
        let placeholders = (0..batch.len())
            .map(|idx| format!("?{}", idx + 1))
            .collect::<Vec<_>>()
            .join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let edge_sql = format!(
            "SELECT kpp.prereq_kp_id, kpp.kp_id, kpp.strength
             FROM knowledge_point_prereq kpp
             WHERE kpp.kp_id IN ({placeholders})"
        );
        let mut edge_stmt = conn.prepare(&edge_sql)?;
        let raw_edges = edge_stmt.query_map(params_from_iter(bind), |r| {
            Ok(KnowledgeGraphEdge {
                from_id: r.get(0)?,
                to_id: r.get(1)?,
                strength: r.get(2)?,
            })
        })?;
        for edge in raw_edges {
            let e = edge?;
            if kp_set.contains(&e.from_id)
                && kp_set.contains(&e.to_id)
                && seen_edges.insert((e.from_id.clone(), e.to_id.clone()))
            {
                edges.push(e);
            }
        }
    }
    edges.sort_by(|a, b| {
        b.strength
            .total_cmp(&a.strength)
            .then_with(|| a.from_id.cmp(&b.from_id))
            .then_with(|| a.to_id.cmp(&b.to_id))
    });

    Ok(KnowledgeGraph {
        course_id: resolved_course_id,
        nodes,
        edges,
    })
}

pub fn knowledge_graph_get(conn: &Connection, course_id: &str) -> AppResult<KnowledgeGraph> {
    let trimmed = course_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("courseId cannot be empty"));
    }
    knowledge_graph_get_scoped(conn, Some(trimmed), None, None)
}

/// One file ID parameter. Older, unassigned topics need a source chunk from
/// this file. A direct assignment to a different file always takes priority.
pub(crate) const MATERIAL_KP_IDS_SQL: &str = "
    SELECT kp.id
    FROM knowledge_point kp
    JOIN course c ON c.id = kp.course_id
    JOIN material km ON km.id = ? AND km.course_id = kp.course_id
    WHERE (kp.material_id = km.id OR (kp.material_id IS NULL AND EXISTS (
        SELECT 1 FROM knowledge_point_chunk kpc
        JOIN chunk ch ON ch.id = kpc.chunk_id
        WHERE kpc.kp_id = kp.id AND ch.material_id = km.id
    )))
      AND kp.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit <> 2 AND km.deleted_at IS NULL";

/// Read all scoped submissions and tutor context in batches. Join the current
/// verdict only to the original submit event, never to each regrade or replay.
pub(super) fn stage_observations(
    db: &Connection,
    req: &super::review_api::ReviewStagesReq,
    now: i64,
) -> AppResult<HashMap<String, Vec<super::stages::Observation>>> {
    use super::stages::Observation;
    let mut questions = HashMap::new();
    for item in super::guide::catalog(db, &req.course_id)? {
        if !item.deleted && !item.reserved {
            let fingerprint = item.seed.fingerprint(&req.course_id)?;
            questions.insert(item.id, (fingerprint, item.seed.kind));
        }
    }

    let ids = serde_json::to_string(&req.kp_ids)?;
    let tutor = profile::evidence_query("SELECT value FROM json_each(?1)", now);
    let mut stmt = db.prepare(&format!(
        "WITH scoped AS (
           SELECT qk.kp_id, q.id, q.rowid AS qrow FROM question_kp qk
           JOIN question q ON q.id=qk.question_id AND q.course_id=?2 AND q.deleted_at IS NULL
           WHERE qk.kp_id IN (SELECT value FROM json_each(?1))
             AND (q.material_id IS NULL OR EXISTS (SELECT 1 FROM material
                  WHERE id=q.material_id AND course_id=q.course_id AND deleted_at IS NULL))
             AND (?3 IS NULL OR q.material_id=?3)
             AND (?4 IS NULL OR q.material_id IS NULL
                  OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id=?4)
                  OR EXISTS (SELECT 1 FROM plan_material WHERE plan_id=?4 AND material_id=q.material_id))
         ), tutor(kp_id,source,score,weight,hints,at,seq,valid,qrow,session) AS ({tutor})
         SELECT q.*, e.created_at, e.seq, e.kind, s.assisted,
                a.id, a.grading_mode, a.is_correct, a.score, a.max_score
         FROM scoped q JOIN rs_card_session s ON s.question_id=q.id
         JOIN rs_card_event e ON e.session_id=s.id AND e.kind IN ('read','hint','reveal','submit')
         LEFT JOIN attempt a ON e.kind='submit' AND a.id=s.attempt_id AND a.question_id=q.id
           AND a.deleted_at IS NULL AND a.created_at=s.submitted_at AND e.created_at=s.submitted_at
           AND s.status='graded' AND EXISTS (SELECT 1 FROM rs_card_event g
               WHERE g.session_id=s.id AND g.kind='grade' AND g.seq>e.seq)
         UNION ALL
         SELECT q.*, a.created_at, 0, 'legacy', 0, NULL, NULL, NULL, NULL, NULL
         FROM scoped q JOIN attempt a ON a.question_id=q.id
         WHERE NOT EXISTS (SELECT 1 FROM rs_card_session s JOIN rs_card_event e
           ON e.session_id=s.id AND e.kind='submit' WHERE s.attempt_id=a.id AND s.question_id=q.id)
         UNION ALL
         SELECT q.*, min(t.at), 0, 'hint', 1, NULL, NULL, NULL, NULL, NULL
         FROM scoped q JOIN tutor t ON t.kp_id=q.kp_id AND t.qrow=q.qrow
         WHERE t.hints>0 AND t.valid GROUP BY q.kp_id,q.id",
    ))?;
    let mut rows = stmt.query(params![ids, req.course_id, req.material_id, req.plan_id])?;
    let mut grouped: HashMap<String, Vec<Observation>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let kp: String = row.get(0)?;
        let question: String = row.get(1)?;
        let Some((fingerprint, kind)) = questions.get(&question) else {
            continue;
        };
        let observations = grouped.entry(kp).or_default();
        let activity = stage_activity(row, kind)?;
        observations.push(Observation {
            at: row.get(3)?,
            seq: row.get(4)?,
            question,
            fingerprint: fingerprint.clone(),
            kind: kind.clone(),
            activity,
        });
    }
    Ok(grouped)
}

// Both the stage dashboard and authorized personal history project event
// kind, assistance and the active grade in columns 5 through 11.
pub(super) fn stage_activity(
    row: &rusqlite::Row<'_>,
    kind: &str,
) -> AppResult<super::stages::Activity> {
    use super::stages::Activity;
    Ok(match (
        row.get::<_, String>(5)?.as_str(),
        row.get::<_, Option<String>>(7)?,
    ) {
        ("read", _) => Activity::Read,
        ("hint" | "reveal", _) => Activity::Help,
        ("submit", Some(id)) => {
            let objective = super::grading::is_objective_kind(kind);
            let source = match row.get::<_, String>(8)?.as_str() {
                "objective" if objective => Some("objective"),
                "self" if !objective => Some("self"),
                "rubric" if !objective => Some("ai"),
                _ => None,
            };
            let score: f64 = row.get(10)?;
            let max: f64 = row.get(11)?;
            if let Some(source) = source
                && score.is_finite()
                && max.is_finite()
                && max > 0.0
                && (0.0..=max).contains(&score)
            {
                Activity::Grade {
                    id,
                    source,
                    correct: row.get(9)?,
                    score: score / max,
                    assisted: row.get(6)?,
                }
            } else {
                Activity::Seen
            }
        }
        _ => Activity::Seen,
    })
}

pub fn collect_scoped_kp_ids(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
) -> AppResult<Vec<String>> {
    let mut kp_ids = Vec::new();
    let mut seen = HashSet::new();

    if let Some(mid) = material_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(&format!(
            "{MATERIAL_KP_IDS_SQL} ORDER BY kp.created_at ASC, kp.id ASC"
        ))?;
        for row in stmt.query_map([mid], |r| r.get::<_, String>(0))? {
            let id = row?;
            if seen.insert(id.clone()) {
                kp_ids.push(id);
            }
        }
        return Ok(kp_ids);
    }

    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT kp.id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             LEFT JOIN plan_material pm ON pm.material_id = kp.material_id AND pm.plan_id = ?1
             LEFT JOIN material pm_m ON pm_m.id = pm.material_id AND pm_m.deleted_at IS NULL
             LEFT JOIN study_plan sp ON sp.id = ?1 AND sp.deleted_at IS NULL
             WHERE kp.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
               AND (
                 pm_m.id IS NOT NULL
                 OR (
                   (kp.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?1))
                   AND (
                     (sp.course_id IS NOT NULL AND kp.course_id = sp.course_id)
                     OR kp.course_id IN (
                        SELECT DISTINCT m2.course_id
                        FROM plan_material pm2
                        JOIN material m2 ON m2.id = pm2.material_id
                        WHERE pm2.plan_id = ?1 AND m2.deleted_at IS NULL
                     )
                   )
                 )
               )
             ORDER BY kp.created_at ASC, kp.id ASC",
        )?;
        for row in stmt.query_map(params![pid], |r| r.get::<_, String>(0))? {
            let id = row?;
            if seen.insert(id.clone()) {
                kp_ids.push(id);
            }
        }
        return Ok(kp_ids);
    }

    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut stmt = conn.prepare(
            "SELECT kp.id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
             ORDER BY kp.created_at ASC, kp.id ASC",
        )?;
        for row in stmt.query_map([cid], |r| r.get::<_, String>(0))? {
            let id = row?;
            if seen.insert(id.clone()) {
                kp_ids.push(id);
            }
        }
    }

    Ok(kp_ids)
}

pub fn build_mastery_summary_sorted(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
) -> AppResult<Vec<KpMasteryMetric>> {
    let kp_ids = collect_scoped_kp_ids(conn, course_id, material_id, plan_id)?;
    let metrics = compute_scoped_mastery(conn, &kp_ids, now_millis(), material_id)?;
    let mut list: Vec<KpMasteryMetric> = metrics.into_values().collect();
    list.sort_by(|a, b| {
        a.study_priority()
            .cmp(&b.study_priority())
            .then_with(|| a.mastery_score.total_cmp(&b.mastery_score))
            .then_with(|| b.open_mistake_count.cmp(&a.open_mistake_count))
            .then_with(|| b.importance.cmp(&a.importance))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.kp_id.cmp(&b.kp_id))
    });
    Ok(list)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;
    use uuid::Uuid;

    use super::*;
    use crate::db::open_db;
    use crate::learning::scheduler::plan_generate_schedule;
    use crate::materials::{StudyPlanInput, course_create, plan_upsert};

    #[test]
    fn compute_kp_mastery_and_dependents_handle_zero_one_and_two_kps() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mastery_arity.db")).unwrap();
        let now = now_millis();

        // n = 0 KPs
        let c0 = course_create(&conn, "Zero KP Course", None).unwrap();
        assert!(compute_kp_mastery_for_ids(&conn, &[], now).unwrap().is_empty());
        let g0 = knowledge_graph_get(&conn, &c0.id).unwrap();
        assert!(g0.nodes.is_empty() && g0.edges.is_empty());
        assert!(
            build_mastery_summary_sorted(&conn, Some(&c0.id), None, None)
                .unwrap()
                .is_empty()
        );
        let p0 = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Zero KP Plan".to_string(),
                goal: None,
                deadline: Some(now + 3 * 86_400_000),
                course_id: Some(c0.id.clone()),
                material_ids: vec![],
            },
        )
        .unwrap();
        let sched0 = plan_generate_schedule(&mut conn, &p0.id).unwrap();
        assert_eq!(sched0.len(), 5);
        assert!(sched0.iter().all(|t| t.kp_id.is_none()));

        // n = 1 KP (regression check for ?1 vs ?2 placeholder corruption)
        let c1 = course_create(&conn, "Single KP Course", None).unwrap();
        let kp1 = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, 'Single KP', 'Only one KP in scope', 2, 5, ?3, ?3)",
            params![kp1, c1.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, stability, difficulty, due_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'Q1', 'A1', 'review', 1, 7.0, 5.0, ?4, ?5, ?5)",
            params![Uuid::now_v7().to_string(), c1.id, kp1, now - 1_000, now],
        )
        .unwrap();

        let m1 = compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp1), now).unwrap();
        assert_eq!(m1.len(), 1);
        let metric1 = m1.get(&kp1).unwrap();
        assert_eq!(metric1.due_card_count, 1);
        assert!((metric1.mastery_score - 0.5).abs() < 1e-6);

        let g1 = knowledge_graph_get(&conn, &c1.id).unwrap();
        assert_eq!(g1.nodes.len(), 1);
        assert_eq!(g1.nodes[0].id, kp1);
        assert_eq!(g1.nodes[0].due_card_count, 1);
        assert!(g1.edges.is_empty());

        let summary1 = build_mastery_summary_sorted(&conn, Some(&c1.id), None, None).unwrap();
        assert_eq!(summary1.len(), 1);
        assert_eq!(summary1[0].kp_id, kp1);

        let p1 = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Single KP Plan".to_string(),
                goal: None,
                deadline: Some(now + 4 * 86_400_000),
                course_id: Some(c1.id.clone()),
                material_ids: vec![],
            },
        )
        .unwrap();
        let sched1 = plan_generate_schedule(&mut conn, &p1.id).unwrap();
        assert!(!sched1.is_empty());
        assert!(sched1.iter().any(|t| t.kp_id.as_deref() == Some(kp1.as_str())));

        // n = 2 KPs
        let c2 = course_create(&conn, "Two KP Course", None).unwrap();
        let kp_a = Uuid::now_v7().to_string();
        let kp_b = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, 'KP A', 'First', 2, 4, ?3, ?3)",
            params![kp_a, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, 'KP B', 'Second', 3, 5, ?3, ?3)",
            params![kp_b, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.9)",
            params![kp_b, kp_a],
        )
        .unwrap();

        let m2 = compute_kp_mastery_for_ids(&conn, &[kp_a.clone(), kp_b.clone()], now).unwrap();
        assert_eq!(m2.len(), 2);
        let g2 = knowledge_graph_get(&conn, &c2.id).unwrap();
        assert_eq!(g2.nodes.len(), 2);
        assert_eq!(g2.edges.len(), 1);
        let summary2 = build_mastery_summary_sorted(&conn, Some(&c2.id), None, None).unwrap();
        assert_eq!(summary2.len(), 2);
        let p2 = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Two KP Plan".to_string(),
                goal: None,
                deadline: Some(now + 4 * 86_400_000),
                course_id: Some(c2.id.clone()),
                material_ids: vec![],
            },
        )
        .unwrap();
        let sched2 = plan_generate_schedule(&mut conn, &p2.id).unwrap();
        assert!(!sched2.is_empty());
    }

    #[test]
    fn scoped_kp_ids_excludes_non_plan_course_materials_and_soft_deleted_materials() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mastery_scope.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Shared Course", None).unwrap();
        let m1_id = Uuid::now_v7().to_string();
        let m2_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'M1 InPlan', 'm1.pdf', 'a', 'ready', ?3, ?3),
                    (?4, ?2, 'pdf', 'M2 Excluded', 'm2.pdf', 'b', 'ready', ?3, ?3)",
            params![m1_id, course.id, now, m2_id],
        )
        .unwrap();

        let kp_in_plan = Uuid::now_v7().to_string();
        let kp_excluded = Uuid::now_v7().to_string();
        let kp_course_only = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'KP_InPlan_M1', 'Included', ?6, ?6),
                    (?4, ?2, ?5, 'KP_Excluded_M2', 'Excluded', ?6, ?6),
                    (?7, ?2, NULL, 'KP_CourseLevel', 'Shared course KP', ?6, ?6)",
            params![kp_in_plan, course.id, m1_id, kp_excluded, m2_id, now, kp_course_only],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "M1 Only Plan".to_string(),
                goal: None,
                deadline: Some(now + 3 * 86_400_000),
                course_id: Some(course.id.clone()),
                material_ids: vec![m1_id.clone()],
            },
        )
        .unwrap();

        let summary_before = build_mastery_summary_sorted(&conn, None, None, Some(&plan.id)).unwrap();
        let titles_before: Vec<&str> = summary_before.iter().map(|m| m.title.as_str()).collect();
        assert!(titles_before.contains(&"KP_InPlan_M1"));
        assert!(titles_before.contains(&"KP_CourseLevel"));
        assert!(!titles_before.contains(&"KP_Excluded_M2"));

        let sched_before = plan_generate_schedule(&mut conn, &plan.id).unwrap();
        assert!(sched_before.iter().any(|t| t.kp_id.as_deref() == Some(kp_in_plan.as_str())));
        assert!(!sched_before.iter().any(|t| t.kp_id.as_deref() == Some(kp_excluded.as_str())));

        // Soft-delete M1: KP_InPlan_M1 must be excluded and M2 must remain excluded
        conn.execute(
            "UPDATE material SET deleted_at = ?1 WHERE id = ?2",
            params![now + 1000, m1_id],
        )
        .unwrap();

        let summary_after = build_mastery_summary_sorted(&conn, None, None, Some(&plan.id)).unwrap();
        let titles_after: Vec<&str> = summary_after.iter().map(|m| m.title.as_str()).collect();
        assert!(!titles_after.contains(&"KP_InPlan_M1"));
        assert!(!titles_after.contains(&"KP_Excluded_M2"));

        let sched_after = plan_generate_schedule(&mut conn, &plan.id).unwrap();
        assert!(!sched_after.iter().any(|t| t.kp_id.as_deref() == Some(kp_in_plan.as_str())));
        assert!(!sched_after.iter().any(|t| t.kp_id.as_deref() == Some(kp_excluded.as_str())));
    }

    #[test]
    fn knowledge_graph_get_excludes_soft_deleted_material_kps_and_edges() {
        use crate::materials::material_delete;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("graph_mat_del.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Graph Mat Del Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m1_del', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('m2_act', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_m1_del', ?1, 'm1_del', 'KP_M1_DEL', 'S1', 5, ?2, ?2),
                    ('kp_m2_act', ?1, 'm2_act', 'KP_M2_ACT', 'S2', 4, ?2, ?2),
                    ('kp_null', ?1, NULL, 'KP_NULL', 'S3', 3, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
             VALUES ('kp_m2_act', 'kp_m1_del', 1.0),
                    ('kp_m2_act', 'kp_null', 0.8)",
            [],
        )
        .unwrap();

        material_delete(&mut conn, "m1_del").unwrap();

        let graph = knowledge_graph_get(&conn, &course.id).unwrap();
        let node_titles: Vec<&str> = graph.nodes.iter().map(|n| n.title.as_str()).collect();
        assert!(!node_titles.contains(&"KP_M1_DEL"));
        assert!(node_titles.contains(&"KP_M2_ACT"));
        assert!(node_titles.contains(&"KP_NULL"));

        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].from_id, "kp_null");
        assert_eq!(graph.edges[0].to_id, "kp_m2_act");
    }

    #[test]
    fn mastery_graph_and_schedule_exclude_attempts_and_mistakes_from_deleted_materials() {
        use crate::learning::mistakes::{MistakeListFilter, mistakes_list};
        use crate::materials::material_delete;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mastery_del_mat_stats.db")).unwrap();
        let now = now_millis();

        let course = course_create(&conn, "Mastery Del Stats Course", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m1_del', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('m2_act', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_m1_del', ?1, 'm1_del', 'KP_M1_DEL', 'S1', 5, ?2, ?2),
                    ('kp_m2_act', ?1, 'm2_act', 'KP_M2_ACT', 'S2', 4, ?2, ?2),
                    ('kp_null', ?1, NULL, 'KP_NULL', 'S3', 3, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_del_mat', ?1, 'm1_del', 'mcq', 'basic', 'Q Del Mat', '[]', 'A', ?2, ?2),
                    ('q_act_mat', ?1, 'm2_act', 'mcq', 'basic', 'Q Act Mat', '[]', 'A', ?2, ?2),
                    ('q_mixed_null', ?1, NULL, 'mcq', 'basic', 'Q Mixed Null', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_del_mat', 'kp_m2_act', 1.0),
                    ('q_del_mat', 'kp_null', 1.0),
                    ('q_act_mat', 'kp_m2_act', 1.0),
                    ('q_mixed_null', 'kp_m1_del', 2.0),
                    ('q_mixed_null', 'kp_null', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, feedback, grading_mode, created_at, updated_at)
             VALUES ('att_del_mat', 'q_del_mat', '\"B\"', 0, 0.0, 1.0, 'Wrong', 'objective', ?1, ?1)",
            params![now],
        )
        .unwrap();
        // Mistakes:
        // 1) m.kp_id = kp_m1_del + m.question_id = q_act_mat (hidden by mistakes_list because kp_m1_del is in m1_del)
        // 2) m.kp_id = kp_m2_act + m.question_id = q_del_mat (hidden by mistakes_list because q_del_mat is in m1_del)
        // 3) m.kp_id = NULL + m.question_id = q_del_mat (hidden by mistakes_list because q_del_mat is in m1_del)
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_kp_del', ?1, 'q_act_mat', 'kp_m1_del', 'open', 'knowledge_gap', 'MIS_KP_DEL', ?2, ?2),
                    ('mis_q_del', ?1, 'q_del_mat', 'kp_m2_act', 'open', 'knowledge_gap', 'MIS_Q_DEL', ?2, ?2),
                    ('mis_q_del_null', ?1, 'q_del_mat', NULL, 'open', 'knowledge_gap', 'MIS_Q_DEL_NULL', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Mastery Consistency Plan".to_string(),
                goal: None,
                deadline: Some(now + 4 * 86_400_000),
                course_id: Some(course.id.clone()),
                material_ids: vec!["m2_act".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "m1_del").unwrap();

        let visible_mistakes = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(visible_mistakes.is_empty());

        let graph = knowledge_graph_get(&conn, &course.id).unwrap();
        for kp_id in ["kp_m2_act", "kp_null"] {
            let node = graph.nodes.iter().find(|n| n.id == kp_id).unwrap();
            assert_eq!(node.attempt_count, 0, "kp {kp_id} leaked deleted attempt");
            assert_eq!(node.accuracy, None, "kp {kp_id} leaked deleted accuracy");
            assert_eq!(node.open_mistake_count, 0, "kp {kp_id} leaked deleted mistake");
        }

        let summary = build_mastery_summary_sorted(&conn, Some(&course.id), None, None).unwrap();
        assert!(summary.iter().all(|m| m.attempt_count == 0 && m.open_mistake_count == 0));

        let sched = plan_generate_schedule(&mut conn, &plan.id).unwrap();
        assert!(!sched.iter().any(|t| t.stage == "mistakes"));

        // Now add a visible mistake on q_mixed_null (material_id=NULL, linked to kp_m1_del + kp_null)
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_mixed_vis', ?1, 'q_mixed_null', NULL, 'open', 'knowledge_gap', 'MIS_MIXED_VIS', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        let graph2 = knowledge_graph_get(&conn, &course.id).unwrap();
        let null_node = graph2.nodes.iter().find(|n| n.id == "kp_null").unwrap();
        assert_eq!(null_node.open_mistake_count, 1);
        let m2_node = graph2.nodes.iter().find(|n| n.id == "kp_m2_act").unwrap();
        assert_eq!(m2_node.open_mistake_count, 0);
    }

    #[test]
    fn collect_scoped_kp_ids_and_chunk_map_exclude_deleted_course_and_material_chunks() {
        use crate::materials::{course_create, course_delete};

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mastery_course_del.db")).unwrap();
        let c1 = course_create(&conn, "Del Course", None).unwrap();
        let c2 = course_create(&conn, "Act Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at, deleted_at)
             VALUES ('m_c2_del', ?2, 'pdf', 'Del.pdf', 'del.pdf', 'a', 'ready', ?3, ?3, ?3),
                    ('m_c2_act', ?2, 'pdf', 'Act.pdf', 'act.pdf', 'b', 'ready', ?3, ?3, NULL)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s_del', 'm_c2_del', NULL, 0, 1, 'SDel', 1, 1),
                    ('s_act', 'm_c2_act', NULL, 0, 1, 'SAct', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES ('ch_del', 'm_c2_del', 's_del', 0, 1, 1, 'del', 1),
                    ('ch_act', 'm_c2_act', 's_act', 0, 1, 1, 'act', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_c1_null', ?1, NULL, 'KP C1 Null', 'S', ?3, ?3),
                    ('kp_c2_null', ?2, NULL, 'KP C2 Null', 'S', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
             VALUES ('kp_c2_null', 'ch_del', 1.0),
                    ('kp_c2_null', 'ch_act', 0.9)",
            [],
        )
        .unwrap();

        course_delete(&mut conn, &c1.id).unwrap();

        assert!(collect_scoped_kp_ids(&conn, Some(&c1.id), None, None).unwrap().is_empty());
        assert!(build_mastery_summary_sorted(&conn, Some(&c1.id), None, None).unwrap().is_empty());

        let metrics = compute_kp_mastery_for_ids(&conn, &["kp_c1_null".to_string(), "kp_c2_null".to_string()], now).unwrap();
        assert!(!metrics.contains_key("kp_c1_null"));
        let c2_metric = metrics.get("kp_c2_null").unwrap();
        assert_eq!(c2_metric.chunk_ids, vec!["ch_act".to_string()]);
        assert_eq!(c2_metric.section_ids, HashSet::from(["s_act".to_string()]));
        assert_eq!(
            collect_scoped_kp_ids(&conn, None, Some("m_c2_act"), None).unwrap(),
            vec!["kp_c2_null"]
        );
        assert!(collect_scoped_kp_ids(&conn, None, Some("m_c2_del"), None).unwrap().is_empty());
    }

    #[test]
    fn knowledge_graph_get_scoped_supports_cross_course_plan_and_material_scopes() {
        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("graph_cross_plan.db")).unwrap();
        let now = now_millis();

        let c1 = course_create(&conn, "Calculus", None).unwrap();
        let c2 = course_create(&conn, "Linear Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_c1_in', ?1, 'pdf', 'Calc1.pdf', 'calc1.pdf', 'a', 'ready', ?3, ?3),
                    ('m_c1_out', ?1, 'pdf', 'Calc2.pdf', 'calc2.pdf', 'b', 'ready', ?3, ?3),
                    ('m_c2_in', ?2, 'pdf', 'LA1.pdf', 'la1.pdf', 'c', 'ready', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_calc_in', ?1, 'm_c1_in', 'Limits', 'S1', 5, ?3, ?3),
                    ('kp_calc_out', ?1, 'm_c1_out', 'Integrals', 'S2', 4, ?3, ?3),
                    ('kp_la_in', ?2, 'm_c2_in', 'Eigenvalues', 'S3', 5, ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
             VALUES ('kp_la_in', 'kp_calc_in', 0.9),
                    ('kp_la_in', 'kp_calc_out', 0.5)",
            [],
        )
        .unwrap();

        let cross_plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Cross Course Plan".to_string(),
                goal: None,
                deadline: Some(now + 5 * 86_400_000),
                course_id: None,
                material_ids: vec!["m_c1_in".to_string(), "m_c2_in".to_string()],
            },
        )
        .unwrap();

        let plan_graph =
            knowledge_graph_get_scoped(&conn, None, None, Some(&cross_plan.id)).unwrap();
        let plan_ids: Vec<&str> = plan_graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(plan_ids.contains(&"kp_calc_in"));
        assert!(plan_ids.contains(&"kp_la_in"));
        assert!(!plan_ids.contains(&"kp_calc_out"));
        assert_eq!(plan_graph.edges.len(), 1);
        assert_eq!(plan_graph.edges[0].from_id, "kp_calc_in");
        assert_eq!(plan_graph.edges[0].to_id, "kp_la_in");

        let mat_graph =
            knowledge_graph_get_scoped(&conn, None, Some("m_c1_in"), None).unwrap();
        assert_eq!(mat_graph.course_id, c1.id);
        assert_eq!(mat_graph.nodes.len(), 1);
        assert_eq!(mat_graph.nodes[0].id, "kp_calc_in");
        assert!(mat_graph.edges.is_empty());

        let err = knowledge_graph_get_scoped(&conn, None, None, None).unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[test]
    fn mastery_applies_attempt_recency_decay() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mastery_recency.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let course = course_create(&conn, "Recency Course", None).unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_improving', ?1, 'Improving', 'Old fail then recent pass', ?2, ?2),
                    ('kp_regressing', ?1, 'Regressing', 'Old pass then recent fail', ?2, ?2),
                    ('kp_stale_only', ?1, 'Stale Only', 'Single old pass 45 days ago', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_imp', ?1, 'short_answer', 'intermediate', 'Q1', '[]', 'A', ?2, ?2),
                    ('q_reg', ?1, 'short_answer', 'intermediate', 'Q2', '[]', 'A', ?2, ?2),
                    ('q_stale', ?1, 'short_answer', 'challenge', 'Q3', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id)
             VALUES ('q_imp', 'kp_improving'),
                    ('q_reg', 'kp_regressing'),
                    ('q_stale', 'kp_stale_only')",
            [],
        )
        .unwrap();

        // kp_improving: failed 28 days ago (recency = 0.25), aced today (recency = 1.0) -> weighted acc = 1.0 / 1.25 = 0.80
        // kp_regressing: aced 28 days ago (recency = 0.25), failed today (recency = 1.0) -> weighted acc = 0.25 / 1.25 = 0.20
        // kp_stale_only: aced 42 days ago (recency = 0.125 * 1.3 = 0.1625) -> decayed evidence, cannot remain mastered
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_imp_old', 'q_imp', '\"x\"', 0, 0.0, 1.0, ?1, ?1),
                    ('a_imp_new', 'q_imp', '\"A\"', 1, 1.0, 1.0, ?2, ?2),
                    ('a_reg_old', 'q_reg', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_reg_new', 'q_reg', '\"x\"', 0, 0.0, 1.0, ?2, ?2),
                    ('a_stale', 'q_stale', '\"A\"', 1, 1.0, 1.0, ?3, ?3)",
            params![now - 28 * day_ms, now, now - 42 * day_ms],
        )
        .unwrap();

        let metrics = compute_kp_mastery_for_ids(
            &conn,
            &[
                "kp_improving".to_string(),
                "kp_regressing".to_string(),
                "kp_stale_only".to_string(),
            ],
            now,
        )
        .unwrap();

        let imp = metrics.get("kp_improving").unwrap();
        let reg = metrics.get("kp_regressing").unwrap();
        let stale = metrics.get("kp_stale_only").unwrap();

        assert!(
            (imp.accuracy.unwrap() - 0.8).abs() < 1e-4,
            "expected recency-weighted accuracy ~0.80, got {:?}",
            imp.accuracy
        );
        assert!(
            (reg.accuracy.unwrap() - 0.2).abs() < 1e-4,
            "expected recency-weighted accuracy ~0.20, got {:?}",
            reg.accuracy
        );
        assert!(imp.mastery_score > reg.mastery_score + 0.5);
        assert_eq!(imp.tier, "mastered");
        assert_eq!(reg.tier, "weak");

        assert!(
            stale.mastery_score < 0.45 && stale.tier == "weak",
            "stale 42-day-old single attempt should decay below mastered, got score={} tier={}",
            stale.mastery_score,
            stale.tier
        );
    }

    #[test]
    fn mastery_applies_difficulty_weighting_and_prevents_trivial_basic_mastery() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mastery_diff.db")).unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Difficulty Course", None).unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_one_basic', ?1, 'One Basic', 'Single basic MCQ', ?2, ?2),
                    ('kp_many_basic', ?1, 'Many Basic', 'Three basic MCQs', ?2, ?2),
                    ('kp_one_challenge', ?1, 'One Challenge', 'Single challenge', ?2, ?2),
                    ('kp_pass_hard_fail_basic', ?1, 'Pass Hard Fail Basic', 'Mixed A', ?2, ?2),
                    ('kp_pass_basic_fail_hard', ?1, 'Pass Basic Fail Hard', 'Mixed B', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_b1', ?1, 'mcq', 'basic', 'Basic 1', '[]', 'A', ?2, ?2),
                    ('q_b2', ?1, 'mcq', 'basic', 'Basic 2', '[]', 'A', ?2, ?2),
                    ('q_ch1', ?1, 'proof', 'challenge', 'Challenge 1', '[]', 'A', ?2, ?2),
                    ('q_m1_b', ?1, 'mcq', 'basic', 'Mix1 Basic', '[]', 'A', ?2, ?2),
                    ('q_m1_h', ?1, 'proof', 'challenge', 'Mix1 Hard', '[]', 'A', ?2, ?2),
                    ('q_m2_b', ?1, 'mcq', 'basic', 'Mix2 Basic', '[]', 'A', ?2, ?2),
                    ('q_m2_h', ?1, 'proof', 'challenge', 'Mix2 Hard', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id)
             VALUES ('q_b1', 'kp_one_basic'),
                    ('q_b2', 'kp_many_basic'),
                    ('q_ch1', 'kp_one_challenge'),
                    ('q_m1_b', 'kp_pass_hard_fail_basic'),
                    ('q_m1_h', 'kp_pass_hard_fail_basic'),
                    ('q_m2_b', 'kp_pass_basic_fail_hard'),
                    ('q_m2_h', 'kp_pass_basic_fail_hard')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_b1', 'q_b1', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_b2_1', 'q_b2', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_b2_2', 'q_b2', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_b2_3', 'q_b2', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_ch1', 'q_ch1', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_m1_b', 'q_m1_b', '\"B\"', 0, 0.0, 1.0, ?1, ?1),
                    ('a_m1_h', 'q_m1_h', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_m2_b', 'q_m2_b', '\"A\"', 1, 1.0, 1.0, ?1, ?1),
                    ('a_m2_h', 'q_m2_h', '\"B\"', 0, 0.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();

        let ids: Vec<String> = [
            "kp_one_basic",
            "kp_many_basic",
            "kp_one_challenge",
            "kp_pass_hard_fail_basic",
            "kp_pass_basic_fail_hard",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let metrics = compute_kp_mastery_for_ids(&conn, &ids, now).unwrap();

        let one_basic = metrics.get("kp_one_basic").unwrap();
        let many_basic = metrics.get("kp_many_basic").unwrap();
        let one_challenge = metrics.get("kp_one_challenge").unwrap();
        let pass_hard = metrics.get("kp_pass_hard_fail_basic").unwrap();
        let pass_basic = metrics.get("kp_pass_basic_fail_hard").unwrap();

        assert_eq!(one_basic.tier, "learning");
        assert!((one_basic.mastery_score - 0.7).abs() < 1e-6);
        assert_eq!(many_basic.tier, "learning");
        assert!(many_basic.mastery_score <= BASIC_ONLY_ATTEMPT_CAP + 1e-6);
        assert_eq!(one_challenge.tier, "mastered");
        assert!((one_challenge.mastery_score - 1.0).abs() < 1e-6);

        // challenge weight (1.3) > basic weight (0.7): 1.3/2.0 = 0.65 vs 0.7/2.0 = 0.35
        assert!((pass_hard.mastery_score - 0.65).abs() < 1e-6);
        assert!((pass_basic.mastery_score - 0.35).abs() < 1e-6);
        assert!(pass_hard.mastery_score > pass_basic.mastery_score);
    }

    #[test]
    fn mastery_prerequisite_gating_caps_dependent_kp_when_direct_prereq_is_weak() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mastery_prereq_gate.db")).unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Prereq Gating Course", None).unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_pre_weak', ?1, 'Limits', 'Prereq', ?2, ?2),
                    ('kp_dep', ?1, 'Derivatives', 'Dependent', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
             VALUES ('kp_dep', 'kp_pre_weak', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_dep', ?1, 'proof', 'challenge', 'Hard deriv', '[]', 'A', ?2, ?2),
                    ('q_pre', ?1, 'short_answer', 'intermediate', 'Limit Q', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id)
             VALUES ('q_dep', 'kp_dep'), ('q_pre', 'kp_pre_weak')",
            [],
        )
        .unwrap();
        // Dependent KP aces a challenge question, while direct prereq has 0 attempts (weak).
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_dep', 'q_dep', '\"A\"', 1, 1.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();

        // Both batch query and single-KP query must apply the prerequisite gating cap!
        let batch = compute_kp_mastery_for_ids(
            &conn,
            &["kp_pre_weak".to_string(), "kp_dep".to_string()],
            now,
        )
        .unwrap();
        assert_eq!(batch.get("kp_pre_weak").unwrap().tier, "weak");
        let dep_batch = batch.get("kp_dep").unwrap();
        assert_eq!(dep_batch.tier, "learning");
        assert!(dep_batch.mastery_score <= PREREQ_GATED_MAX_SCORE + 1e-6);
        assert_eq!(dep_batch.mastery_pct, 75);

        let single = compute_kp_mastery_for_ids(&conn, &["kp_dep".to_string()], now).unwrap();
        let dep_single = single.get("kp_dep").unwrap();
        assert_eq!(dep_single.tier, "learning");
        assert!(dep_single.mastery_score <= PREREQ_GATED_MAX_SCORE + 1e-6);

        // Once direct prerequisite becomes non-weak (e.g. learning/mastered), cap lifts.
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_pre', 'q_pre', '\"A\"', 1, 0.6, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();
        let after = compute_kp_mastery_for_ids(
            &conn,
            &["kp_pre_weak".to_string(), "kp_dep".to_string()],
            now,
        )
        .unwrap();
        assert_eq!(after.get("kp_pre_weak").unwrap().tier, "learning");
        let dep_after = after.get("kp_dep").unwrap();
        assert_eq!(dep_after.tier, "mastered");
        assert!((dep_after.mastery_score - 1.0).abs() < 1e-6);
    }

    #[test]
    fn mastery_integrates_teachback_transfer_and_scaffolding_hints_discount() {
        use crate::learning::evidence::{
            LearningEvidenceInput, LearningEvidenceSource, record_learning_evidence,
        };

        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mastery_evidence.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let course = course_create(&conn, "Evidence Mastery Course", None).unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('kp_tb', ?1, 'Teachback KP', 'Feynman teach-back', ?2, ?2),
                    ('kp_tr_stale', ?1, 'Stale Transfer KP', 'Old transfer', ?2, ?2),
                    ('kp_scaf_clean', ?1, 'Scaffolding No Hints', '0 hints', ?2, ?2),
                    ('kp_scaf_hinted', ?1, 'Scaffolding Many Hints', '4 hints', ?2, ?2),
                    ('kp_blend', ?1, 'Basic Attempt + Transfer', 'Blended', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        // 1. Fresh teachback evidence with score 0.92 achieves mastered
        record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: "kp_tb".to_string(),
                source_kind: LearningEvidenceSource::Teachback,
                score: 0.92,
                difficulty_weight: Some(1.0),
                hints_used: Some(0),
                confidence: Some(5),
                metadata_json: None,
                created_at: Some(now),
            },
        )
        .unwrap();

        // 2. Stale 42-day-old transfer evidence decays below mastered
        record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: "kp_tr_stale".to_string(),
                source_kind: LearningEvidenceSource::Transfer,
                score: 1.0,
                difficulty_weight: Some(1.0),
                hints_used: Some(0),
                confidence: Some(4),
                metadata_json: None,
                created_at: Some(now - 42 * day_ms),
            },
        )
        .unwrap();

        // 3. Scaffolding with 0 hints vs 4 hints (two sessions so weight_sum >= 1.0)
        for _ in 0..2 {
            record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: "kp_scaf_clean".to_string(),
                    source_kind: LearningEvidenceSource::Scaffolding,
                    score: 1.0,
                    difficulty_weight: Some(1.0),
                    hints_used: Some(0),
                    confidence: None,
                    metadata_json: None,
                    created_at: Some(now),
                },
            )
            .unwrap();
            record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: "kp_scaf_hinted".to_string(),
                    source_kind: LearningEvidenceSource::Scaffolding,
                    score: 1.0,
                    difficulty_weight: Some(1.0),
                    hints_used: Some(4),
                    confidence: None,
                    metadata_json: None,
                    created_at: Some(now),
                },
            )
            .unwrap();
        }

        // 4. Basic MCQ attempt (capped at 0.70 alone) + strong transfer lifts into mastered
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_blend', ?1, 'mcq', 'basic', 'Basic Q', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES ('q_blend', 'kp_blend')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_blend', 'q_blend', '\"A\"', 1, 1.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();
        record_learning_evidence(
            &conn,
            LearningEvidenceInput {
                kp_id: "kp_blend".to_string(),
                source_kind: LearningEvidenceSource::Transfer,
                score: 0.95,
                difficulty_weight: Some(1.0),
                hints_used: Some(0),
                confidence: Some(5),
                metadata_json: None,
                created_at: Some(now),
            },
        )
        .unwrap();

        let ids: Vec<String> = [
            "kp_tb",
            "kp_tr_stale",
            "kp_scaf_clean",
            "kp_scaf_hinted",
            "kp_blend",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let metrics = compute_kp_mastery_for_ids(&conn, &ids, now).unwrap();

        let tb = metrics.get("kp_tb").unwrap();
        assert_eq!(tb.tier, "mastered");
        assert!((tb.mastery_score - 0.92).abs() < 1e-6);

        let stale = metrics.get("kp_tr_stale").unwrap();
        assert_eq!(stale.tier, "weak");
        assert!(stale.mastery_score < 0.25);

        let scaf_clean = metrics.get("kp_scaf_clean").unwrap();
        let scaf_hinted = metrics.get("kp_scaf_hinted").unwrap();
        assert_eq!(scaf_clean.tier, "learning", "scaffolding-only should cap below mastered");
        assert!(scaf_clean.mastery_score <= SCAFFOLDING_ONLY_EVIDENCE_CAP + 1e-6);
        assert!(
            scaf_clean.mastery_score > scaf_hinted.mastery_score + 0.15,
            "scaffolding with 4 hints ({}) must be discounted below 0 hints ({})",
            scaf_hinted.mastery_score,
            scaf_clean.mastery_score
        );

        let blend = metrics.get("kp_blend").unwrap();
        assert_eq!(blend.tier, "mastered");
        assert!((blend.mastery_score - (0.60 * 0.70 + 0.40 * 0.95)).abs() < 1e-6);
    }

    #[test]
    fn answering_new_flashcard_good_preserves_monotonic_mastery_and_empty_material_does_not_leak_course_kps() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mastery_monotonic.db")).unwrap();
        let now = now_millis();
        let day_ms = 86_400_000_i64;
        let course = course_create(&conn, "Monotonic Course", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_with_kp', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'h1', 'ready', ?2, ?2),
                    ('m_empty_kp', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'h2', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_mono', ?1, 'm_with_kp', 'Eigenvalues', 'Core KP', ?2, ?2),
                    ('kp_secondary', ?1, 'm_with_kp', 'Secondary KP', 'Weighted KP', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        // 1. Material without KPs must return empty KP set instead of leaking course-wide KPs!
        assert!(
            collect_scoped_kp_ids(&conn, Some(&course.id), Some("m_empty_kp"), None)
                .unwrap()
                .is_empty()
        );

        // 2. Mastered via intermediate question attempt (score = 1.0 -> mastery = 1.0).
        //    Secondary KP linked with weight = 0.25 must reflect question_kp.weight (0.25 < mastered).
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_mono', ?1, 'short_answer', 'intermediate', 'Solve Av=lv', '[]', 'det=0', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_mono', 'kp_mono', 1.0),
                    ('q_mono', 'kp_secondary', 0.25)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('att_mono', 'q_mono', '\"det=0\"', 1, 1.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();

        let before = compute_kp_mastery_for_ids(
            &conn,
            &["kp_mono".to_string(), "kp_secondary".to_string()],
            now,
        )
        .unwrap();
        let score_before = before.get("kp_mono").unwrap().mastery_score;
        assert!((score_before - 1.0).abs() < 1e-6);
        assert_eq!(before.get("kp_mono").unwrap().tier, "mastered");
        assert!(
            (before.get("kp_secondary").unwrap().mastery_score - 0.25).abs() < 1e-6,
            "question_kp.weight=0.25 should scale attempt evidence factor"
        );

        // 3. Learner answers a brand-new flashcard with FSRS Good (reps=1, stability≈2.3, state='review', due in 2d).
        //    Mastery MUST NOT drop from 1.0 (mastered) down to 0.66 (learning)!
        conn.execute(
            "INSERT INTO review_card (id, course_id, kp_id, front, back, state, reps, lapses, stability, difficulty, due_at, last_review_at, created_at, updated_at)
             VALUES ('rc_good_1', ?1, 'kp_mono', 'Q', 'A', 'review', 1, 0, 2.31, 5.2, ?2, ?3, ?3, ?3)",
            params![course.id, now + 2 * day_ms, now],
        )
        .unwrap();
        let after_good =
            compute_kp_mastery_for_ids(&conn, &["kp_mono".to_string()], now).unwrap();
        let m_after_good = after_good.get("kp_mono").unwrap();
        assert!(
            m_after_good.mastery_score >= score_before - 1e-9,
            "positive FSRS Good review must not downgrade mastery: before={score_before}, after={}",
            m_after_good.mastery_score
        );
        assert_eq!(m_after_good.tier, "mastered");

        // 4. Batching > 200 KP IDs works without hitting SQLite variable limit.
        let mut bulk_ids = vec!["kp_mono".to_string()];
        for idx in 0..420 {
            bulk_ids.push(format!("kp_missing_{idx}"));
        }
        let bulk_res = compute_kp_mastery_for_ids(&conn, &bulk_ids, now).unwrap();
        assert_eq!(bulk_res.len(), 1);
        assert!(bulk_res.contains_key("kp_mono"));
    }
}
