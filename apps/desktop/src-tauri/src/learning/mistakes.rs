use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::export::{ExportFormat, ExportResult, docx, html, markdown, pdf};
use crate::learning::mastery::MATERIAL_KP_IDS_SQL;
#[cfg(test)]
use crate::learning::practice::{QuestionView, question_get};
use crate::llm::vision_bridge::analyze_mistake_image_with_sidecar;
use crate::settings::get_settings;
use crate::state::AppState;
use crate::tasks::chunks_resolve;
use crate::tasks::runner::start_skill_task_bg_with_params;
use crate::tasks::types::{RunSkillRequest, TaskEmitter, TaskView};

pub const VALID_MISTAKE_ERROR_TYPES: [&str; 5] = [
    "concept_unclear",
    "misread_question",
    "calculation_error",
    "method_unknown",
    "knowledge_gap",
];

pub fn normalize_error_type(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "concept_unclear" | "concept" => Some("concept_unclear"),
        "misread_question" | "misread" | "careless" => Some("misread_question"),
        "calculation_error" | "calculation" => Some("calculation_error"),
        "method_unknown" | "method_missing" | "reasoning" => Some("method_unknown"),
        "knowledge_gap" | "other" => Some("knowledge_gap"),
        _ => None,
    }
}

pub fn normalize_mistake_status(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "open" => Some("open"),
        "reviewed" => Some("reviewed"),
        "resolved" => Some("resolved"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MistakeView {
    pub id: String,
    pub course_id: String,
    pub question_id: Option<String>,
    pub attempt_id: Option<String>,
    pub kp_id: Option<String>,
    pub kp_ids: Vec<String>,
    pub kp_title: Option<String>,
    pub status: String,
    pub error_type: String,
    pub error_reason: Option<String>,
    pub diagnosis: Option<String>,
    pub flawed_rule: Option<String>,
    pub invariant_rule: Option<String>,
    pub verified_by_attempt_id: Option<String>,
    pub source_image_path: Option<String>,
    pub stem: String,
    pub notes: Option<String>,
    pub answer_key: Option<String>,
    pub explanation: Option<String>,
    pub variant_question_ids: Vec<String>,
    pub variant_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeCreateFromImageRequest {
    pub course_id: String,
    pub image_path: String,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MistakeCreateFromImageResult {
    pub mistake: MistakeView,
    pub ocr_text: String,
    pub vision_used: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeUpdateStatusRequest {
    pub mistake_id: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub error_type: Option<String>,
    #[serde(default)]
    pub error_reason: Option<String>,
    #[serde(default)]
    pub diagnosis: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeExportRequest {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub error_type: Option<String>,
    #[serde(default)]
    pub mistake_ids: Option<Vec<String>>,
    pub format: ExportFormat,
    pub output_path: String,
    #[serde(default = "default_true_bool")]
    pub include_citations: bool,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct MistakeListFilter {
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub kp_id: Option<String>,
    pub status: Option<String>,
    pub error_type: Option<String>,
}

const MISTAKES_BATCH_SIZE: usize = 200;

// Bind the selector's file ID to an existing numbered parameter, preserving
// the positions of any anonymous placeholders that follow in batch queries.
fn material_kp_filter(index: usize) -> String {
    let ids = MATERIAL_KP_IDS_SQL.replace('?', &format!("?{index}"));
    format!("(?{index} IS NULL OR kp.id IN ({ids}))")
}

// Bind the optional file scope once (?1) before the batch's anonymous placeholders.
fn scoped_batch_params<'a>(
    material_id: Option<&'a str>,
    ids: &'a [String],
) -> impl rusqlite::Params + 'a {
    params_from_iter(std::iter::once(material_id).chain(ids.iter().map(|id| Some(id.as_str()))))
}

fn load_variant_question_ids(
    conn: &Connection,
    mistake_ids: &[String],
    material_id: Option<&str>,
) -> AppResult<HashMap<String, Vec<String>>> {
    if mistake_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut unique_ids = Vec::with_capacity(mistake_ids.len());
    let mut seen = HashSet::with_capacity(mistake_ids.len());
    for id in mistake_ids {
        if seen.insert(id.clone()) {
            unique_ids.push(id.clone());
        }
    }

    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for batch in unique_ids.chunks(MISTAKES_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT mv.mistake_id, mv.question_id
             FROM mistake_variant mv
             JOIN question q ON q.id = mv.question_id
             LEFT JOIN material qm ON qm.id = q.material_id
             WHERE (?1 IS NULL OR q.material_id = ?1)
               AND mv.mistake_id IN ({placeholders})
               AND q.deleted_at IS NULL
               AND (q.material_id IS NULL OR qm.deleted_at IS NULL)
             ORDER BY mv.created_at DESC, q.created_at DESC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(scoped_batch_params(material_id, batch), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (mid, qid) = row?;
            out.entry(mid).or_default().push(qid);
        }
    }
    Ok(out)
}

struct RawMistakeRow {
    id: String,
    course_id: String,
    question_id: Option<String>,
    attempt_id: Option<String>,
    kp_id: Option<String>,
    kp_title: Option<String>,
    status: String,
    error_type: String,
    error_reason: Option<String>,
    diagnosis: Option<String>,
    flawed_rule: Option<String>,
    invariant_rule: Option<String>,
    verified_by_attempt_id: Option<String>,
    source_image_path: Option<String>,
    stem: String,
    notes: Option<String>,
    answer_key: Option<String>,
    explanation: Option<String>,
    created_at: i64,
    updated_at: i64,
}

fn load_mistake_kp_ids(
    conn: &Connection,
    raw: &[RawMistakeRow],
    material_id: Option<&str>,
) -> AppResult<HashMap<String, Vec<String>>> {
    let kp_filter = material_kp_filter(1);
    let mut question_ids: Vec<String> = Vec::new();
    let mut seen_q = HashSet::new();
    for r in raw {
        if let Some(ref qid) = r.question_id
            && seen_q.insert(qid.clone())
        {
            question_ids.push(qid.clone());
        }
    }

    let mut by_question: HashMap<String, Vec<String>> = HashMap::new();
    for batch in question_ids.chunks(MISTAKES_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT qk.question_id, qk.kp_id
             FROM question_kp qk
             JOIN knowledge_point kp ON kp.id = qk.kp_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE {kp_filter}
               AND qk.question_id IN ({placeholders})
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
             ORDER BY qk.weight DESC, kp.created_at ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(scoped_batch_params(material_id, batch), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (qid, kid) = row?;
            let list = by_question.entry(qid).or_default();
            if !list.contains(&kid) {
                list.push(kid);
            }
        }
    }

    let mut direct_kp_ids: Vec<String> = Vec::new();
    let mut seen_direct = HashSet::new();
    for r in raw {
        if let Some(ref kid) = r.kp_id
            && seen_direct.insert(kid.clone())
        {
            direct_kp_ids.push(kid.clone());
        }
    }

    let mut active_direct_kps: HashSet<String> = HashSet::new();
    for batch in direct_kp_ids.chunks(MISTAKES_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT kp.id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE {kp_filter}
               AND kp.id IN ({placeholders})
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(scoped_batch_params(material_id, batch), |r| r.get::<_, String>(0))?;
        for row in rows {
            active_direct_kps.insert(row?);
        }
    }

    let mut out = HashMap::with_capacity(raw.len());
    for r in raw {
        let mut kids = Vec::new();
        if let Some(ref kid) = r.kp_id
            && active_direct_kps.contains(kid)
        {
            kids.push(kid.clone());
        }
        if let Some(ref qid) = r.question_id
            && let Some(q_kids) = by_question.get(qid)
        {
            for kid in q_kids {
                if !kids.contains(kid) {
                    kids.push(kid.clone());
                }
            }
        }
        out.insert(r.id.clone(), kids);
    }
    Ok(out)
}

fn hydrate_mistake_views(
    conn: &Connection,
    raw: Vec<RawMistakeRow>,
    material_id: Option<&str>,
) -> AppResult<Vec<MistakeView>> {
    let ids: Vec<String> = raw.iter().map(|r| r.id.clone()).collect();
    let mut variants_map = load_variant_question_ids(conn, &ids, material_id)?;
    let mut kps_map = load_mistake_kp_ids(conn, &raw, material_id)?;

    let mut out = Vec::with_capacity(raw.len());
    for row in raw {
        let variant_question_ids = variants_map.remove(&row.id).unwrap_or_default();
        let kp_ids = kps_map.remove(&row.id).unwrap_or_default();
        let show_kp = row.kp_id.as_ref().is_some_and(|id| kp_ids.contains(id));
        let variant_count = variant_question_ids.len() as i64;
        let normalized_type = normalize_error_type(&row.error_type)
            .unwrap_or("knowledge_gap")
            .to_string();
        out.push(MistakeView {
            id: row.id,
            course_id: row.course_id,
            question_id: row.question_id,
            attempt_id: row.attempt_id,
            kp_id: if show_kp { row.kp_id } else { None },
            kp_ids,
            kp_title: if show_kp { row.kp_title } else { None },
            status: row.status,
            error_type: normalized_type,
            error_reason: row.error_reason,
            diagnosis: row.diagnosis,
            flawed_rule: row.flawed_rule,
            invariant_rule: row.invariant_rule,
            verified_by_attempt_id: row.verified_by_attempt_id,
            source_image_path: row.source_image_path,
            stem: row.stem,
            notes: row.notes,
            answer_key: row.answer_key,
            explanation: row.explanation,
            variant_question_ids,
            variant_count,
            created_at: row.created_at,
            updated_at: row.updated_at,
        });
    }
    Ok(out)
}

// The original question owns the mistake. For older records without a document
// link, use the selected KP or an unambiguous file inferred from question_kp.
pub(crate) const MISTAKE_MATERIAL_SQL: &str = "COALESCE(
    q_raw.material_id, kp.material_id,
    (SELECT CASE WHEN MIN(k.material_id) = MAX(k.material_id) THEN MIN(k.material_id) END
     FROM question_kp qk
     JOIN knowledge_point k ON k.id = qk.kp_id AND k.deleted_at IS NULL
     JOIN material doc ON doc.id = k.material_id AND doc.deleted_at IS NULL
     WHERE qk.question_id = m.question_id AND doc.course_id = m.course_id)
)";

/// Both the full mistake list and lightweight study signals must use the
/// same material visibility, plan membership and knowledge point filters.
fn mistake_scope_sql(filter: &MistakeListFilter) -> AppResult<(String, Vec<SqlValue>)> {
    let mut clauses = vec![
        "m.deleted_at IS NULL".to_string(),
        "c.deleted_at IS NULL".to_string(),
        "(kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
        "(q_raw.id IS NULL OR q_raw.material_id IS NULL OR qm.deleted_at IS NULL)".to_string(),
        "(kp.id IS NOT NULL OR q_raw.material_id IS NOT NULL OR m.question_id IS NULL OR NOT EXISTS (SELECT 1 FROM question_kp qk_all WHERE qk_all.question_id = m.question_id) OR EXISTS (SELECT 1 FROM question_kp qk_act JOIN knowledge_point kp_act ON kp_act.id = qk_act.kp_id AND kp_act.deleted_at IS NULL LEFT JOIN material km_act ON km_act.id = kp_act.material_id WHERE qk_act.question_id = m.question_id AND (kp_act.material_id IS NULL OR km_act.deleted_at IS NULL)))".to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();
    let mut idx = 1usize;

    if let Some(cid) = filter
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push(format!("m.course_id = ?{idx}"));
        bind.push(SqlValue::Text(cid.to_string()));
        idx += 1;
    }

    if let Some(mid) = filter.material_id.as_deref().map(str::trim) {
        if mid.is_empty() {
            return Err(AppError::invalid_input("materialId cannot be empty"));
        }
        clauses.push(format!("{MISTAKE_MATERIAL_SQL} = ?{idx}"));
        bind.push(SqlValue::Text(mid.to_string()));
        idx += 1;
    }

    if let Some(pid) = filter
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push(format!(
            "(
                q_raw.material_id IN (
                    SELECT pm0.material_id
                    FROM plan_material pm0
                    JOIN material m0 ON m0.id = pm0.material_id
                    WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                )
                OR kp_raw.material_id IN (
                    SELECT pm0.material_id
                    FROM plan_material pm0
                    JOIN material m0 ON m0.id = pm0.material_id
                    WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                )
                OR (
                    m.question_id IS NOT NULL
                    AND EXISTS (
                        SELECT 1
                        FROM question_kp qk_p
                        JOIN knowledge_point kp_p ON kp_p.id = qk_p.kp_id AND kp_p.deleted_at IS NULL
                        JOIN material m_p ON m_p.id = kp_p.material_id
                        WHERE qk_p.question_id = m.question_id
                          AND m_p.deleted_at IS NULL
                          AND kp_p.material_id IN (
                              SELECT pm0.material_id
                              FROM plan_material pm0
                              JOIN material m0 ON m0.id = pm0.material_id
                              WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                          )
                    )
                )
                OR (
                    (kp_raw.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx}))
                    AND (q_raw.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx}))
                    AND (
                        m.question_id IS NULL
                        OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx})
                        OR NOT EXISTS (
                            SELECT 1
                            FROM question_kp qk_p2
                            JOIN knowledge_point kp_p2 ON kp_p2.id = qk_p2.kp_id AND kp_p2.deleted_at IS NULL
                            LEFT JOIN material m_p2 ON m_p2.id = kp_p2.material_id
                            WHERE qk_p2.question_id = m.question_id
                              AND kp_p2.material_id IS NOT NULL
                              AND (m_p2.id IS NULL OR m_p2.deleted_at IS NULL)
                        )
                    )
                    AND (
                        m.course_id = (SELECT course_id FROM study_plan WHERE id = ?{idx} AND deleted_at IS NULL)
                        OR m.course_id IN (
                            SELECT DISTINCT m2.course_id
                            FROM plan_material pm2
                            JOIN material m2 ON m2.id = pm2.material_id
                            WHERE pm2.plan_id = ?{idx} AND m2.deleted_at IS NULL
                        )
                    )
                )
            )"
        ));
        bind.push(SqlValue::Text(pid.to_string()));
        idx += 1;
    }

    if let Some(kid) = filter
        .kp_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clauses.push(format!(
            "(
                (kp.id IS NOT NULL AND m.kp_id = ?{idx})
                OR (
                    m.question_id IS NOT NULL
                    AND EXISTS (
                        SELECT 1
                        FROM question_kp qk_f
                        JOIN knowledge_point kp_f ON kp_f.id = qk_f.kp_id AND kp_f.deleted_at IS NULL
                        LEFT JOIN material km_f ON km_f.id = kp_f.material_id
                        WHERE qk_f.question_id = m.question_id
                          AND qk_f.kp_id = ?{idx}
                          AND (kp_f.material_id IS NULL OR km_f.deleted_at IS NULL)
                    )
                )
            )"
        ));
        bind.push(SqlValue::Text(kid.to_string()));
        idx += 1;
    }

    if let Some(st) = filter
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let norm = normalize_mistake_status(st)
            .ok_or_else(|| AppError::invalid_input(format!("Invalid mistake status: {st}")))?;
        clauses.push(format!("m.status = ?{idx}"));
        bind.push(SqlValue::Text(norm.to_string()));
        idx += 1;
    }

    if let Some(et) = filter
        .error_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let norm = normalize_error_type(et)
            .ok_or_else(|| AppError::invalid_input(format!("Invalid errorType: {et}")))?;
        clauses.push(format!("m.error_type = ?{idx}"));
        bind.push(SqlValue::Text(norm.to_string()));
    }

    let scope = format!(
        "FROM mistake m
         JOIN course c ON c.id = m.course_id
         LEFT JOIN knowledge_point kp ON kp.id = m.kp_id AND kp.deleted_at IS NULL
         LEFT JOIN knowledge_point kp_raw ON kp_raw.id = m.kp_id
         LEFT JOIN material km ON km.id = kp_raw.material_id
         LEFT JOIN question q_raw ON q_raw.id = m.question_id
         LEFT JOIN material qm ON qm.id = q_raw.material_id
         LEFT JOIN question q ON q.id = m.question_id AND q.deleted_at IS NULL
         WHERE {}",
        clauses.join(" AND ")
    );
    Ok((scope, bind))
}

/// Count each mistake once, including reviewed items awaiting verification
/// unless the caller asks for open items only. No answer or variant loads.
pub(crate) fn unresolved_mistake_count(
    conn: &Connection,
    filter: &MistakeListFilter,
) -> AppResult<usize> {
    let (scope, bind) = mistake_scope_sql(filter)?;
    let sql = format!("SELECT COUNT(*) {scope} AND m.status <> 'resolved'");
    let count: i64 = conn.query_row(&sql, params_from_iter(bind), |row| row.get(0))?;
    Ok(usize::try_from(count).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, count))?)
}

pub fn mistakes_list(conn: &Connection, filter: &MistakeListFilter) -> AppResult<Vec<MistakeView>> {
    load_mistakes(conn, filter, None)
}

fn load_mistakes(
    conn: &Connection,
    filter: &MistakeListFilter,
    mistake_id: Option<&str>,
) -> AppResult<Vec<MistakeView>> {
    let (mut scope, mut bind) = mistake_scope_sql(filter)?;
    if let Some(id) = mistake_id {
        scope.push_str(" AND m.id = ?");
        bind.push(SqlValue::Text(id.to_owned()));
    }
    let material_id = filter.material_id.as_deref().map(str::trim);
    let sql = format!(
        "SELECT m.id, m.course_id, m.question_id, m.attempt_id, kp.id, kp.title,
                m.status, m.error_type, m.error_reason, m.diagnosis,
                m.flawed_rule, m.invariant_rule, m.verified_by_attempt_id,
                m.source_image_path, m.stem, m.notes, q.answer_key, q.explanation,
                m.created_at, m.updated_at
         {scope}
         ORDER BY m.updated_at DESC, m.created_at DESC, m.id DESC"
    );

    let mut stmt = conn.prepare(&sql)?;
    let raw = stmt
        .query_map(params_from_iter(bind), |r| {
            Ok(RawMistakeRow {
                id: r.get(0)?,
                course_id: r.get(1)?,
                question_id: r.get(2)?,
                attempt_id: r.get(3)?,
                kp_id: r.get(4)?,
                kp_title: r.get(5)?,
                status: r.get(6)?,
                error_type: r.get(7)?,
                error_reason: r.get(8)?,
                diagnosis: r.get(9)?,
                flawed_rule: r.get(10)?,
                invariant_rule: r.get(11)?,
                verified_by_attempt_id: r.get(12)?,
                source_image_path: r.get(13)?,
                stem: r.get(14)?,
                notes: r.get(15)?,
                answer_key: r.get(16)?,
                explanation: r.get(17)?,
                created_at: r.get(18)?,
                updated_at: r.get(19)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    hydrate_mistake_views(conn, raw, material_id)
}

pub fn mistake_get(conn: &Connection, mistake_id: &str) -> AppResult<MistakeView> {
    mistake_get_scoped(conn, mistake_id, None)
}

pub(crate) fn mistake_get_scoped(
    conn: &Connection,
    mistake_id: &str,
    material_id: Option<&str>,
) -> AppResult<MistakeView> {
    let trimmed = mistake_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("mistakeId cannot be empty"));
    }

    let mut views = load_mistakes(
        conn,
        &MistakeListFilter {
            material_id: material_id.map(str::to_owned),
            ..Default::default()
        },
        Some(trimmed),
    )?;
    views
        .pop()
        .ok_or_else(|| AppError::mistake_not_found(trimmed))
}

const MAX_MISTAKE_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

fn is_allowed_image_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "tiff" | "tif"
    )
}

fn has_valid_image_magic(magic: &[u8]) -> bool {
    magic.starts_with(b"\x89PNG\r\n\x1a\n")
        || (magic.len() >= 3 && magic.starts_with(&[0xFF, 0xD8, 0xFF]))
        || (magic.len() >= 12 && &magic[0..4] == b"RIFF" && &magic[8..12] == b"WEBP")
        || magic.starts_with(b"BM")
        || magic.starts_with(b"GIF87a")
        || magic.starts_with(b"GIF89a")
        || magic.starts_with(&[0x49, 0x49, 0x2A, 0x00])
        || magic.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
        || magic.starts_with(&[0x49, 0x49, 0x2B, 0x00])
        || magic.starts_with(&[0x4D, 0x4D, 0x00, 0x2B])
}

pub async fn mistake_create_from_image(
    state: &Arc<AppState>,
    req: MistakeCreateFromImageRequest,
) -> AppResult<MistakeCreateFromImageResult> {
    mistake_create_from_image_scoped(state, req, None).await
}

fn validate_photo_scope(
    conn: &Connection,
    course_id: &str,
    material_id: Option<&str>,
    kp_id: Option<&str>,
) -> AppResult<()> {
    if let Some(mid) = material_id {
        let belongs: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM material
             WHERE id = ?1 AND course_id = ?2 AND deleted_at IS NULL)",
            params![mid, course_id],
            |r| r.get(0),
        )?;
        if !belongs {
            return Err(AppError::invalid_input(
                "Material does not belong to the selected course",
            ));
        }
    }
    if let Some(kid) = kp_id {
        let kp_filter = material_kp_filter(3);
        let belongs: bool = conn.query_row(
            &format!("SELECT EXISTS(
                SELECT 1 FROM knowledge_point kp
                LEFT JOIN material km ON km.id = kp.material_id
                WHERE kp.id = ?1 AND kp.course_id = ?2 AND kp.deleted_at IS NULL
                  AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
                  AND {kp_filter}
            )"),
            params![kid, course_id, material_id],
            |r| r.get(0),
        )?;
        if !belongs {
            return Err(AppError::invalid_input(format!(
                "Knowledge point '{kid}' does not belong to the selected course or material"
            )));
        }
    }
    Ok(())
}

pub(crate) async fn mistake_create_from_image_scoped(
    state: &Arc<AppState>,
    req: MistakeCreateFromImageRequest,
    material_id: Option<&str>,
) -> AppResult<MistakeCreateFromImageResult> {
    let material_id = material_id.map(str::trim);
    let course_id = req.course_id.trim().to_string();
    if course_id.is_empty() {
        return Err(AppError::invalid_input("courseId cannot be empty"));
    }
    if course_id == crate::db::RESEARCH_LIBRARY_COURSE_ID {
        return Err(AppError::invalid_input(
            "Cannot create study mistakes in system Research Library container",
        ));
    }
    let image_input = req.image_path.trim().to_string();
    if image_input.is_empty() {
        return Err(AppError::invalid_input("imagePath cannot be empty"));
    }

    let explicit_kp = req
        .kp_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let user_notes = req
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    {
        let conn = state.db_read()?;
        let course_implicit: Option<i64> = conn
            .query_row(
                "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
                [&course_id],
                |r| r.get(0),
            )
            .optional()?;
        match course_implicit {
            None => return Err(AppError::course_not_found(&course_id)),
            Some(2) => {
                return Err(AppError::invalid_input(
                    "Cannot create study mistakes in system Research Library container",
                ));
            }
            Some(_) => {}
        }

        validate_photo_scope(&conn, &course_id, material_id, explicit_kp.as_deref())?;
    }

    let src_path = PathBuf::from(&image_input);
    if !src_path.is_file() {
        return Err(AppError::file_not_found(&image_input));
    }

    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !is_allowed_image_ext(&ext) {
        return Err(AppError::unsupported_format(format!(
            "Unsupported mistake image format: .{ext}"
        )));
    }

    let meta = std::fs::metadata(&src_path)?;
    if meta.len() == 0 {
        return Err(AppError::invalid_input("Mistake image file cannot be empty"));
    }
    if meta.len() > MAX_MISTAKE_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Mistake image exceeds maximum allowed size of 20 MiB ({} bytes)",
            meta.len()
        )));
    }
    {
        let mut file = std::fs::File::open(&src_path)?;
        let mut header = [0u8; 16];
        let read_len = file.read(&mut header)?;
        if !has_valid_image_magic(&header[..read_len]) {
            return Err(AppError::unsupported_format(
                "Invalid or corrupted image file header (magic bytes mismatch)",
            ));
        }
    }

    let mistake_id = Uuid::now_v7().to_string();
    let mistakes_root = state.data_dir.join("mistakes");
    std::fs::create_dir_all(&mistakes_root)?;

    let dest_path = mistakes_root.join(format!("{mistake_id}.{ext}"));
    std::fs::copy(&src_path, &dest_path)?;

    let canonical_root = std::fs::canonicalize(&mistakes_root)?;
    let canonical_dest = std::fs::canonicalize(&dest_path)?;
    if !canonical_dest.starts_with(&canonical_root) {
        let _ = std::fs::remove_file(&dest_path);
        return Err(AppError::invalid_input(
            "Mistake image destination escaped confined directory",
        ));
    }

    let dest_str = canonical_dest.to_string_lossy().into_owned();
    let mut warnings: Vec<String> = Vec::new();

    let ocr_text = match crate::ocr::recognize_image_for_state(state, &canonical_dest, 1).await {
        Ok(out) => out.text.trim().to_string(),
        Err(err) => {
            log::warn!("Native/Vision OCR failed for mistake image: {}", err.message);
            warnings.push("ocr_failed_fallback".to_string());
            String::new()
        }
    };

    let vision_outcome = analyze_mistake_image_with_sidecar(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        Some(state.sidecar.as_ref()),
        &canonical_dest,
        &ocr_text,
        tokio_util::sync::CancellationToken::new(),
    )
    .await;
    warnings.extend(vision_outcome.warnings);

    let (stem, answer_key, explanation, diagnosis, suggested_kp_title, error_type) =
        if let Some(ref analysis) = vision_outcome.analysis {
            let resolved_stem = if !analysis.stem.trim().is_empty() {
                analysis.stem.trim().to_string()
            } else if !ocr_text.is_empty() {
                ocr_text.clone()
            } else if let Some(ref n) = user_notes {
                n.clone()
            } else {
                String::new()
            };
            let resolved_type = analysis
                .error_type
                .as_deref()
                .and_then(normalize_error_type)
                .unwrap_or("knowledge_gap")
                .to_string();
            (
                resolved_stem,
                analysis
                    .answer_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                analysis
                    .explanation
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                analysis
                    .diagnosis
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                analysis
                    .suggested_kp_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned),
                resolved_type,
            )
        } else {
            let resolved_stem = if !ocr_text.is_empty() {
                ocr_text.clone()
            } else if let Some(ref n) = user_notes {
                n.clone()
            } else {
                String::new()
            };
            (
                resolved_stem,
                None,
                None,
                None,
                None,
                "knowledge_gap".to_string(),
            )
        };

    if stem.trim().is_empty() {
        let _ = std::fs::remove_file(&canonical_dest);
        return Err(AppError::ocr_failed(
            "No text could be recognized from the mistake image",
        ));
    }

    let now = now_millis();
    let question_id = Uuid::now_v7().to_string();

    let persist_res: AppResult<MistakeView> = (|| {
        let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let tx = conn.transaction()?;

        // OCR is asynchronous. A user can move or remove a file while it runs.
        validate_photo_scope(&tx, &course_id, material_id, explicit_kp.as_deref())?;
        let resolved_kp_id = if explicit_kp.is_some() {
            explicit_kp
        } else if let Some(ref title) = suggested_kp_title {
            let kp_filter = material_kp_filter(3);
            tx.query_row(
                &format!("SELECT kp.id
                 FROM knowledge_point kp
                 LEFT JOIN material km ON km.id = kp.material_id
                 WHERE kp.course_id = ?1
                   AND kp.deleted_at IS NULL
                   AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
                   AND LOWER(TRIM(kp.title)) = LOWER(TRIM(?2))
                   AND {kp_filter}
                 LIMIT 1"),
                params![&course_id, title, material_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        } else {
            None
        };

        tx.execute(
            "INSERT INTO question (
                id, course_id, material_id, section_id, source, kind, difficulty,
                stem, options_json, answer_key, rubric, explanation, tags_json,
                source_task_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, 'manual', 'short_answer', 'intermediate', ?4, '[]', ?5, NULL, ?6, '[\"photo_ocr\"]', NULL, ?7, ?7)",
            params![
                &question_id,
                &course_id,
                material_id,
                &stem,
                answer_key.as_deref().unwrap_or(""),
                &explanation,
                now,
            ],
        )?;

        if let Some(ref kp_id) = resolved_kp_id {
            tx.execute(
                "INSERT INTO question_kp (question_id, kp_id, weight)
                 VALUES (?1, ?2, 1.0)
                 ON CONFLICT(question_id, kp_id) DO NOTHING",
                params![&question_id, kp_id],
            )?;
        }

        let is_zh = get_settings(&tx)
            .ok()
            .and_then(|s| s.output_lang.or(Some(s.ui_lang)))
            .unwrap_or_else(|| "zh-CN".to_string())
            .to_ascii_lowercase()
            .starts_with("zh");
        let photo_reason = if is_zh {
            "拍照 OCR 录入（待 AI 归因分析）".to_string()
        } else {
            "photo_ocr".to_string()
        };

        tx.execute(
            "INSERT INTO mistake (
                id, course_id, question_id, attempt_id, kp_id, status,
                error_type, error_reason, diagnosis, source_image_path,
                stem, notes, created_at, updated_at
             ) VALUES (?1, ?2, ?3, NULL, ?4, 'open', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                &mistake_id,
                &course_id,
                &question_id,
                &resolved_kp_id,
                &error_type,
                Some(photo_reason),
                &diagnosis,
                &dest_str,
                &stem,
                &user_notes,
                now,
            ],
        )?;

        tx.commit()?;
        mistake_get(&conn, &mistake_id)
    })();

    let mistake = match persist_res {
        Ok(m) => m,
        Err(err) => {
            let _ = std::fs::remove_file(&canonical_dest);
            return Err(err);
        }
    };

    Ok(MistakeCreateFromImageResult {
        mistake,
        ocr_text,
        vision_used: vision_outcome.vision_used,
        warnings,
    })
}

pub fn mistake_update_status(
    conn: &Connection,
    req: MistakeUpdateStatusRequest,
) -> AppResult<MistakeView> {
    let mistake_id = req.mistake_id.trim();
    if mistake_id.is_empty() {
        return Err(AppError::invalid_input("mistakeId cannot be empty"));
    }

    let current = mistake_get(conn, mistake_id)?;

    let next_status = match req.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => normalize_mistake_status(raw)
            .ok_or_else(|| AppError::invalid_input(format!("Invalid mistake status: {raw}")))?
            .to_string(),
        None => current.status.clone(),
    };

    let next_error_type = match req
        .error_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => normalize_error_type(raw)
            .ok_or_else(|| AppError::invalid_input(format!("Invalid errorType: {raw}")))?
            .to_string(),
        None => current.error_type.clone(),
    };

    let next_notes = match req.notes {
        Some(n) => {
            let t = n.trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        }
        None => current.notes.clone(),
    };

    let next_reason = match req.error_reason {
        Some(r) => {
            let t = r.trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        }
        None => current.error_reason.clone(),
    };

    let next_diagnosis = match req.diagnosis {
        Some(d) => {
            let t = d.trim().to_string();
            if t.is_empty() { None } else { Some(t) }
        }
        None => current.diagnosis.clone(),
    };

    let next_kp_id = match req.kp_id {
        Some(raw) => {
            let t = raw.trim().to_string();
            if t.is_empty() {
                None
            } else {
                let exists: bool = conn
                    .query_row(
                        "SELECT EXISTS(
                            SELECT 1
                            FROM knowledge_point kp
                            LEFT JOIN material km ON km.id = kp.material_id
                            WHERE kp.id = ?1
                              AND kp.course_id = ?2
                              AND kp.deleted_at IS NULL
                              AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
                        )",
                        params![&t, &current.course_id],
                        |r| r.get::<_, i64>(0),
                    )
                    .map(|v| v != 0)?;
                if !exists {
                    return Err(AppError::invalid_input(format!(
                        "Knowledge point '{t}' not found in course"
                    )));
                }
                Some(t)
            }
        }
        None => current.kp_id.clone(),
    };

    let now = now_millis();
    conn.execute(
        "UPDATE mistake
         SET status = ?1,
             error_type = ?2,
             error_reason = ?3,
             diagnosis = ?4,
             notes = ?5,
             kp_id = ?6,
             updated_at = ?7
         WHERE id = ?8 AND deleted_at IS NULL",
        params![
            &next_status,
            &next_error_type,
            &next_reason,
            &next_diagnosis,
            &next_notes,
            &next_kp_id,
            now,
            mistake_id,
        ],
    )?;

    mistake_get(conn, mistake_id)
}

fn encode_confined_mistake_image(data_dir: &Path, raw_path: &str) -> AppResult<String> {
    let root = data_dir.join("mistakes");
    let canonical_root = std::fs::canonicalize(&root)
        .map_err(|_| AppError::file_not_found("Mistakes image directory not found"))?;
    let canonical_file = std::fs::canonicalize(raw_path)
        .map_err(|_| AppError::file_not_found("Mistake image file not found"))?;
    if !canonical_file.starts_with(&canonical_root) {
        return Err(AppError::invalid_input(
            "Mistake image path is outside allowed storage root",
        ));
    }

    let bytes = std::fs::read(&canonical_file)?;
    let ext = canonical_file
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        _ => "image/png",
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)))
}

pub fn mistake_read_image(
    conn: &Connection,
    data_dir: &Path,
    mistake_id: &str,
) -> AppResult<String> {
    let view = mistake_get(conn, mistake_id)?;
    let raw_path = view
        .source_image_path
        .ok_or_else(|| AppError::file_not_found("Mistake has no attached image"))?;
    encode_confined_mistake_image(data_dir, &raw_path)
}

/// Resolves the mistake's `source_image_path` under `state.db_read()`, immediately drops
/// the read guard, and performs confined disk I/O + base64 encoding outside any DB lock.
pub fn mistake_read_image_from_state(state: &AppState, mistake_id: &str) -> AppResult<String> {
    let raw_path = {
        let conn = state.db_read()?;
        let view = mistake_get(&conn, mistake_id)?;
        view.source_image_path
            .ok_or_else(|| AppError::file_not_found("Mistake has no attached image"))?
    };
    encode_confined_mistake_image(&state.data_dir, &raw_path)
}

#[cfg(test)]
pub(crate) fn mistake_variants_list(
    conn: &Connection,
    mistake_id: &str,
) -> AppResult<Vec<QuestionView>> {
    let view = mistake_get(conn, mistake_id)?;
    let mut out = Vec::with_capacity(view.variant_question_ids.len());
    for qid in &view.variant_question_ids {
        if let Ok(q) = question_get(conn, qid) {
            out.push(q);
        }
    }
    Ok(out)
}

/// Automatically marks any linked parent mistake (`open` or `reviewed`) as `resolved`
/// with `verified_by_attempt_id` and `updated_at = now_ms` when a learner passes a variant question.
pub(crate) fn resolve_mistakes_for_passed_variant(
    conn: &Connection,
    question_id: &str,
    attempt_id: &str,
    now_ms: i64,
) -> AppResult<usize> {
    let trimmed = question_id.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let verified_att = {
        let att = attempt_id.trim();
        if att.is_empty() { None } else { Some(att) }
    };
    let changed = conn.execute(
        "UPDATE mistake
         SET status = 'resolved',
             verified_by_attempt_id = COALESCE(?3, verified_by_attempt_id),
             updated_at = ?1
         WHERE id IN (
             SELECT mv.mistake_id
             FROM mistake_variant mv
             WHERE mv.question_id = ?2
         )
           AND status IN ('open', 'reviewed')
           AND deleted_at IS NULL",
        params![now_ms, trimmed, verified_att],
    )?;
    Ok(changed)
}

pub async fn mistake_classify(
    state: Arc<AppState>,
    mistake_id: String,
    out_lang: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let trimmed = mistake_id.trim().to_string();
    {
        let conn = state.db_read()?;
        let _ = mistake_get(&conn, &trimmed)?;
    }
    let req = RunSkillRequest {
        skill_id: "ks.mistakes.classify".to_string(),
        scope_kind: "mistake".to_string(),
        scope_id: trimmed.clone(),
        section_ids: None,
        detail: None,
        out_lang,
        custom_prompt: None,
        title: None,
    };
    let mut extra_params = serde_json::json!({ "mistakeId": trimmed });
    let normalized_addons = crate::skills::normalize_addon_skill_ids(
        addon_skill_ids.as_deref(),
        Some("ks.mistakes.classify"),
    );
    if !normalized_addons.is_empty()
        && let Some(obj) = extra_params.as_object_mut()
    {
        obj.insert(
            "addonSkillIds".to_string(),
            serde_json::json!(normalized_addons),
        );
    }
    start_skill_task_bg_with_params(state, req, extra_params, emit).await
}

#[allow(clippy::too_many_arguments)]
pub async fn mistake_generate_variants(
    state: Arc<AppState>,
    mistake_id: String,
    count: Option<u32>,
    difficulty: Option<String>,
    out_lang: Option<String>,
    custom_prompt: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let trimmed = mistake_id.trim().to_string();
    {
        let conn = state.db_read()?;
        let _ = mistake_get(&conn, &trimmed)?;
    }
    let count_val = count.unwrap_or(2).clamp(1, 10);
    let diff_val = difficulty
        .as_deref()
        .map(str::trim)
        .filter(|s| matches!(*s, "basic" | "intermediate" | "challenge"))
        .unwrap_or("intermediate")
        .to_string();

    let req = RunSkillRequest {
        skill_id: "ks.mistakes.variant".to_string(),
        scope_kind: "mistake".to_string(),
        scope_id: trimmed.clone(),
        section_ids: None,
        detail: Some(diff_val.clone()),
        out_lang,
        custom_prompt,
        title: None,
    };
    let mut extra_params = serde_json::json!({
        "mistakeId": trimmed,
        "count": count_val,
        "difficulty": diff_val,
    });
    let normalized_addons = crate::skills::normalize_addon_skill_ids(
        addon_skill_ids.as_deref(),
        Some("ks.mistakes.variant"),
    );
    if !normalized_addons.is_empty()
        && let Some(obj) = extra_params.as_object_mut()
    {
        obj.insert(
            "addonSkillIds".to_string(),
            serde_json::json!(normalized_addons),
        );
    }
    start_skill_task_bg_with_params(state, req, extra_params, emit).await
}

pub async fn mistake_export(
    state: &AppState,
    req: MistakeExportRequest,
) -> AppResult<ExportResult> {
    mistake_export_scoped(state, req, None).await
}

pub(crate) async fn mistake_export_scoped(
    state: &AppState,
    req: MistakeExportRequest,
    material_id: Option<String>,
) -> AppResult<ExportResult> {
    let material_id = material_id.map(|id| id.trim().to_owned());
    let out_trimmed = req.output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let keep_ids: Option<HashSet<String>> = match req.mistake_ids.as_ref() {
        None => None,
        Some(ids) => {
            let set: HashSet<String> = ids
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if set.is_empty() {
                return Err(AppError::invalid_input("No mistakes selected to export"));
            }
            Some(set)
        }
    };
    let output_path = PathBuf::from(out_trimmed);
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            output_path.display()
        )));
    }

    let (settings, mistakes, citation_map, doc_title, out_lang) = {
        let conn = state.db_read()?;
        let settings = get_settings(&conn)?;
        let out_lang = settings
            .output_lang
            .clone()
            .unwrap_or_else(|| settings.ui_lang.clone());

        let mut list = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: req.course_id.clone(),
                material_id: material_id.clone(),
                plan_id: req.plan_id.clone(),
                kp_id: None,
                status: req.status.clone(),
                error_type: req.error_type.clone(),
            },
        )?;

        if let Some(ref keep) = keep_ids {
            list.retain(|m| keep.contains(m.id.as_str()));
        }

        if list.is_empty() {
            return Err(AppError::invalid_input(
                "No mistakes matched the export filter",
            ));
        }

        let mut kp_chunk_map: HashMap<String, Vec<(String, i32)>> = HashMap::new();
        let mut all_chunk_ids: Vec<String> = Vec::new();
        if req.include_citations {
            let mut unique_kp_ids: Vec<String> = Vec::new();
            let mut seen_kps: HashSet<String> = HashSet::new();
            for m in &list {
                if let Some(ref kp_id) = m.kp_id
                    && seen_kps.insert(kp_id.clone())
                {
                    unique_kp_ids.push(kp_id.clone());
                }
            }
            for batch in unique_kp_ids.chunks(MISTAKES_BATCH_SIZE) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT kp_id, chunk_id, page_start
                     FROM (
                         SELECT kpc.kp_id AS kp_id,
                                c.id AS chunk_id,
                                c.page_start AS page_start,
                                ROW_NUMBER() OVER (
                                    PARTITION BY kpc.kp_id
                                    ORDER BY c.ord ASC, c.id ASC
                                ) AS rn
                         FROM knowledge_point_chunk kpc
                         JOIN knowledge_point kp ON kp.id = kpc.kp_id AND kp.deleted_at IS NULL
                         LEFT JOIN material km ON km.id = kp.material_id
                         JOIN chunk c ON c.id = kpc.chunk_id
                         JOIN material cm ON cm.id = c.material_id
                         WHERE (?1 IS NULL OR c.material_id = ?1)
                           AND kpc.kp_id IN ({placeholders})
                           AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
                           AND cm.deleted_at IS NULL
                     )
                     WHERE rn <= 3
                     ORDER BY kp_id ASC, rn ASC"
                );
                let mut stmt = conn.prepare(&sql)?;
                let bind = scoped_batch_params(material_id.as_deref(), batch);
                let rows = stmt.query_map(bind, |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i32>(2)?,
                    ))
                })?;
                for row in rows {
                    let (kid, cid, pg) = row?;
                    kp_chunk_map.entry(kid).or_default().push((cid, pg.max(1)));
                }
            }

            let mut seen_chunks: HashSet<String> = HashSet::new();
            for m in &list {
                if let Some(ref kp_id) = m.kp_id
                    && let Some(pairs) = kp_chunk_map.get(kp_id)
                {
                    for (cid, _) in pairs {
                        if seen_chunks.insert(cid.clone()) {
                            all_chunk_ids.push(cid.clone());
                        }
                    }
                }
            }
        }

        let resolved = if req.include_citations && !all_chunk_ids.is_empty() {
            chunks_resolve(&conn, &all_chunk_ids)?
        } else {
            Vec::new()
        };
        let mut cit_map = HashMap::new();
        for rc in resolved {
            cit_map.insert(rc.chunk_id.clone(), rc);
        }

        let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
        let default_title = if is_zh {
            "KnowStar 错题本".to_string()
        } else {
            "KnowStar Mistake Notebook".to_string()
        };
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or(default_title);

        let mut md = format!("# {title}\n\n");
        let canonical_data_dir = std::fs::canonicalize(&state.data_dir).ok();

        for (idx, m) in list.iter().enumerate() {
            md.push_str(&format!(
                "## {}. {}\n\n",
                idx + 1,
                m.kp_title
                    .as_deref()
                    .unwrap_or(if is_zh { "错题记录" } else { "Mistake Entry" })
            ));
            let status_display = if is_zh {
                match m.status.as_str() {
                    "open" => "待复盘",
                    "reviewed" => "已复盘",
                    "resolved" => "已攻克",
                    other => other,
                }
            } else {
                m.status.as_str()
            };
            let error_type_display = if is_zh {
                match m.error_type.as_str() {
                    "concept_unclear" => "概念不清",
                    "misread_question" => "审题错误",
                    "calculation_error" => "计算失误",
                    "method_unknown" => "方法不会",
                    "knowledge_gap" => "知识遗漏",
                    other => other,
                }
            } else {
                m.error_type.as_str()
            };
            md.push_str(&format!(
                "- **{}**: `{}` | **{}**: `{}`\n\n",
                if is_zh { "状态" } else { "Status" },
                status_display,
                if is_zh { "错因类型" } else { "Error Type" },
                error_type_display
            ));
            md.push_str(&m.stem);
            md.push_str("\n\n");

            if let Some(ref img_path) = m.source_image_path
                && let (Some(data_root), Ok(canon_img)) =
                    (&canonical_data_dir, std::fs::canonicalize(img_path))
                && canon_img.starts_with(data_root)
            {
                let clean_path = crate::export::preprocess::strip_windows_verbatim_prefix(&canon_img);
                md.push_str(&format!(
                    "![{}](<{}>)\n\n",
                    if is_zh { "错题原图" } else { "Mistake Photo" },
                    clean_path
                ));
            }

            fn push_callout_labeled_field(md: &mut String, label: &str, value: &str) {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    return;
                }
                let mut lines = trimmed.lines();
                if let Some(first) = lines.next() {
                    md.push_str(&format!("> **{label}**: {first}\n"));
                }
                for line in lines {
                    if line.trim().is_empty() {
                        md.push_str(">\n");
                    } else {
                        md.push_str(&format!("> {line}\n"));
                    }
                }
            }

            if m.error_reason.as_deref().is_some_and(|s| !s.trim().is_empty())
                || m.diagnosis.as_deref().is_some_and(|s| !s.trim().is_empty())
                || m.flawed_rule.as_deref().is_some_and(|s| !s.trim().is_empty())
            {
                md.push_str("> [!WARNING]\n");
                if let Some(ref r) = m.error_reason
                    && !r.trim().is_empty()
                {
                    let localized_r = if is_zh {
                        match r.trim().to_ascii_lowercase().as_str() {
                            "wrong_attempt" => "作答错误（待 AI 归因分析）",
                            "photo_ocr" => "拍照 OCR 录入（待 AI 归因分析）",
                            "manual_entry" => "手动录入",
                            _ => r.as_str(),
                        }
                    } else {
                        r.as_str()
                    };
                    push_callout_labeled_field(
                        &mut md,
                        if is_zh { "错误原因" } else { "Error Reason" },
                        localized_r,
                    );
                }
                if let Some(ref d) = m.diagnosis
                    && !d.trim().is_empty()
                {
                    for line in d.trim().lines() {
                        if line.trim().is_empty() {
                            md.push_str(">\n");
                        } else {
                            md.push_str(&format!("> {line}\n"));
                        }
                    }
                }
                if let Some(ref fr) = m.flawed_rule
                    && !fr.trim().is_empty()
                {
                    push_callout_labeled_field(
                        &mut md,
                        if is_zh { "错误认知规则" } else { "Flawed Rule" },
                        fr,
                    );
                }
                md.push('\n');
            }

            if m.answer_key.as_deref().is_some_and(|s| !s.trim().is_empty())
                || m.explanation.as_deref().is_some_and(|s| !s.trim().is_empty())
                || m.invariant_rule.as_deref().is_some_and(|s| !s.trim().is_empty())
            {
                md.push_str("> [!TIP]\n");
                if let Some(ref ak) = m.answer_key
                    && !ak.trim().is_empty()
                {
                    push_callout_labeled_field(
                        &mut md,
                        if is_zh { "参考答案" } else { "Reference Answer" },
                        ak,
                    );
                }
                if let Some(ref exp) = m.explanation
                    && !exp.trim().is_empty()
                {
                    push_callout_labeled_field(
                        &mut md,
                        if is_zh { "解析" } else { "Explanation" },
                        exp,
                    );
                }
                if let Some(ref ir) = m.invariant_rule
                    && !ir.trim().is_empty()
                {
                    push_callout_labeled_field(
                        &mut md,
                        if is_zh { "核心不变量规则" } else { "Invariant Rule" },
                        ir,
                    );
                }
                md.push('\n');
            }

            if let Some(ref notes) = m.notes
                && !notes.trim().is_empty()
            {
                md.push_str(&format!(
                    "**{}**: {}\n\n",
                    if is_zh { "个人笔记" } else { "Personal Notes" },
                    notes.trim()
                ));
            }

            if req.include_citations
                && let Some(ref kp_id) = m.kp_id
                && let Some(chunks) = kp_chunk_map.get(kp_id)
                && !chunks.is_empty()
            {
                let cits: Vec<String> = chunks
                    .iter()
                    .map(|(cid, pg)| format!("[[cite:{cid}|p.{pg}]]"))
                    .collect();
                md.push_str(&format!(
                    "{}: {}\n\n",
                    if is_zh { "原文依据" } else { "Sources" },
                    cits.join(" ")
                ));
            }
        }

        (settings, md, cit_map, title, out_lang)
    };

    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create export directory {}: {e}",
                parent.display()
            ))
        })?;
    }

    let doc_stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&doc_title);

    match req.format {
        ExportFormat::Markdown => markdown::export_markdown(
            &mistakes,
            &citation_map,
            req.include_citations,
            &out_lang,
            &output_path,
            1,
            Some(&state.data_dir),
        ),
        ExportFormat::MarkdownZip => markdown::export_markdown_zip(
            doc_stem,
            &mistakes,
            &citation_map,
            req.include_citations,
            &out_lang,
            &output_path,
            1,
            Some(&state.data_dir),
        ),
        ExportFormat::Docx => {
            docx::export_docx(
                &mistakes,
                &citation_map,
                req.include_citations,
                &out_lang,
                &output_path,
                1,
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )
            .await
        }
        ExportFormat::Pdf => {
            pdf::export_pdf(
                &doc_title,
                &mistakes,
                &citation_map,
                req.include_citations,
                &out_lang,
                &output_path,
                1,
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )
            .await
        }
        ExportFormat::Html => html::export_markdown_html(
            &doc_title,
            &mistakes,
            &citation_map,
            req.include_citations,
            &out_lang,
            &output_path,
            1,
            Some(&state.data_dir),
        ),
        ExportFormat::LatexZip => crate::export::latex::export_latex_zip(
            &doc_title,
            &mistakes,
            &citation_map,
            None,
            req.include_citations,
            crate::export::AcademicVenue::Generic,
            &out_lang,
            &output_path,
            1,
            Some(&state.data_dir),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_db};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    #[test]
    fn photo_scope_keeps_chunk_linked_topics_and_rejects_other_files() {
        let conn = crate::db::open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO course (id, title, created_at, updated_at) VALUES ('c', 'Course', 1, 1);
             INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
                 VALUES ('a', 'c', 'pdf', 'A', 'a.pdf', 'sha_a', 'ready', 1, 1),
                        ('b', 'c', 'pdf', 'B', 'b.pdf', 'sha_b', 'ready', 1, 1);
             INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
                 VALUES ('sec', 'a', 0, 1, 'Limits', 1, 1);
             INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                 VALUES ('ch', 'sec', 'a', 0, 'Limits', 1, 1, 1);
             INSERT INTO knowledge_point (id, course_id, material_id, title, created_at, updated_at)
                 VALUES ('old', 'c', NULL, 'Limits', 1, 1),
                        ('other', 'c', 'b', 'Limits', 1, 1),
                        ('orphan', 'c', NULL, 'Unrelated', 1, 1);
             INSERT INTO knowledge_point_chunk (kp_id, chunk_id)
                 VALUES ('old', 'ch'), ('other', 'ch');
             INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES ('q', 'c', 'a', 'short_answer', 'basic', 'Question', '[]', '', 1, 1);
             INSERT INTO question_kp (question_id, kp_id, weight)
                 VALUES ('q', 'old', 1), ('q', 'other', 1), ('q', 'orphan', 1);
             INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
                 VALUES ('photo', 'c', 'q', 'old', 'open', 'knowledge_gap', 'Question', 1, 1);",
        )
        .unwrap();
        validate_photo_scope(&conn, "c", Some("a"), Some("old")).unwrap();
        validate_photo_scope(&conn, "c", None, Some("orphan")).unwrap();
        for (file, kp) in [("a", "other"), ("a", "orphan"), ("b", "old")] {
            let err = validate_photo_scope(&conn, "c", Some(file), Some(kp)).unwrap_err();
            assert_eq!(err.code, "invalid_input");
        }
        let view = mistake_get_scoped(&conn, "photo", Some("a")).unwrap();
        assert_eq!(view.kp_id.as_deref(), Some("old"));
        assert_eq!(view.kp_title.as_deref(), Some("Limits"));
        assert_eq!(view.kp_ids, ["old"]);
        conn.execute("DELETE FROM knowledge_point_chunk WHERE kp_id = 'old'", []).unwrap();
        assert!(validate_photo_scope(&conn, "c", Some("a"), Some("old")).is_err());
        let view = mistake_get_scoped(&conn, "photo", Some("a")).unwrap();
        assert!(view.kp_id.is_none() && view.kp_title.is_none() && view.kp_ids.is_empty());
    }

    #[test]
    fn unresolved_count_excludes_resolved_and_deleted_and_respects_status() {
        let conn = crate::db::open_memory().unwrap();
        let course = course_create(&conn, "Limits", None).unwrap();
        let other = course_create(&conn, "Other", None).unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, created_at, updated_at, deleted_at)
             VALUES ('a', ?1, 'open', 'knowledge_gap', 'A', 1, 1, NULL),
                    ('b', ?1, 'reviewed', 'knowledge_gap', 'B', 1, 1, NULL),
                    ('c', ?1, 'resolved', 'knowledge_gap', 'C', 1, 1, NULL),
                    ('d', ?1, 'open', 'knowledge_gap', 'D', 1, 1, 1),
                    ('e', ?2, 'open', 'knowledge_gap', 'E', 1, 1, NULL)",
            params![course.id, other.id],
        ).unwrap();
        let mut filter = MistakeListFilter {
            course_id: Some(course.id),
            ..Default::default()
        };
        assert_eq!(unresolved_mistake_count(&conn, &filter).unwrap(), 2);
        filter.status = Some("open".into());
        assert_eq!(unresolved_mistake_count(&conn, &filter).unwrap(), 1);
    }

    #[tokio::test]
    async fn mistake_export_rejects_empty_selection_and_trims_ids() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("mistakes.db")).unwrap();
        let course = course_create(&conn, "Mistake Selection Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_1', ?1, 'open', 'knowledge_gap', 'StemOne', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_2', ?1, 'open', 'knowledge_gap', 'StemTwo', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let empty_dir = dir.path().join("should_not_exist_empty");
        let empty_out = empty_dir.join("empty.md");
        let empty_err = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: Some(vec![]),
                format: ExportFormat::Markdown,
                output_path: empty_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(empty_err.code, "invalid_input");
        assert!(!empty_dir.exists());

        let blank_out = dir.path().join("blank.md");
        let blank_err = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: Some(vec!["  ".to_string()]),
                format: ExportFormat::Markdown,
                output_path: blank_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(blank_err.code, "invalid_input");
        assert!(!blank_out.exists());

        let trimmed_out = dir.path().join("trimmed.md");
        let trimmed_res = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: Some(vec!["  mis_1  ".to_string()]),
                format: ExportFormat::Markdown,
                output_path: trimmed_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap();
        assert!(trimmed_res.bytes_written > 0);
        let trimmed_md = std::fs::read_to_string(&trimmed_out).unwrap();
        assert!(trimmed_md.contains("StemOne"));
        assert!(!trimmed_md.contains("StemTwo"));

        let missing_out = dir.path().join("nonexistent.md");
        let missing_err = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: Some(vec!["nonexistent".to_string()]),
                format: ExportFormat::Markdown,
                output_path: missing_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, "invalid_input");

        let all_out = dir.path().join("all.md");
        let all_res = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: all_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap();
        assert!(all_res.bytes_written > 0);
        let all_md = std::fs::read_to_string(&all_out).unwrap();
        assert!(all_md.contains("StemOne") && all_md.contains("StemTwo"));
    }

    #[tokio::test]
    async fn mistake_export_rejects_directory_output_path() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("dir_err.db")).unwrap();
        let course = course_create(&conn, "Dir Error Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_dir', ?1, 'open', 'knowledge_gap', 'DirStem', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_dir = dir.path().join("existing_dir");
        std::fs::create_dir_all(&out_dir).unwrap();
        let err = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: out_dir.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[tokio::test]
    async fn mistakes_list_and_export_exclude_soft_deleted_material_across_course_and_plan() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("mistakes_mat_del.db")).unwrap();
        let course = course_create(&conn, "Mistakes Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_1', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_2', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_m1', ?1, 'mat_1', 'KP M1', 'S1', ?2, ?2),
                    ('kp_m2', ?1, 'mat_2', 'KP M2', 'S2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_m1', ?1, 'mat_1', 'mcq', 'basic', 'Q M1', '[]', 'A', ?2, ?2),
                    ('q_qk_m1', ?1, NULL, 'mcq', 'basic', 'Q QK M1', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES ('q_qk_m1', 'kp_m1', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_kp_m1', ?1, NULL, 'kp_m1', 'open', 'knowledge_gap', 'Mistake KP M1', ?2, ?2),
                    ('mis_q_m1', ?1, 'q_m1', NULL, 'open', 'knowledge_gap', 'Mistake Q M1', ?2, ?2),
                    ('mis_qk_m1', ?1, 'q_qk_m1', NULL, 'open', 'knowledge_gap', 'Mistake QK M1', ?2, ?2),
                    ('mis_m2', ?1, NULL, 'kp_m2', 'open', 'knowledge_gap', 'Mistake Active M2', ?2, ?2),
                    ('mis_standalone', ?1, NULL, NULL, 'open', 'knowledge_gap', 'Mistake Standalone', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Single Material Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_1".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mat_1").unwrap();

        let by_course = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let course_stems: Vec<&str> = by_course.iter().map(|m| m.stem.as_str()).collect();
        assert!(!course_stems.contains(&"Mistake KP M1"));
        assert!(!course_stems.contains(&"Mistake Q M1"));
        assert!(!course_stems.contains(&"Mistake QK M1"));
        assert!(course_stems.contains(&"Mistake Active M2"));
        assert!(course_stems.contains(&"Mistake Standalone"));

        let by_kp = mistakes_list(
            &conn,
            &MistakeListFilter {
                kp_id: Some("kp_m1".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(by_kp.is_empty());

        let by_plan = mistakes_list(
            &conn,
            &MistakeListFilter {
                plan_id: Some(plan.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let plan_stems: Vec<&str> = by_plan.iter().map(|m| m.stem.as_str()).collect();
        assert!(!plan_stems.contains(&"Mistake KP M1"));
        assert!(!plan_stems.contains(&"Mistake Q M1"));
        assert!(!plan_stems.contains(&"Mistake QK M1"));
        assert!(plan_stems.contains(&"Mistake Standalone"));
        let plan_filter = MistakeListFilter {
            plan_id: Some(plan.id.clone()),
            ..Default::default()
        };
        assert_eq!(
            unresolved_mistake_count(&conn, &plan_filter).unwrap(),
            by_plan.len()
        );

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };
        let export_out = dir.path().join("plan_mistakes.md");
        mistake_export(
            &state,
            MistakeExportRequest {
                course_id: None,
                plan_id: Some(plan.id),
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: export_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap();
        let md = std::fs::read_to_string(&export_out).unwrap();
        assert!(!md.contains("Mistake KP M1"));
        assert!(!md.contains("Mistake Q M1"));
        assert!(!md.contains("Mistake QK M1"));
        assert!(md.contains("Mistake Standalone"));

        mistake_export_scoped(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: export_out.to_string_lossy().into_owned(),
                include_citations: true,
                title: None,
            },
            Some("mat_2".to_string()),
        )
        .await
        .unwrap();
        let md = std::fs::read_to_string(&export_out).unwrap();
        assert!(md.contains("Mistake Active M2"));
        assert!(!md.contains("Mistake Standalone"));
    }

    #[test]
    fn mistakes_list_mixed_question_kp_and_soft_deleted_kp_in_excluded_material() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mistakes_mixed_kp.db")).unwrap();
        let course = course_create(&conn, "Mistakes Mixed Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mm1_del', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('mm2_act_ex', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2),
                    ('mm3_act_in', ?1, 'pdf', 'M3.pdf', 'm3.pdf', 'c', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_mm1_del', ?1, 'mm1_del', 'KP MM1 Del', 'S1', ?2, ?2, NULL),
                    ('kp_mm2_act', ?1, 'mm2_act_ex', 'KP MM2 Act', 'S2', ?2, ?2, NULL),
                    ('kp_mm2_ex_del', ?1, 'mm2_act_ex', 'KP MM2 SoftDel', 'S3', ?2, ?2, ?2),
                    ('kp_mm_null', ?1, NULL, 'KP MM Null', 'S4', ?2, ?2, NULL)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_mm_del_null', ?1, NULL, 'mcq', 'basic', 'Q_MM_DEL_NULL', '[]', 'A', ?2, ?2),
                    ('q_mm_kp2_del', ?1, NULL, 'mcq', 'basic', 'Q_MM_KP2_DEL', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_mm_del_null', 'kp_mm1_del', 2.0),
                    ('q_mm_del_null', 'kp_mm_null', 1.0),
                    ('q_mm_kp2_del', 'kp_mm2_act', 2.0),
                    ('q_mm_kp2_del', 'kp_mm1_del', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_mixed_del_null', ?1, 'q_mm_del_null', NULL, 'open', 'knowledge_gap', 'MIS_MIXED_DEL_NULL', ?2, ?2),
                    ('mis_mixed_kp2', ?1, 'q_mm_kp2_del', 'kp_mm2_act', 'open', 'knowledge_gap', 'MIS_MIXED_KP2', ?2, ?2),
                    ('mis_ex_del_kp', ?1, NULL, 'kp_mm2_ex_del', 'open', 'knowledge_gap', 'MIS_FROM_EXCLUDED_MAT_DEL_KP', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Mixed Mistakes Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mm1_del".to_string(), "mm3_act_in".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mm1_del").unwrap();

        let by_course = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        let mis_del_null = by_course
            .iter()
            .find(|m| m.id == "mis_mixed_del_null")
            .unwrap();
        assert_eq!(mis_del_null.kp_ids, vec!["kp_mm_null".to_string()]);

        let mis_kp2 = by_course.iter().find(|m| m.id == "mis_mixed_kp2").unwrap();
        assert_eq!(mis_kp2.kp_ids, vec!["kp_mm2_act".to_string()]);

        let by_plan = mistakes_list(
            &conn,
            &MistakeListFilter {
                plan_id: Some(plan.id),
                ..Default::default()
            },
        )
        .unwrap();
        let plan_ids: Vec<&str> = by_plan.iter().map(|m| m.id.as_str()).collect();
        assert!(plan_ids.contains(&"mis_mixed_del_null"));
        assert!(!plan_ids.contains(&"mis_mixed_kp2"));
        assert!(!plan_ids.contains(&"mis_ex_del_kp"));
    }

    #[test]
    fn mistakes_list_by_kp_id_load_kp_ids_and_mistake_get_enforce_soft_delete_parity() {
        use crate::materials::material_delete;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mistakes_soft_kp_get.db")).unwrap();
        let course = course_create(&conn, "Mistakes Soft KP Get Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m1_del', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('m2_act', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_m1_del', ?1, 'm1_del', 'KP M1 Del', 'S1', ?2, ?2, NULL),
                    ('kp_m2_act', ?1, 'm2_act', 'KP M2 Act', 'S2', ?2, ?2, NULL),
                    ('kp_soft_del', ?1, 'm2_act', 'KP Soft Del', 'S3', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_del_mat', ?1, 'm1_del', 'mcq', 'basic', 'Q Del Mat', '[]', 'A', ?2, ?2),
                    ('q_del_qk', ?1, NULL, 'mcq', 'basic', 'Q Del QK', '[]', 'A', ?2, ?2),
                    ('q_act', ?1, 'm2_act', 'mcq', 'basic', 'Q Act', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_del_qk', 'kp_m1_del', 1.0),
                    ('q_act', 'kp_m2_act', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_soft_kp', ?1, NULL, 'kp_soft_del', 'open', 'knowledge_gap', 'MIS_SOFT_KP', ?2, ?2),
                    ('mis_soft_kp_qact', ?1, 'q_act', 'kp_soft_del', 'open', 'knowledge_gap', 'MIS_SOFT_KP_QACT', ?2, ?2),
                    ('mis_m1_del_kp', ?1, NULL, 'kp_m1_del', 'open', 'knowledge_gap', 'MIS_M1_DEL_KP', ?2, ?2),
                    ('mis_m1_del_q', ?1, 'q_del_mat', NULL, 'open', 'knowledge_gap', 'MIS_M1_DEL_Q', ?2, ?2),
                    ('mis_m1_del_qk', ?1, 'q_del_qk', NULL, 'open', 'knowledge_gap', 'MIS_M1_DEL_QK', ?2, ?2),
                    ('mis_act', ?1, 'q_act', 'kp_m2_act', 'open', 'knowledge_gap', 'MIS_ACT', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        material_delete(&mut conn, "m1_del").unwrap();

        // 1. mistakes_list(kp_id = "kp_soft_del") must return 0 rows
        let by_soft_kp = mistakes_list(
            &conn,
            &MistakeListFilter {
                kp_id: Some("kp_soft_del".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(by_soft_kp.is_empty());

        // 2. load_mistake_kp_ids must NOT expose kp_soft_del in MistakeView.kp_ids or kp_id
        let by_course = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        let m_soft = by_course.iter().find(|m| m.id == "mis_soft_kp").unwrap();
        assert_eq!(m_soft.kp_id, None);
        assert_eq!(m_soft.kp_title, None);
        assert!(m_soft.kp_ids.is_empty());

        let m_soft_qact = by_course
            .iter()
            .find(|m| m.id == "mis_soft_kp_qact")
            .unwrap();
        assert_eq!(m_soft_qact.kp_id, None);
        assert_eq!(m_soft_qact.kp_ids, vec!["kp_m2_act".to_string()]);

        // 3. mistake_get must reject all mistakes belonging to soft-deleted materials
        for hidden_id in ["mis_m1_del_kp", "mis_m1_del_q", "mis_m1_del_qk"] {
            let err = mistake_get(&conn, hidden_id).unwrap_err();
            assert_eq!(err.code, "mistake_not_found", "expected not_found for {hidden_id}");
        }

        // Active mistake still resolves cleanly
        let active = mistake_get(&conn, "mis_act").unwrap();
        assert_eq!(active.kp_id.as_deref(), Some("kp_m2_act"));
        assert_eq!(active.kp_ids, vec!["kp_m2_act".to_string()]);
    }

    #[test]
    fn mistakes_list_material_id_filter_and_deleted_kp_null_material_question_edge_case() {
        use crate::materials::material_delete;
        use crate::skills::executor::resolve_scope_context_with_options;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("mistakes_mat_filter.db")).unwrap();
        let course = course_create(&conn, "Mistakes Mat Filter", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m1_act', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('m2_act', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2),
                    ('m3_del', ?1, 'pdf', 'M3.pdf', 'm3.pdf', 'c', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_m1', ?1, 'm1_act', 'KP M1', 'S1', ?2, ?2, NULL),
                    ('kp_m2', ?1, 'm2_act', 'KP M2', 'S2', ?2, ?2, NULL),
                    ('kp_m3_del', ?1, 'm3_del', 'KP M3 Del', 'S3', ?2, ?2, NULL),
                    ('kp_soft_on_m2', ?1, 'm2_act', 'KP Soft M2', 'S4', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_m1', ?1, 'm1_act', 'mcq', 'basic', 'Q M1', '[]', 'A', ?2, ?2),
                    ('q_m2', ?1, 'm2_act', 'mcq', 'basic', 'Q M2', '[]', 'A', ?2, ?2),
                    ('q_null_m1_qk', ?1, NULL, 'mcq', 'basic', 'Q Null M1 QK', '[]', 'A', ?2, ?2),
                    ('q_null_m3_only', ?1, NULL, 'mcq', 'basic', 'Q Null M3 Only', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_null_m1_qk', 'kp_m1', 1.0),
                    ('q_null_m3_only', 'kp_m3_del', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_q_m1', ?1, 'q_m1', NULL, 'open', 'knowledge_gap', 'MIS_Q_M1', ?2, ?2),
                    ('mis_q_m2_kp_m1', ?1, 'q_m2', 'kp_m1', 'open', 'knowledge_gap', 'MIS_CONFLICT', ?2, ?2),
                    ('mis_kp_m1', ?1, NULL, 'kp_m1', 'open', 'knowledge_gap', 'MIS_KP_M1', ?2, ?2),
                    ('mis_qk_m1', ?1, 'q_null_m1_qk', NULL, 'open', 'knowledge_gap', 'MIS_QK_M1', ?2, ?2),
                    ('mis_m2', ?1, 'q_m2', 'kp_m2', 'open', 'knowledge_gap', 'MIS_M2', ?2, ?2),
                    ('mis_standalone', ?1, NULL, NULL, 'open', 'knowledge_gap', 'MIS_STANDALONE', ?2, ?2),
                    ('mis_softkp_q_m3del', ?1, 'q_null_m3_only', 'kp_soft_on_m2', 'open', 'knowledge_gap', 'MIS_SOFTKP_M3DEL', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        material_delete(&mut conn, "m3_del").unwrap();

        conn.execute(
            "INSERT INTO mistake_variant (mistake_id, question_id, created_at)
             VALUES ('mis_q_m1', 'q_m2', ?1)",
            [now],
        )
        .unwrap();
        let m1_list = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id.clone()),
                material_id: Some("m1_act".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let m1_ids: Vec<&str> = m1_list.iter().map(|m| m.id.as_str()).collect();
        assert!(m1_ids.contains(&"mis_q_m1"));
        assert!(m1_ids.contains(&"mis_kp_m1"));
        assert!(m1_ids.contains(&"mis_qk_m1"));
        assert!(!m1_ids.contains(&"mis_m2"));
        assert!(!m1_ids.contains(&"mis_standalone"));
        assert!(!m1_ids.contains(&"mis_q_m2_kp_m1"));
        assert!(m1_list.iter().all(|m| m.variant_question_ids.is_empty()));
        let scoped = mistake_get_scoped(&conn, "mis_q_m2_kp_m1", Some("m2_act")).unwrap();
        assert!(scoped.kp_id.is_none() && scoped.kp_title.is_none() && scoped.kp_ids.is_empty());
        assert_eq!(
            mistake_get_scoped(&conn, "mis_q_m2_kp_m1", Some("m1_act"))
                .unwrap_err()
                .code,
            "mistake_not_found"
        );

        for mistake in ["mis_q_m1", "mis_kp_m1", "mis_qk_m1"] {
            let ctx =
                resolve_scope_context_with_options(&conn, "mistake", mistake, None, true).unwrap();
            assert_eq!(ctx.material_id.as_deref(), Some("m1_act"));
            assert_eq!(ctx.materials.len(), 1);
            assert_eq!(ctx.materials[0].0, "m1_act");
        }

        // Minor note #3: deleted-KP on active material + NULL-material question whose only question_kp is on deleted m3_del must be hidden
        let all_course = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!all_course.iter().any(|m| m.id == "mis_softkp_q_m3del"));
        assert_eq!(mistake_get(&conn, "mis_softkp_q_m3del").unwrap_err().code, "mistake_not_found");
        assert_eq!(
            resolve_scope_context_with_options(&conn, "mistake", "mis_softkp_q_m3del", None, true)
                .unwrap_err()
                .code,
            "mistake_not_found"
        );
    }

    #[tokio::test]
    async fn mistake_export_keeps_multiline_callout_fields_inside_blockquote() {
        use crate::settings::{AppSettings, Theme, set_settings};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("mistakes_multiline_callout.db")).unwrap();
        let course = course_create(&conn, "Multiline Callout Course", None).unwrap();
        let now = now_millis();

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles: HashMap::new(),
                pandoc_path: None,
                typst_path: None,
                ..AppSettings::default()
            },
        )
        .unwrap();

        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, explanation, created_at, updated_at)
             VALUES ('q_multi', ?1, 'short_answer', 'intermediate', 'Prove continuity.', '[]', 'Line 1\n\nLine 2', 'Step A\n\nStep B', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, status, error_type, stem, error_reason, diagnosis, created_at, updated_at)
             VALUES ('mis_multi', ?1, 'q_multi', 'reviewed', 'concept_unclear', 'Prove continuity.',
                     'Reason 1\n\nReason 2', 'Diag 1\n\nDiag 2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_md = dir.path().join("multiline_callout.md");
        mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Callout Check".to_string()),
            },
        )
        .await
        .unwrap();

        let md = std::fs::read_to_string(&out_md).unwrap();
        let lines: Vec<&str> = md.lines().collect();

        // Check > [!WARNING] block keeps Reason 1/2 and Diag 1/2 inside blockquote
        let warn_idx = lines
            .iter()
            .position(|l| *l == "> [!WARNING]")
            .expect("missing > [!WARNING]");
        let mut warn_block = Vec::new();
        for l in &lines[warn_idx..] {
            if l.is_empty() {
                break;
            }
            assert!(l.starts_with('>'), "line broke out of [!WARNING] block: {l:?}\nfull:\n{md}");
            warn_block.push(*l);
        }
        let warn_joined = warn_block.join("\n");
        assert!(warn_joined.contains("> **Error Reason**: Reason 1"));
        assert!(warn_joined.contains("> Reason 2"));
        assert!(warn_joined.contains("> Diag 1"));
        assert!(warn_joined.contains("> Diag 2"));

        // Check > [!TIP] block keeps Line 1/2 and Step A/B inside blockquote
        let tip_idx = lines
            .iter()
            .position(|l| *l == "> [!TIP]")
            .expect("missing > [!TIP]");
        let mut tip_block = Vec::new();
        for l in &lines[tip_idx..] {
            if l.is_empty() {
                break;
            }
            assert!(l.starts_with('>'), "line broke out of [!TIP] block: {l:?}\nfull:\n{md}");
            tip_block.push(*l);
        }
        let tip_joined = tip_block.join("\n");
        assert!(tip_joined.contains("> **Reference Answer**: Line 1"));
        assert!(tip_joined.contains("> Line 2"));
        assert!(tip_joined.contains("> **Explanation**: Step A"));
        assert!(tip_joined.contains("> Step B"));
    }

    #[tokio::test]
    async fn mistake_export_pdf_handles_unescaped_at_identifiers_and_bracket_labels() {
        use crate::export::discovery::{resolve_pandoc, resolve_typst};
        use crate::settings::{AppSettings, Theme, set_settings};

        let settings = AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("en-US".to_string()),
            theme: Theme::Light,
            roles: HashMap::new(),
            pandoc_path: None,
            typst_path: None,
            ..AppSettings::default()
        };
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real mistake PDF test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("mistakes_at_pdf.db")).unwrap();
        let course = course_create(&conn, "Python & Java Mistakes", None).unwrap();
        let now = now_millis();

        set_settings(&conn, &settings).unwrap();

        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, explanation, created_at, updated_at)
             VALUES ('q_at', ?1, 'short_answer', 'intermediate', 'Explain @dataclass vs @Override.', '[]', 'Use @dataclass for models and @Override for subclasses.', 'Remember @property getter syntax.', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, status, error_type, stem, error_reason, diagnosis, created_at, updated_at)
             VALUES ('mis_at', ?1, 'q_at', 'open', 'concept_unclear', 'Python @dataclass usage',
                     'Forgot @property decorator', 'Review [@todo] notes and support@example.com', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_pdf = dir.path().join("mistakes_at.pdf");
        let res = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Pdf,
                output_path: out_pdf.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Mistakes @ Export".to_string()),
            },
        )
        .await
        .expect("mistake_export(Pdf) must succeed with unescaped @identifier and [@label]");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.bytes_written > 2000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"));
    }

    #[tokio::test]
    async fn mistake_export_pdf_handles_bmp_tiff_and_corrupt_mistake_photos() {
        use crate::export::discovery::{resolve_pandoc, resolve_typst};
        use crate::settings::{AppSettings, Theme, set_settings};

        let settings = AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("en-US".to_string()),
            theme: Theme::Light,
            roles: HashMap::new(),
            pandoc_path: None,
            typst_path: None,
            ..AppSettings::default()
        };
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real mistake PDF test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let mistakes_dir = data_dir.join("mistakes");
        std::fs::create_dir_all(&mistakes_dir).unwrap();

        let bmp_path = mistakes_dir.join("m1.bmp");
        let tiff_path = mistakes_dir.join("m2.tiff");
        let corrupt_png_path = mistakes_dir.join("m3.png");
        std::fs::write(&bmp_path, crate::export::image_util::test_helpers::sample_2x2_bmp()).unwrap();
        std::fs::write(&tiff_path, crate::export::image_util::test_helpers::sample_2x2_tiff()).unwrap();
        std::fs::write(&corrupt_png_path, b"CORRUPT_PNG").unwrap();

        let conn = open_db(&data_dir.join("mistakes_img_pdf.db")).unwrap();
        let course = course_create(&conn, "Photo Formats Course", None).unwrap();
        let now = now_millis();
        set_settings(&conn, &settings).unwrap();

        for (id, img, stem) in [
            ("m_bmp", &bmp_path, "BMP mistake photo"),
            ("m_tiff", &tiff_path, "TIFF mistake photo"),
            ("m_bad", &corrupt_png_path, "Corrupt PNG mistake photo"),
        ] {
            conn.execute(
                "INSERT INTO mistake (id, course_id, status, error_type, source_image_path, stem, created_at, updated_at)
                 VALUES (?1, ?2, 'open', 'knowledge_gap', ?3, ?4, ?5, ?5)",
                params![id, course.id, img.to_string_lossy().as_ref(), stem, now],
            )
            .unwrap();
        }

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_pdf = dir.path().join("mistakes_photos.pdf");
        let res = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Pdf,
                output_path: out_pdf.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Mistake Photos PDF".to_string()),
            },
        )
        .await
        .expect("mistake_export(Pdf) must succeed on BMP, TIFF, and corrupt PNG photos");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        assert!(res.bytes_written > 2000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"));
    }

    #[tokio::test]
    async fn mistake_export_blocks_ks_db_and_bad_data_uri_across_non_typst_formats() {
        use std::io::Read;
        use zip::ZipArchive;

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let db_path = data_dir.join("ks.db");
        let conn = open_db(&db_path).unwrap();
        crate::skills::seed_builtin_skills(&conn).unwrap();
        let course = course_create(&conn, "Math", None).unwrap();
        let now = now_millis();

        let stem_with_db_and_bad_data = format!(
            "Solve $x^2=1$.\n\n![LeakDB]({})\n\n![BadData](data:image/png;base64,AAAA)\n",
            db_path.display()
        );
        conn.execute(
            "INSERT INTO mistake (id, course_id, status, error_type, stem, created_at, updated_at)
             VALUES ('mis_sec_1', ?1, 'open', 'knowledge_gap', ?2, ?3, ?3)",
            params![course.id, stem_with_db_and_bad_data, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.clone(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // 1. Markdown
        let out_md = dir.path().join("mistakes_sec.md");
        let res_md = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Sec Mistakes".to_string()),
            },
        )
        .await
        .unwrap();
        assert!(res_md.warnings.contains(&"asset_skipped".to_string()));
        let md_text = std::fs::read_to_string(&out_md).unwrap();
        assert!(md_text.contains("[LeakDB]"));
        assert!(!md_text.contains("ks.db"));

        // 2. MarkdownZip
        let out_zip = dir.path().join("mistakes_sec.zip");
        let res_zip = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::MarkdownZip,
                output_path: out_zip.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Sec Mistakes".to_string()),
            },
        )
        .await
        .unwrap();
        assert!(res_zip.warnings.contains(&"asset_skipped".to_string()));
        let za = ZipArchive::new(std::fs::File::open(&out_zip).unwrap()).unwrap();
        assert_eq!(za.len(), 1, "ks.db must not be bundled into mistake ZIP");

        // 3. Docx (if pandoc available)
        if crate::export::discovery::resolve_pandoc(&crate::settings::AppSettings::default(), None).is_ok() {
            let out_docx = dir.path().join("mistakes_sec.docx");
            let res_docx = mistake_export(
                &state,
                MistakeExportRequest {
                    course_id: Some(course.id),
                    plan_id: None,
                    status: None,
                    error_type: None,
                    mistake_ids: None,
                    format: ExportFormat::Docx,
                    output_path: out_docx.to_string_lossy().into_owned(),
                    include_citations: false,
                    title: Some("Sec Mistakes".to_string()),
                },
            )
            .await
            .unwrap();
            assert!(res_docx.warnings.contains(&"asset_skipped".to_string()));
            let mut dza = ZipArchive::new(std::fs::File::open(&out_docx).unwrap()).unwrap();
            for i in 0..dza.len() {
                let mut entry = dza.by_index(i).unwrap();
                let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
                assert!(!name.starts_with("word/media/"), "no media should be bundled: {name}");
                let mut buf = Vec::new();
                entry.read_to_end(&mut buf).unwrap();
                assert!(!buf.windows(15).any(|w| w == b"SQLite format 3"));
            }
        }
    }

    #[test]
    fn mistake_view_round_trips_cognitive_rules_and_verified_attempt() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("mistakes_rules.db")).unwrap();
        let course = course_create(&conn, "Rules Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO mistake (
                id, course_id, status, error_type, stem,
                flawed_rule, invariant_rule, verified_by_attempt_id,
                created_at, updated_at
             ) VALUES (
                'mis_rule_1', ?1, 'open', 'method_unknown', 'Compute det(AB)',
                'Assumed det(A + B) = det(A) + det(B)',
                'Use det(AB) = det(A) det(B); determinants are multiplicative, not additive',
                'att_verify_1',
                ?2, ?2
             )",
            params![course.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO mistake (
                id, course_id, status, error_type, stem,
                created_at, updated_at
             ) VALUES (
                'mis_rule_2', ?1, 'open', 'knowledge_gap', 'Unverified mistake',
                ?2, ?2
             )",
            params![course.id, now - 10],
        )
        .unwrap();

        let fetched = mistake_get(&conn, "mis_rule_1").unwrap();
        assert_eq!(
            fetched.flawed_rule.as_deref(),
            Some("Assumed det(A + B) = det(A) + det(B)")
        );
        assert_eq!(
            fetched.invariant_rule.as_deref(),
            Some("Use det(AB) = det(A) det(B); determinants are multiplicative, not additive")
        );
        assert_eq!(
            fetched.verified_by_attempt_id.as_deref(),
            Some("att_verify_1")
        );

        let json_val = serde_json::to_value(&fetched).unwrap();
        assert_eq!(
            json_val.get("flawedRule").and_then(|v| v.as_str()),
            Some("Assumed det(A + B) = det(A) + det(B)")
        );
        assert_eq!(
            json_val.get("invariantRule").and_then(|v| v.as_str()),
            Some("Use det(AB) = det(A) det(B); determinants are multiplicative, not additive")
        );
        assert_eq!(
            json_val.get("verifiedByAttemptId").and_then(|v| v.as_str()),
            Some("att_verify_1")
        );

        let listed = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id),
                ..MistakeListFilter::default()
            },
        )
        .unwrap();
        assert_eq!(listed.len(), 2);

        let m1 = listed.iter().find(|m| m.id == "mis_rule_1").unwrap();
        assert_eq!(m1, &fetched);

        let m2 = listed.iter().find(|m| m.id == "mis_rule_2").unwrap();
        assert_eq!(m2.flawed_rule, None);
        assert_eq!(m2.invariant_rule, None);
        assert_eq!(m2.verified_by_attempt_id, None);
    }

    #[tokio::test]
    async fn mistake_export_includes_cognitive_rules_delays_dir_creation_and_validates_image_magic_and_tiff_mime() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(data_dir.join("mistakes")).unwrap();
        let conn = open_db(&data_dir.join("mistakes_extra.db")).unwrap();
        crate::db::ensure_research_library_course(&conn).unwrap();
        let course = course_create(&conn, "Rules Export Course", None).unwrap();
        let now = now_millis();

        let tiff_file = data_dir.join("mistakes").join("scan.tiff");
        std::fs::write(&tiff_file, [0x49u8, 0x49, 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00]).unwrap();

        conn.execute(
            "INSERT INTO mistake (
                id, course_id, status, error_type, stem,
                flawed_rule, invariant_rule, source_image_path, created_at, updated_at
             ) VALUES (
                'mis_exp_rules', ?1, 'open', 'concept_unclear', 'Why is (A+B)^2 != A^2 + 2AB + B^2 for matrices?',
                'Assumed AB = BA always holds', 'Matrix multiplication is non-commutative: (A+B)^2 = A^2 + AB + BA + B^2',
                ?2, ?3, ?3
             )",
            params![course.id, tiff_file.to_string_lossy().as_ref(), now],
        )
        .unwrap();

        // 1. .tiff mistake image reads with image/tiff MIME
        let tiff_uri = mistake_read_image(&conn, &data_dir, "mis_exp_rules").unwrap();
        assert!(tiff_uri.starts_with("data:image/tiff;base64,"), "got {tiff_uri}");

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.clone(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        // 2. Empty filter result must NOT create output parent directory on disk
        let no_match_parent = dir.path().join("must_not_be_created");
        let no_match_err = mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: Some("resolved".to_string()),
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: no_match_parent.join("out.md").to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(no_match_err.code, "invalid_input");
        assert!(!no_match_parent.exists(), "output parent dir should not be created when 0 mistakes match");

        // 3. Valid export includes flawed_rule and invariant_rule
        let ok_out = dir.path().join("exported_rules").join("rules.md");
        mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id.clone()),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: ok_out.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Rules Export".to_string()),
            },
        )
        .await
        .unwrap();
        let md_text = std::fs::read_to_string(&ok_out).unwrap();
        assert!(md_text.contains("Assumed AB = BA always holds"), "md={md_text}");
        assert!(md_text.contains("Matrix multiplication is non-commutative"), "md={md_text}");

        // 4. mistake_create_from_image rejects Research Library container & spoofed magic bytes
        let spoof_png = dir.path().join("spoof.png");
        std::fs::write(&spoof_png, b"<!DOCTYPE html>not a png").unwrap();

        let res_lib_err = mistake_create_from_image(
            &state,
            MistakeCreateFromImageRequest {
                course_id: crate::db::RESEARCH_LIBRARY_COURSE_ID.to_string(),
                image_path: spoof_png.to_string_lossy().into_owned(),
                kp_id: None,
                notes: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(res_lib_err.code, "invalid_input");

        let magic_err = mistake_create_from_image(
            &state,
            MistakeCreateFromImageRequest {
                course_id: course.id,
                image_path: spoof_png.to_string_lossy().into_owned(),
                kp_id: None,
                notes: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(magic_err.code, "unsupported_format");
    }

    #[tokio::test]
    async fn mistakes_list_and_export_chunk_over_200_binds_and_window_top3_citations() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("mistakes_235.db");
        let conn = open_db(&db_path).unwrap();
        let course = course_create(&conn, "Mistakes 235 Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_m235', ?1, 'pdf', 'Calc.pdf', 'calc.pdf', 'sha235', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES ('sec_m235', 'mat_m235', 'Ch 1', 1, 0, 1, 20)",
            [],
        )
        .unwrap();
        for c_ord in 0..5usize {
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, 'mat_m235', 'sec_m235', ?2, ?3, ?3, ?4, 10)",
                params![
                    format!("ck_m235_{c_ord}"),
                    c_ord as i64,
                    (c_ord + 1) as i64,
                    format!("Ground truth text {c_ord}"),
                ],
            )
            .unwrap();
        }

        // Seed 235 KPs, questions, variants, and mistakes (>200 SQLite batch boundary)
        for i in 0..235usize {
            let kid = format!("kp_m235_{i:03}");
            let qid = format!("q_m235_{i:03}");
            let vid = format!("qv_m235_{i:03}");
            let mid = format!("mis_m235_{i:03}");
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
                 VALUES (?1, ?2, 'mat_m235', ?3, 'S', ?4, ?4)",
                params![kid, course.id, format!("KP {i:03}"), now + (i as i64)],
            )
            .unwrap();
            for c_ord in 0..5usize {
                conn.execute(
                    "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
                     VALUES (?1, ?2, 1.0)",
                    params![kid, format!("ck_m235_{c_ord}")],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES (?1, ?2, 'mat_m235', 'mcq', 'basic', ?3, '[]', 'A', ?4, ?4),
                        (?5, ?2, 'mat_m235', 'mcq', 'basic', ?6, '[]', 'A', ?4, ?4)",
                params![
                    qid,
                    course.id,
                    format!("Q {i:03}"),
                    now + (i as i64),
                    vid,
                    format!("QV {i:03}"),
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO question_kp (question_id, kp_id, weight) VALUES (?1, ?2, 1.0)",
                params![qid, kid],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 'open', 'knowledge_gap', ?5, ?6, ?6)",
                params![
                    mid,
                    course.id,
                    qid,
                    kid,
                    format!("Mistake Stem {i:03}"),
                    now + (i as i64),
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mistake_variant (mistake_id, question_id, created_at)
                 VALUES (?1, ?2, ?3)",
                params![mid, vid, now + (i as i64)],
            )
            .unwrap();
        }

        let listed = mistakes_list(
            &conn,
            &MistakeListFilter {
                course_id: Some(course.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(listed.len(), 235);
        for m in &listed {
            assert_eq!(m.variant_question_ids.len(), 1);
            assert_eq!(m.kp_ids.len(), 1);
        }

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });
        state.init_read_pool(&db_path).unwrap();

        let out_md = dir.path().join("batch_235_citations.md");
        mistake_export(
            &state,
            MistakeExportRequest {
                course_id: Some(course.id),
                plan_id: None,
                status: None,
                error_type: None,
                mistake_ids: None,
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: true,
                title: Some("Batch 235 Export".to_string()),
            },
        )
        .await
        .unwrap();

        let exported = std::fs::read_to_string(&out_md).unwrap();
        assert!(exported.contains("Mistake Stem 000"));
        assert!(exported.contains("Mistake Stem 234"));
        // Top-3 window query includes pages 1, 2, 3 (`ord 0, 1, 2`) and excludes pages 4, 5 (`ord 3, 4`)
        assert!(exported.contains("Calc.pdf") && exported.contains("p.1"));
        assert!(exported.contains("p.2") && exported.contains("p.3"));
        assert!(!exported.contains("p.4") && !exported.contains("p.5"));
    }
}
