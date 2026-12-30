use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::adaptive::PracticeRecommendation;
use crate::learning::grading::{AttemptView, RubricCriterionItem};
use crate::learning::subject_matrix::{SubjectWeightMatrixInput, resolve_subject_matrix};
use crate::materials::{Material, import::import_material, material_get};
use crate::state::AppState;
use crate::tasks::runner::{run_skill_task_to_completion, start_skill_task_bg_with_params};
use crate::tasks::types::{RunSkillRequest, TaskEmitter, TaskView};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuestionView {
    pub id: String,
    pub course_id: String,
    pub material_id: Option<String>,
    pub section_id: Option<String>,
    pub kp_id: Option<String>,
    pub kp_ids: Vec<String>,
    pub source: String,
    pub kind: String,
    pub difficulty: String,
    pub stem: String,
    pub options: Vec<String>,
    pub answer_key: String,
    pub rubric: Option<String>,
    pub explanation: Option<String>,
    pub tags: Vec<String>,
    pub source_task_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionListFilter {
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub kp_id: Option<String>,
    pub difficulty: Option<String>,
    pub kind: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeGenerateRequest {
    pub scope_kind: String,
    pub scope_id: String,
    #[serde(default)]
    pub section_ids: Option<Vec<String>>,
    #[serde(default)]
    pub difficulty: Option<String>,
    #[serde(default, deserialize_with = "optional_count")]
    pub count: Option<u32>,
    #[serde(default)]
    pub question_types: Option<Vec<String>>,
    #[serde(default)]
    pub kp_ids: Option<Vec<String>>,
    #[serde(default)]
    pub subject_profile: Option<String>,
    #[serde(default)]
    pub weight_matrix: Option<SubjectWeightMatrixInput>,
    #[serde(default)]
    pub out_lang: Option<String>,
    #[serde(default)]
    pub custom_prompt: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub addon_skill_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeImportExamRequest {
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub out_lang: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExamImportResult {
    pub material: Material,
    pub task: TaskView,
    pub imported_count: usize,
    pub questions: Vec<QuestionView>,
}

const PRACTICE_BATCH_SIZE: usize = 200;

pub(crate) const ACTIVE_QUESTION_KP_VISIBILITY_SQL: &str = "(q.material_id IS NOT NULL OR NOT EXISTS (SELECT 1 FROM question_kp qk_all WHERE qk_all.question_id = q.id) OR EXISTS (SELECT 1 FROM question_kp qk_act JOIN knowledge_point kp_act ON kp_act.id = qk_act.kp_id AND kp_act.deleted_at IS NULL LEFT JOIN material km_act ON km_act.id = kp_act.material_id WHERE qk_act.question_id = q.id AND (kp_act.material_id IS NULL OR km_act.deleted_at IS NULL)))";

fn load_question_kp_ids(conn: &Connection, question_id: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT qk.kp_id
         FROM question_kp qk
         JOIN knowledge_point kp ON kp.id = qk.kp_id
         LEFT JOIN material km ON km.id = kp.material_id
         WHERE qk.question_id = ?1
           AND kp.deleted_at IS NULL
           AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
         ORDER BY qk.weight DESC, kp.created_at ASC, qk.kp_id ASC",
    )?;
    let ids = stmt
        .query_map([question_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ids)
}

fn load_question_kp_ids_batch(
    conn: &Connection,
    question_ids: &[String],
) -> AppResult<HashMap<String, Vec<String>>> {
    if question_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut unique_ids = Vec::with_capacity(question_ids.len());
    let mut seen = HashSet::with_capacity(question_ids.len());
    for qid in question_ids {
        if seen.insert(qid.clone()) {
            unique_ids.push(qid.clone());
        }
    }

    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for batch in unique_ids.chunks(PRACTICE_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT qk.question_id, qk.kp_id
             FROM question_kp qk
             JOIN knowledge_point kp ON kp.id = qk.kp_id
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE qk.question_id IN ({placeholders})
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
             ORDER BY qk.weight DESC, kp.created_at ASC, qk.kp_id ASC"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (qid, kid) = row?;
            let entry = out.entry(qid).or_default();
            if !entry.contains(&kid) {
                entry.push(kid);
            }
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn assemble_question_view(
    id: String,
    course_id: String,
    material_id: Option<String>,
    section_id: Option<String>,
    kp_ids: Vec<String>,
    source: String,
    kind: String,
    difficulty: String,
    stem: String,
    options_json: String,
    answer_key: String,
    rubric: Option<String>,
    explanation: Option<String>,
    tags_json: String,
    source_task_id: Option<String>,
    created_at: i64,
    updated_at: i64,
) -> QuestionView {
    let options: Vec<String> = serde_json::from_str(&options_json).unwrap_or_default();
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    let kp_id = kp_ids.first().cloned();
    QuestionView {
        id,
        course_id,
        material_id,
        section_id,
        kp_id,
        kp_ids,
        source,
        kind,
        difficulty,
        stem,
        options,
        answer_key,
        rubric,
        explanation,
        tags,
        source_task_id,
        created_at,
        updated_at,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_question_view(
    conn: &Connection,
    id: String,
    course_id: String,
    material_id: Option<String>,
    section_id: Option<String>,
    source: String,
    kind: String,
    difficulty: String,
    stem: String,
    options_json: String,
    answer_key: String,
    rubric: Option<String>,
    explanation: Option<String>,
    tags_json: String,
    source_task_id: Option<String>,
    created_at: i64,
    updated_at: i64,
) -> AppResult<QuestionView> {
    let kp_ids = load_question_kp_ids(conn, &id)?;
    Ok(assemble_question_view(
        id,
        course_id,
        material_id,
        section_id,
        kp_ids,
        source,
        kind,
        difficulty,
        stem,
        options_json,
        answer_key,
        rubric,
        explanation,
        tags_json,
        source_task_id,
        created_at,
        updated_at,
    ))
}

pub fn questions_list(
    conn: &Connection,
    course_id: Option<&str>,
    kp_id: Option<&str>,
    difficulty: Option<&str>,
) -> AppResult<Vec<QuestionView>> {
    questions_list_filtered(
        conn,
        &QuestionListFilter {
            course_id: course_id.map(ToOwned::to_owned),
            kp_id: kp_id.map(ToOwned::to_owned),
            difficulty: difficulty.map(ToOwned::to_owned),
            ..Default::default()
        },
    )
}

pub fn questions_list_filtered(
    conn: &Connection,
    filter: &QuestionListFilter,
) -> AppResult<Vec<QuestionView>> {
    let mut conds = vec![
        "q.deleted_at IS NULL".to_string(),
        "NOT EXISTS (SELECT 1 FROM rs_retest r WHERE r.question_id=q.id AND r.status='reserved')".to_string(),
        "c.deleted_at IS NULL AND c.is_implicit <> 2".to_string(),
        "(q.material_id IS NULL OR qm.deleted_at IS NULL)".to_string(),
        ACTIVE_QUESTION_KP_VISIBILITY_SQL.to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();

    if let Some(ref cid) = filter.course_id
        && !cid.trim().is_empty()
    {
        conds.push("q.course_id = ?".to_string());
        bind.push(SqlValue::Text(cid.trim().to_string()));
    }
    if let Some(ref mid) = filter.material_id
        && !mid.trim().is_empty()
    {
        conds.push("q.material_id = ?".to_string());
        bind.push(SqlValue::Text(mid.trim().to_string()));
    }
    if let Some(ref pid) = filter.plan_id
        && !pid.trim().is_empty()
    {
        let p = pid.trim().to_string();
        conds.push(
            "(
                q.material_id IN (
                    SELECT pm0.material_id
                    FROM plan_material pm0
                    JOIN material m0 ON m0.id = pm0.material_id
                    WHERE pm0.plan_id = ? AND m0.deleted_at IS NULL
                )
                OR (
                    q.material_id IS NULL
                    AND EXISTS (
                        SELECT 1
                        FROM question_kp qk_p
                        JOIN knowledge_point kp_p ON kp_p.id = qk_p.kp_id AND kp_p.deleted_at IS NULL
                        JOIN material m_p ON m_p.id = kp_p.material_id
                        WHERE qk_p.question_id = q.id
                          AND m_p.deleted_at IS NULL
                          AND kp_p.material_id IN (
                              SELECT pm0.material_id
                              FROM plan_material pm0
                              JOIN material m0 ON m0.id = pm0.material_id
                              WHERE pm0.plan_id = ? AND m0.deleted_at IS NULL
                          )
                    )
                )
                OR (
                    (q.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?))
                    AND (
                        NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?)
                        OR NOT EXISTS (
                            SELECT 1
                            FROM question_kp qk_p2
                            JOIN knowledge_point kp_p2 ON kp_p2.id = qk_p2.kp_id AND kp_p2.deleted_at IS NULL
                            LEFT JOIN material m_p2 ON m_p2.id = kp_p2.material_id
                            WHERE qk_p2.question_id = q.id
                              AND kp_p2.material_id IS NOT NULL
                              AND (m_p2.id IS NULL OR m_p2.deleted_at IS NULL)
                        )
                    )
                    AND (
                        q.course_id = (SELECT course_id FROM study_plan WHERE id = ? AND deleted_at IS NULL)
                        OR q.course_id IN (
                            SELECT DISTINCT m2.course_id
                            FROM plan_material pm2
                            JOIN material m2 ON m2.id = pm2.material_id
                            WHERE pm2.plan_id = ? AND m2.deleted_at IS NULL
                        )
                    )
                )
                OR q.source_task_id IN (SELECT id FROM task WHERE scope_kind = 'plan' AND scope_id = ? AND deleted_at IS NULL)
            )"
                .to_string(),
        );
        for _ in 0..7 {
            bind.push(SqlValue::Text(p.clone()));
        }
    }
    if let Some(ref kp) = filter.kp_id
        && !kp.trim().is_empty()
    {
        conds.push(
            "EXISTS (
                SELECT 1
                FROM question_kp qk
                JOIN knowledge_point kp ON kp.id = qk.kp_id AND kp.deleted_at IS NULL
                LEFT JOIN material km ON km.id = kp.material_id
                WHERE qk.question_id = q.id
                  AND qk.kp_id = ?
                  AND (kp.material_id IS NULL OR km.deleted_at IS NULL)
            )"
                .to_string(),
        );
        bind.push(SqlValue::Text(kp.trim().to_string()));
    }
    if let Some(ref diff) = filter.difficulty
        && !diff.trim().is_empty()
    {
        conds.push("q.difficulty = ?".to_string());
        bind.push(SqlValue::Text(diff.trim().to_string()));
    }
    if let Some(ref kind) = filter.kind
        && !kind.trim().is_empty()
    {
        conds.push("q.kind = ?".to_string());
        bind.push(SqlValue::Text(kind.trim().to_string()));
    }
    if let Some(ref source) = filter.source
        && !source.trim().is_empty()
    {
        conds.push("q.source = ?".to_string());
        bind.push(SqlValue::Text(source.trim().to_string()));
    }

    let sql = format!(
        "SELECT q.id, q.course_id, q.material_id, q.section_id, q.source, q.kind,
                q.difficulty, q.stem, q.options_json, q.answer_key, q.rubric,
                q.explanation, q.tags_json, q.source_task_id, q.created_at, q.updated_at
         FROM question q
         JOIN course c ON c.id = q.course_id
         LEFT JOIN material qm ON qm.id = q.material_id
         WHERE {}
         ORDER BY q.created_at DESC, q.id ASC",
        conds.join(" AND ")
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, String>(8)?,
            r.get::<_, String>(9)?,
            r.get::<_, Option<String>>(10)?,
            r.get::<_, Option<String>>(11)?,
            r.get::<_, String>(12)?,
            r.get::<_, Option<String>>(13)?,
            r.get::<_, i64>(14)?,
            r.get::<_, i64>(15)?,
        ))
    })?;

    let mut raw_rows = Vec::new();
    for row in rows {
        raw_rows.push(row?);
    }
    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    let question_ids: Vec<String> = raw_rows.iter().map(|r| r.0.clone()).collect();
    let mut kp_map = load_question_kp_ids_batch(conn, &question_ids)?;

    let mut out = Vec::with_capacity(raw_rows.len());
    for (
        id,
        course_id,
        material_id,
        section_id,
        source,
        kind,
        difficulty,
        stem,
        options_json,
        answer_key,
        rubric,
        explanation,
        tags_json,
        source_task_id,
        created_at,
        updated_at,
    ) in raw_rows
    {
        let kp_ids = kp_map.remove(&id).unwrap_or_default();
        out.push(assemble_question_view(
            id,
            course_id,
            material_id,
            section_id,
            kp_ids,
            source,
            kind,
            difficulty,
            stem,
            options_json,
            answer_key,
            rubric,
            explanation,
            tags_json,
            source_task_id,
            created_at,
            updated_at,
        ));
    }
    Ok(out)
}

pub fn question_get(conn: &Connection, question_id: &str) -> AppResult<QuestionView> {
    let trimmed = question_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::question_not_found(question_id));
    }
    let sql = format!(
        "SELECT q.id, q.course_id, q.material_id, q.section_id, q.source, q.kind,
                q.difficulty, q.stem, q.options_json, q.answer_key, q.rubric,
                q.explanation, q.tags_json, q.source_task_id, q.created_at, q.updated_at
         FROM question q
         JOIN course c ON c.id = q.course_id
         LEFT JOIN material qm ON qm.id = q.material_id
         WHERE q.id = ?1
           AND NOT EXISTS (SELECT 1 FROM rs_retest r WHERE r.question_id=q.id AND r.status='reserved')
           AND q.deleted_at IS NULL
           AND c.deleted_at IS NULL AND c.is_implicit <> 2
           AND (q.material_id IS NULL OR qm.deleted_at IS NULL)
           AND {ACTIVE_QUESTION_KP_VISIBILITY_SQL}"
    );
    let row: Option<_> = conn
        .query_row(
            &sql,
            [trimmed],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, i64>(14)?,
                    r.get::<_, i64>(15)?,
                ))
            },
        )
        .optional()?;

    let (
        id,
        course_id,
        material_id,
        section_id,
        source,
        kind,
        difficulty,
        stem,
        options_json,
        answer_key,
        rubric,
        explanation,
        tags_json,
        source_task_id,
        created_at,
        updated_at,
    ) = row.ok_or_else(|| AppError::question_not_found(trimmed))?;

    build_question_view(
        conn,
        id,
        course_id,
        material_id,
        section_id,
        source,
        kind,
        difficulty,
        stem,
        options_json,
        answer_key,
        rubric,
        explanation,
        tags_json,
        source_task_id,
        created_at,
        updated_at,
    )
}

pub(crate) struct ShortAnswerDraft<'a> {
    pub course: &'a str,
    pub material: Option<&'a str>,
    pub kp_id: Option<&'a str>,
    pub mistake_id: Option<&'a str>,
    pub stem: &'a str,
    pub answer: &'a str,
    pub tags: &'a [String],
}

/// Creating a draft never starts a review session or generates an attempt.
pub(crate) fn insert_short_answer_in_tx(
    tx: &rusqlite::Transaction<'_>,
    input: ShortAnswerDraft<'_>,
    now: i64,
) -> AppResult<QuestionView> {
    let id = uuid::Uuid::now_v7().to_string();
    let source = if input.mistake_id.is_some() {
        "variant"
    } else {
        "ai"
    };
    tx.execute(
        "INSERT INTO question(id,course_id,material_id,source,kind,stem,answer_key,tags_json,created_at,updated_at)
         VALUES (?1,?2,?3,?4,'short_answer',?5,?6,?7,?8,?8)",
        params![id, input.course, input.material, source, input.stem, input.answer,
            serde_json::to_string(input.tags)?, now],
    )?;
    if let Some(kp) = input.kp_id {
        tx.execute(
            "INSERT INTO question_kp(question_id,kp_id) VALUES (?1,?2)",
            params![id, kp],
        )?;
    }
    if let Some(mistake) = input.mistake_id {
        tx.execute(
            "INSERT INTO mistake_variant(mistake_id,question_id,created_at) VALUES (?1,?2,?3)",
            params![mistake, id, now],
        )?;
    }
    question_get(tx, &id)
}

pub fn question_delete(conn: &Connection, question_id: &str) -> AppResult<()> {
    question_delete_at(conn, question_id, now_millis())
}

pub(crate) fn question_delete_at(conn: &Connection, question_id: &str, now: i64) -> AppResult<()> {
    let trimmed = question_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::question_not_found(question_id));
    }
    let changed = conn.execute(
        "UPDATE question SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2 AND deleted_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM rs_retest WHERE question_id=?2 AND status='reserved')",
        params![now, trimmed],
    )?;
    if changed == 0 {
        return Err(AppError::question_not_found(trimmed));
    }
    Ok(())
}

pub(crate) fn map_attempt_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptView> {
    let rubric_raw: String = r.get(8)?;
    let rubric_breakdown: Vec<RubricCriterionItem> =
        serde_json::from_str(&rubric_raw).unwrap_or_default();
    Ok(AttemptView {
        id: r.get(0)?,
        question_id: r.get(1)?,
        answer_json: r.get(2)?,
        is_correct: r.get::<_, i64>(3)? != 0,
        score: r.get(4)?,
        max_score: r.get(5)?,
        feedback: r.get(6)?,
        grading_mode: r.get(7)?,
        rubric_breakdown,
        mistake_id: r.get(9)?,
        original_score: r.get(10)?,
        original_feedback: r.get(11)?,
        appealed: r.get::<_, i64>(12)? != 0,
        appeal_reason: r.get(13)?,
        appealed_score: r.get(14)?,
        appealed_feedback: r.get(15)?,
        appealed_at: r.get(16)?,
        created_at: r.get(17)?,
        updated_at: r.get(18)?,
    })
}

pub fn attempts_list(
    conn: &Connection,
    question_id: Option<&str>,
    course_id: Option<&str>,
) -> AppResult<Vec<AttemptView>> {
    let mut conds = vec![
        "a.deleted_at IS NULL".to_string(),
        "q.deleted_at IS NULL".to_string(),
        "c.deleted_at IS NULL AND c.is_implicit <> 2".to_string(),
        "(q.material_id IS NULL OR qm.deleted_at IS NULL)".to_string(),
        ACTIVE_QUESTION_KP_VISIBILITY_SQL.to_string(),
    ];
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(qid) = question_id
        && !qid.trim().is_empty()
    {
        conds.push("a.question_id = ?".to_string());
        bind.push(SqlValue::Text(qid.trim().to_string()));
    }
    if let Some(cid) = course_id
        && !cid.trim().is_empty()
    {
        conds.push("q.course_id = ?".to_string());
        bind.push(SqlValue::Text(cid.trim().to_string()));
    }

    let sql = format!(
        "SELECT a.id, a.question_id, a.answer_json, a.is_correct, a.score, a.max_score,
                a.feedback, a.grading_mode, a.rubric_breakdown_json, a.mistake_id,
                a.original_score, a.original_feedback, a.appealed, a.appeal_reason,
                a.appealed_score, a.appealed_feedback, a.appealed_at,
                a.created_at, a.updated_at
         FROM attempt a
         JOIN question q ON q.id = a.question_id
         JOIN course c ON c.id = q.course_id
         LEFT JOIN material qm ON qm.id = q.material_id
         WHERE {}
         ORDER BY a.created_at DESC, a.id DESC",
        conds.join(" AND ")
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_attempt_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn optional_count<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    match Option::<serde_json::Value>::deserialize(d)? {
        None => Ok(None),
        Some(serde_json::Value::String(s)) if s.trim().eq_ignore_ascii_case("auto") => Ok(None),
        Some(value) => serde_json::from_value(value)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn explicit_tier(raw: Option<&str>) -> AppResult<Option<&'static str>> {
    match raw.map(str::trim).unwrap_or_default() {
        "" | "auto" => Ok(None),
        "basic" | "brief" => Ok(Some("basic")),
        "intermediate" | "standard" => Ok(Some("intermediate")),
        "challenge" | "deep" => Ok(Some("challenge")),
        bad => Err(AppError::invalid_input(format!(
            "Unsupported difficulty tier: {bad}"
        ))),
    }
}

#[derive(Serialize, Deserialize)]
struct PracticeMatrix {
    profile: Option<String>,
    weights: Option<SubjectWeightMatrixInput>,
    types: Vec<String>,
}

/// Resolve after the runner has filtered history by course, section and topics.
/// Numeric controls are independent, including an explicit basic or five items.
pub(crate) fn apply_practice_plan(
    conn: &Connection,
    req: &RunSkillRequest,
    extra: &serde_json::Value,
    out_lang: &str,
    recommendation: Option<PracticeRecommendation>,
    ctx: &mut serde_json::Map<String, serde_json::Value>,
) -> AppResult<()> {
    let matrix = extra.get("practiceMatrix");
    let fallback = if matrix.is_some() {
        "basic"
    } else {
        "intermediate"
    };
    let requested_tier = explicit_tier(extra.get("difficulty").and_then(|v| v.as_str()))?
        .or(explicit_tier(req.detail.as_deref())?);
    let difficulty = requested_tier
        .or_else(|| recommendation.map(|plan| plan.difficulty))
        .unwrap_or(fallback);
    let requested_count = extra
        .get("count")
        .and_then(|v| v.as_u64())
        .map(|n| n.clamp(1, 20) as u32);
    let count = requested_count
        .or_else(|| recommendation.map(|plan| plan.count))
        .unwrap_or(5);
    let is_zh = out_lang.starts_with("zh");
    ctx.insert("difficulty".into(), difficulty.into());
    ctx.insert("count".into(), count.into());
    if let Some(plan) = recommendation {
        ctx.insert("practiceGuidance".into(), plan.guidance(is_zh).into());
        // Record adaptive fields separately. The generator also validates
        // the resolved count and any explicit type allocation.
        let mut targets = serde_json::Map::new();
        if requested_tier.is_none() {
            targets.insert("difficulty".into(), difficulty.into());
        }
        if requested_count.is_none() {
            targets.insert("count".into(), count.into());
        }
        if !targets.is_empty() {
            ctx.insert("adaptivePracticeTargets".into(), targets.into());
        }
    }

    // The ordinary generator carries raw preferences. Only allocate after the
    // final count is known, so custom weights and the prompt total agree.
    if let Some(matrix) = matrix {
        let matrix: PracticeMatrix = serde_json::from_value(matrix.clone())?;
        let resolved = resolve_subject_matrix(
            conn,
            &req.scope_kind,
            &req.scope_id,
            req.section_ids.as_deref(),
            matrix.profile.as_deref(),
            matrix.weights.as_ref(),
            &matrix.types,
            count,
            is_zh,
        )?;
        let types = if matrix.types.is_empty() {
            resolved.effective_question_types
        } else {
            matrix.types
        };
        ctx.insert("questionTypes".into(), serde_json::to_value(types)?);
        ctx.insert("subjectProfile".into(), resolved.profile_id.into());
        ctx.insert("subjectProfileLabel".into(), resolved.profile_label.into());
        ctx.insert("subjectAutoDetected".into(), resolved.auto_detected.into());
        ctx.insert("subjectGuidance".into(), resolved.guidance.into());
        ctx.insert(
            "typeAllocation".into(),
            serde_json::to_value(resolved.type_allocation)?,
        );
        ctx.insert(
            "focusWeights".into(),
            serde_json::to_value(resolved.focus_weights)?,
        );
    }
    Ok(())
}

pub async fn practice_generate(
    state: Arc<AppState>,
    req: PracticeGenerateRequest,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let difficulty = explicit_tier(req.difficulty.as_deref())?.unwrap_or("auto");
    let mut extra_params = serde_json::json!({
        "count": req.count.map(|n| n.clamp(1, 20)),
        "kpIds": req.kp_ids.unwrap_or_default(),
        "practiceMatrix": PracticeMatrix {
            profile: req.subject_profile,
            weights: req.weight_matrix,
            types: req.question_types.unwrap_or_default(),
        },
    });
    let normalized_addons = crate::skills::normalize_addon_skill_ids(
        req.addon_skill_ids.as_deref(),
        Some("ks.practice.generate"),
    );
    if !normalized_addons.is_empty()
        && let Some(obj) = extra_params.as_object_mut()
    {
        obj.insert(
            "addonSkillIds".to_string(),
            serde_json::json!(normalized_addons),
        );
    }

    let skill_req = RunSkillRequest {
        skill_id: "ks.practice.generate".to_string(),
        scope_kind: req.scope_kind,
        scope_id: req.scope_id,
        section_ids: req.section_ids,
        detail: Some(difficulty.to_owned()),
        out_lang: req.out_lang,
        custom_prompt: req.custom_prompt,
        title: req.title,
    };

    start_skill_task_bg_with_params(state, skill_req, extra_params, emit).await
}

pub async fn practice_import_exam(
    state: &Arc<AppState>,
    req: PracticeImportExamRequest,
) -> AppResult<ExamImportResult> {
    let file_path = req
        .file_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let material_id = req
        .material_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if file_path.is_none() && material_id.is_none() {
        return Err(AppError::invalid_input(
            "Either filePath or materialId is required to import an exam",
        ));
    }

    let plan_id = req
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut target_course_id = req
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if let Some(ref cid) = target_course_id {
        let conn = state.db_read()?;
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM course WHERE id = ?1 AND deleted_at IS NULL AND is_implicit <> 2)",
            [cid],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(AppError::course_not_found(cid));
        }
    } else if let Some(ref pid) = plan_id {
        let conn = state.db_read()?;
        let cid: Option<String> = conn
            .query_row(
                "SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                [pid],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        target_course_id = cid;
    }

    let imported_from_file = file_path.is_some();
    let material = if let Some(path) = file_path {
        import_material(state, path, target_course_id, Some(false), |_| {}).await?
    } else {
        let mid = material_id.unwrap();
        let conn = state.db_read()?;
        let detail = material_get(&conn, &mid)?;
        if detail.material.parse_status.as_str() != "ready" {
            return Err(AppError::invalid_input(format!(
                "Material '{}' is not ready (status: {})",
                mid,
                detail.material.parse_status.as_str()
            )));
        }
        detail.material
    };

    if imported_from_file && let Some(ref pid) = plan_id {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let plan_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM study_plan WHERE id = ?1 AND deleted_at IS NULL)",
            [pid],
            |r| r.get(0),
        )?;
        if plan_exists {
            let next_ord: i64 = conn.query_row(
                "SELECT COALESCE(MAX(ord) + 1, 0) FROM plan_material WHERE plan_id = ?1",
                [pid],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO plan_material (plan_id, material_id, ord)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(plan_id, material_id) DO NOTHING",
                params![pid, &material.id, next_ord],
            )?;
        }
    }

    let task = run_skill_task_to_completion(
        Arc::clone(state),
        RunSkillRequest {
            skill_id: "ks.practice.parse-exam".to_string(),
            scope_kind: "material".to_string(),
            scope_id: material.id.clone(),
            section_ids: None,
            detail: None,
            out_lang: req.out_lang,
            custom_prompt: None,
            title: Some(format!("Exam Import: {}", material.title)),
        },
        crate::tasks::types::noop_emitter(),
    )
    .await?;

    let questions = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let all = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                material_id: Some(material.id.clone()),
                ..Default::default()
            },
        )?;
        all.into_iter()
            .filter(|q| q.source_task_id.as_deref() == Some(&task.id))
            .collect::<Vec<_>>()
    };

    Ok(ExamImportResult {
        material,
        task,
        imported_count: questions.len(),
        questions,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::db::open_db;
    use crate::materials::course_create;

    #[test]
    fn question_get_trims_id_and_rejects_blank() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("practice_trim.db")).unwrap();
        let course = course_create(&conn, "Practice Trim Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_p_1', ?1, 'mcq', 'basic', 'Trim test', '[\"A\",\"B\"]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let q = question_get(&conn, "  q_p_1  ").unwrap();
        assert_eq!(q.id, "q_p_1");

        let blank_err = question_get(&conn, "   ").unwrap_err();
        assert_eq!(blank_err.code, "question_not_found");
    }

    #[test]
    fn questions_list_filtered_excludes_soft_deleted_material() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("practice_mat_del.db")).unwrap();
        let course = course_create(&conn, "Practice Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_q1', ?1, 'pdf', 'Q1.pdf', 'q1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_q2', ?1, 'pdf', 'Q2.pdf', 'q2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_q1', ?1, 'mat_q1', 'KP Q1', 'S1', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_del_mat', ?1, 'mat_q1', 'mcq', 'basic', 'Q Deleted Mat', '[]', 'A', ?2, ?2),
                    ('q_del_qk', ?1, NULL, 'mcq', 'basic', 'Q Deleted QK', '[]', 'A', ?2, ?2),
                    ('q_act_mat', ?1, 'mat_q2', 'mcq', 'basic', 'Q Active Mat', '[]', 'A', ?2, ?2),
                    ('q_standalone', ?1, NULL, 'mcq', 'basic', 'Q Standalone', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES ('q_del_qk', 'kp_q1', 1.0)",
            [],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Practice Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_q1".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mat_q1").unwrap();

        let by_course = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                course_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        let course_stems: Vec<&str> = by_course.iter().map(|q| q.stem.as_str()).collect();
        assert!(!course_stems.contains(&"Q Deleted Mat"));
        assert!(!course_stems.contains(&"Q Deleted QK"));
        assert!(course_stems.contains(&"Q Active Mat"));
        assert!(course_stems.contains(&"Q Standalone"));

        let by_plan = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                plan_id: Some(plan.id),
                ..Default::default()
            },
        )
        .unwrap();
        let plan_stems: Vec<&str> = by_plan.iter().map(|q| q.stem.as_str()).collect();
        assert!(!plan_stems.contains(&"Q Deleted Mat"));
        assert!(!plan_stems.contains(&"Q Deleted QK"));
        assert!(plan_stems.contains(&"Q Standalone"));
    }

    #[test]
    fn questions_list_mixed_question_kp_and_cross_course_plan_scoping() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("practice_mixed_kp.db")).unwrap();
        let c1 = course_create(&conn, "Course 1", None).unwrap();
        let c2 = course_create(&conn, "Course 2", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m1_del', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?3, ?3),
                    ('m2_act', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?3, ?3),
                    ('m1_plan_act', ?1, 'pdf', 'M1Act.pdf', 'm1a.pdf', 'c', 'ready', ?3, ?3),
                    ('m3_c2_act', ?2, 'pdf', 'M3.pdf', 'm3.pdf', 'd', 'ready', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_m1_del', ?1, 'm1_del', 'KP M1 Del', 'S1', ?3, ?3, NULL),
                    ('kp_m2_act', ?1, 'm2_act', 'KP M2 Act', 'S2', ?3, ?3, NULL),
                    ('kp_null', ?1, NULL, 'KP Null', 'S3', ?3, ?3, NULL),
                    ('kp_soft_del', ?1, 'm2_act', 'KP Soft Del', 'S4', ?3, ?3, ?3),
                    ('kp_m3_c2', ?2, 'm3_c2_act', 'KP M3 C2', 'S5', ?3, ?3, NULL)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_m2_kp_del', ?1, 'm2_act', 'mcq', 'basic', 'Q_M2_KP_DEL', '[]', 'A', ?3, ?3),
                    ('q_mixed_del_act', ?1, NULL, 'mcq', 'basic', 'Q_MIXED_DEL_ACT', '[]', 'A', ?3, ?3),
                    ('q_mixed_del_null', ?1, NULL, 'mcq', 'basic', 'Q_MIXED_DEL_NULL', '[]', 'A', ?3, ?3),
                    ('q_only_soft_del_kp', ?1, NULL, 'mcq', 'basic', 'Q_ONLY_SOFT_DEL_KP', '[]', 'A', ?3, ?3),
                    ('q_c2_null_in_plan', ?2, NULL, 'mcq', 'basic', 'Q_C2_NULL_IN_PLAN', '[]', 'A', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_m2_kp_del', 'kp_m1_del', 1.0),
                    ('q_mixed_del_act', 'kp_m1_del', 2.0),
                    ('q_mixed_del_act', 'kp_m2_act', 1.0),
                    ('q_mixed_del_null', 'kp_m1_del', 2.0),
                    ('q_mixed_del_null', 'kp_null', 1.0),
                    ('q_only_soft_del_kp', 'kp_soft_del', 1.0),
                    ('q_c2_null_in_plan', 'kp_m3_c2', 1.0)",
            [],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Mixed Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec![
                    "m1_del".to_string(),
                    "m1_plan_act".to_string(),
                    "m3_c2_act".to_string(),
                ],
            },
        )
        .unwrap();

        material_delete(&mut conn, "m1_del").unwrap();

        let by_del_kp = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                kp_id: Some("kp_m1_del".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(by_del_kp.is_empty());

        let by_c1 = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                course_id: Some(c1.id),
                ..Default::default()
            },
        )
        .unwrap();
        let q_m2 = by_c1.iter().find(|q| q.id == "q_m2_kp_del").unwrap();
        assert_eq!(q_m2.kp_id, None);
        assert!(q_m2.kp_ids.is_empty());

        let q_mixed_act = by_c1.iter().find(|q| q.id == "q_mixed_del_act").unwrap();
        assert_eq!(q_mixed_act.kp_id.as_deref(), Some("kp_m2_act"));
        assert_eq!(q_mixed_act.kp_ids, vec!["kp_m2_act".to_string()]);

        let q_mixed_null = by_c1.iter().find(|q| q.id == "q_mixed_del_null").unwrap();
        assert_eq!(q_mixed_null.kp_id.as_deref(), Some("kp_null"));
        assert_eq!(q_mixed_null.kp_ids, vec!["kp_null".to_string()]);

        assert!(!by_c1.iter().any(|q| q.id == "q_only_soft_del_kp"));

        let by_plan = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                plan_id: Some(plan.id),
                ..Default::default()
            },
        )
        .unwrap();
        let plan_ids: Vec<&str> = by_plan.iter().map(|q| q.id.as_str()).collect();
        assert!(!plan_ids.contains(&"q_mixed_del_act"));
        assert!(!plan_ids.contains(&"q_m2_kp_del"));
        assert!(!plan_ids.contains(&"q_only_soft_del_kp"));
        assert!(plan_ids.contains(&"q_mixed_del_null"));
        assert!(plan_ids.contains(&"q_c2_null_in_plan"));
    }

    #[test]
    fn attempts_list_and_question_get_exclude_soft_deleted_material() {
        use crate::materials::material_delete;

        let dir = tempdir().unwrap();
        let mut conn = open_db(&dir.path().join("attempts_mat_del.db")).unwrap();
        let course = course_create(&conn, "Attempts Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_a1', ?1, 'pdf', 'A1.pdf', 'a1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_a2', ?1, 'pdf', 'A2.pdf', 'a2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_a1', ?1, 'mat_a1', 'KP A1', 'S1', ?2, ?2),
                    ('kp_a2', ?1, 'mat_a2', 'KP A2', 'S2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_a1_mat', ?1, 'mat_a1', 'mcq', 'basic', 'Q A1', '[]', 'A', ?2, ?2),
                    ('q_a1_qk', ?1, NULL, 'mcq', 'basic', 'Q A1 QK', '[]', 'A', ?2, ?2),
                    ('q_a2_act', ?1, 'mat_a2', 'mcq', 'basic', 'Q A2', '[]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight)
             VALUES ('q_a1_qk', 'kp_a1', 1.0),
                    ('q_a2_act', 'kp_a2', 1.0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, feedback, grading_mode, created_at, updated_at)
             VALUES ('att_del_mat', 'q_a1_mat', '\"B\"', 0, 0.0, 1.0, 'W', 'objective', ?1, ?1),
                    ('att_del_qk', 'q_a1_qk', '\"B\"', 0, 0.0, 1.0, 'W', 'objective', ?1, ?1),
                    ('att_act', 'q_a2_act', '\"A\"', 1, 1.0, 1.0, 'OK', 'objective', ?1, ?1)",
            params![now],
        )
        .unwrap();

        material_delete(&mut conn, "mat_a1").unwrap();

        assert_eq!(question_get(&conn, "q_a1_mat").unwrap_err().code, "question_not_found");
        assert_eq!(question_get(&conn, "q_a1_qk").unwrap_err().code, "question_not_found");
        assert_eq!(question_get(&conn, "q_a2_act").unwrap().id, "q_a2_act");

        let by_course = attempts_list(&conn, None, Some(&course.id)).unwrap();
        let ids: Vec<&str> = by_course.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["att_act"]);

        assert!(attempts_list(&conn, Some("q_a1_mat"), None).unwrap().is_empty());
        assert!(attempts_list(&conn, Some("q_a1_qk"), None).unwrap().is_empty());
    }

    #[test]
    fn questions_list_filtered_batches_over_200_questions_with_exact_kp_order() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("batch_245_q.db")).unwrap();
        let course = course_create(&conn, "Batch 245 Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_high_early', ?1, 'KP High Early', 'S1', ?2, ?2, NULL),
                    ('kp_tie_early', ?1, 'KP Tie Early', 'S2', ?2, ?2, NULL),
                    ('kp_tie_late', ?1, 'KP Tie Late', 'S3', ?3, ?3, NULL),
                    ('kp_deleted', ?1, 'KP Deleted', 'S4', ?2, ?2, ?2)",
            params![course.id, now, now + 10],
        )
        .unwrap();

        for i in 0..245usize {
            let qid = format!("q_batch_{i:03}");
            conn.execute(
                "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES (?1, ?2, 'mcq', 'intermediate', ?3, '[\"A\",\"B\"]', 'A', ?4, ?4)",
                params![qid, course.id, format!("Stem {i}"), now + (i as i64)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO question_kp (question_id, kp_id, weight)
                 VALUES (?1, 'kp_tie_late', 1.0),
                        (?1, 'kp_high_early', 2.5),
                        (?1, 'kp_tie_early', 1.0),
                        (?1, 'kp_deleted', 9.0)",
                params![qid],
            )
            .unwrap();
        }

        let listed = questions_list_filtered(
            &conn,
            &QuestionListFilter {
                course_id: Some(course.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(listed.len(), 245);

        let expected_kps = vec![
            "kp_high_early".to_string(),
            "kp_tie_early".to_string(),
            "kp_tie_late".to_string(),
        ];
        for q in &listed {
            assert_eq!(q.kp_ids, expected_kps);
            assert_eq!(q.kp_id.as_deref(), Some("kp_high_early"));
            let single = question_get(&conn, &q.id).unwrap();
            assert_eq!(*q, single);
        }
        // Both sides of the 200-row association fetch boundary must disappear
        // before batching. The rest of the list and its order stay intact.
        for row in &listed[199..201] {
            conn.execute(
                "INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,status,updated_at)
                 VALUES(?1,'early',?2,'kp_high_early',?1,'reserved',1)",
                params![row.id, course.id],
            ).unwrap();
            assert!(question_get(&conn, &row.id).is_err());
        }
        let expected = [&listed[..199], &listed[201..]].concat();
        assert_eq!(questions_list(&conn, Some(&course.id), None, None).unwrap(), expected);
    }

    #[test]
    fn db_read_pool_allows_concurrent_learning_reads_during_active_write_transaction() {
        use std::collections::HashMap;
        use std::sync::Mutex;

        use crate::learning::{MistakeListFilter, mistakes_list, preview_prereq_check};
        use crate::llm::gateway::LlmGateway;
        use crate::secrets::MemoryStore;
        use crate::sidecar::SidecarManager;

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("wal_concurrent.db");
        let conn = open_db(&db_path).unwrap();
        let course = course_create(&conn, "WAL Concurrency Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, importance, created_at, updated_at)
             VALUES ('kp_wal_1', ?1, 'WAL KP 1', 'Summary 1', 4, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_wal_committed', ?1, 'mcq', 'basic', 'Committed Q', '[\"A\",\"B\"]', 'A', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES ('q_wal_committed', 'kp_wal_1', 1.0)",
            [],
        )
        .unwrap();

        let mistakes_dir = dir.path().join("mistakes");
        std::fs::create_dir_all(&mistakes_dir).unwrap();
        let img_path = mistakes_dir.join("m_wal.png");
        std::fs::write(&img_path, [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]).unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, source_image_path, created_at, updated_at)
             VALUES ('m_wal_1', ?1, 'kp_wal_1', 'open', 'concept_unclear', 'Committed Mistake', ?2, ?3, ?3)",
            params![course.id, img_path.to_string_lossy().as_ref(), now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });
        state.init_read_pool(&db_path).unwrap();
        assert!(state.has_read_pool());

        // Hold BOTH the exclusive `state.db` Mutex AND an active uncommitted SQLite write transaction!
        let writer_guard = state.db.lock().unwrap();
        writer_guard
            .execute_batch("BEGIN IMMEDIATE;")
            .expect("BEGIN IMMEDIATE must acquire SQLite writer lock");
        writer_guard
            .execute(
                "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
                 VALUES ('q_wal_uncommitted', ?1, 'mcq', 'basic', 'Uncommitted Q', '[]', 'A', ?2, ?2)",
                params![course.id, now + 1],
            )
            .unwrap();

        // Spawn 4 concurrent reader threads while `writer_guard` is actively held.
        // Any fallback to `state.db.lock()` would deadlock immediately here!
        std::thread::scope(|s| {
            let mut handles = Vec::new();
            for _ in 0..4 {
                let st = Arc::clone(&state);
                let cid = course.id.clone();
                handles.push(s.spawn(move || {
                    let rconn = st.db_read().expect("db_read must not block on writer mutex");
                    let qs = questions_list_filtered(
                        &rconn,
                        &QuestionListFilter {
                            course_id: Some(cid.clone()),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    // WAL snapshot isolation: sees committed row, does not see uncommitted row
                    assert_eq!(qs.len(), 1);
                    assert_eq!(qs[0].id, "q_wal_committed");

                    let prereq =
                        preview_prereq_check(&rconn, Some(&cid), None, None, None).unwrap();
                    assert_eq!(prereq.target_kp_count, 1);

                    let mistakes = mistakes_list(
                        &rconn,
                        &MistakeListFilter {
                            course_id: Some(cid),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(mistakes.len(), 1);
                    drop(rconn);

                    let uri = crate::learning::mistakes::mistake_read_image_from_state(
                        &st, "m_wal_1",
                    )
                    .unwrap();
                    assert!(uri.starts_with("data:image/png;base64,"));
                }));
            }
            for h in handles {
                h.join().expect("concurrent WAL reader thread panicked");
            }
        });

        writer_guard.execute_batch("COMMIT;").unwrap();
        drop(writer_guard);

        // After commit, WAL readers immediately observe the newly committed row
        let rconn = state.db_read().unwrap();
        let qs_after = questions_list_filtered(
            &rconn,
            &QuestionListFilter {
                course_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(qs_after.len(), 2);
    }
}
