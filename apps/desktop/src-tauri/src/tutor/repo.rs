use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::Deserialize;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning;
use crate::materials;
use crate::settings;
use crate::tasks::{self, ArtifactDetail, ResolvedChunk};
use crate::tutor::types::{
    CreateTutorSessionInput, TutorMessage, TutorSession, TutorSessionDetail,
};

// A previous edition could also open conversations about archived documents.
// Keep those records intact, including sessions linked via an artifact or file.
const LEARNING_SESSION: &str = "scope_type IN ('global','course','material','plan','kp','mistake','artifact')
    AND NOT EXISTS (
        SELECT 1 FROM artifact a
        WHERE a.id = tutor_session.artifact_id
          AND (a.stage = 'research' OR a.skill_id LIKE 'ks.research.%')
    )
    AND NOT EXISTS (
        SELECT 1 FROM material m JOIN course c ON c.id = m.course_id
        WHERE m.id = tutor_session.material_id AND c.is_implicit = 2
    )
    AND NOT EXISTS (
        SELECT 1 FROM course c
        WHERE c.is_implicit = 2 AND c.id = CASE tutor_session.scope_type
            WHEN 'course' THEN tutor_session.scope_id
            WHEN 'plan' THEN (SELECT course_id FROM study_plan WHERE id = tutor_session.scope_id)
            WHEN 'kp' THEN (SELECT course_id FROM knowledge_point WHERE id = tutor_session.scope_id)
            WHEN 'mistake' THEN (SELECT course_id FROM mistake WHERE id = tutor_session.scope_id)
        END
    )";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredResolvedChunk {
    chunk_id: String,
    material_id: String,
    material_title: String,
    section_id: String,
    section_title: String,
    page_start: i32,
    page_end: i32,
    bbox_json: Option<String>,
    snippet: String,
}

impl From<StoredResolvedChunk> for ResolvedChunk {
    fn from(s: StoredResolvedChunk) -> Self {
        Self {
            chunk_id: s.chunk_id,
            material_id: s.material_id,
            material_title: s.material_title,
            section_id: s.section_id,
            section_title: s.section_title,
            page_start: s.page_start,
            page_end: s.page_end,
            bbox_json: s.bbox_json,
            snippet: s.snippet,
        }
    }
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn normalize_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

pub fn normalize_scope_type(raw: Option<&str>) -> AppResult<String> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        None | Some("global") | Some("general") | Some("playground") => Ok("global".to_string()),
        Some("course") => Ok("course".to_string()),
        Some("plan") => Ok("plan".to_string()),
        Some("material") => Ok("material".to_string()),
        Some("kp") => Ok("kp".to_string()),
        Some("mistake") => Ok("mistake".to_string()),
        Some("artifact") => Ok("artifact".to_string()),
        Some(other) => Err(AppError::invalid_input(format!(
            "Unsupported tutor scopeType: {other}"
        ))),
    }
}

fn validate_plan_exists(conn: &Connection, plan_id: &str) -> AppResult<String> {
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT sp.title, sp.course_id
             FROM study_plan sp
             LEFT JOIN course c ON c.id = sp.course_id
             WHERE sp.id = ?1
               AND sp.deleted_at IS NULL
               AND (sp.course_id IS NULL OR (c.deleted_at IS NULL AND c.is_implicit <> 2))",
            [plan_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let (title, _) = row.ok_or_else(|| AppError::plan_not_found(plan_id))?;
    Ok(title)
}

fn validate_kp_exists(conn: &Connection, kp_id: &str) -> AppResult<String> {
    let row: Option<String> = conn
        .query_row(
            "SELECT kp.title
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material m ON m.id = kp.material_id
             WHERE kp.id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
               AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
            [kp_id],
            |r| r.get(0),
        )
        .optional()?;
    row.ok_or_else(|| AppError::invalid_input(format!("Knowledge point not found: {kp_id}")))
}

pub struct ValidatedScopeRefs {
    pub scope_type: String,
    pub scope_id: Option<String>,
    pub material_id: Option<String>,
    pub kp_id: Option<String>,
    pub mistake_id: Option<String>,
    pub artifact_id: Option<String>,
    pub derived_title: Option<String>,
}

pub fn validate_session_scope_and_refs(
    conn: &Connection,
    input: &CreateTutorSessionInput,
) -> AppResult<ValidatedScopeRefs> {
    let scope_type = normalize_scope_type(input.scope_type.as_deref())?;
    let mut scope_id = normalize_opt(input.scope_id.as_deref());
    let mut material_id = normalize_opt(input.material_id.as_deref());
    let mut kp_id = normalize_opt(input.kp_id.as_deref());
    let mut mistake_id = normalize_opt(input.mistake_id.as_deref());
    let mut artifact_id = normalize_opt(input.artifact_id.as_deref());
    let mut derived_title: Option<String> = None;

    match scope_type.as_str() {
        "global" => {}
        "course" => {
            let cid = scope_id
                .as_deref()
                .ok_or_else(|| AppError::invalid_input("scopeId is required for course scope"))?;
            let course = materials::get_course(conn, cid)?;
            derived_title = Some(course.title);
        }
        "plan" => {
            let pid = scope_id
                .as_deref()
                .ok_or_else(|| AppError::invalid_input("scopeId is required for plan scope"))?;
            derived_title = Some(validate_plan_exists(conn, pid)?);
        }
        "material" => {
            let mid = material_id
                .as_deref()
                .or(scope_id.as_deref())
                .ok_or_else(|| {
                    AppError::invalid_input("scopeId or materialId is required for material scope")
                })?;
            let (mat, _) = materials::get_material(conn, mid)?;
            scope_id = Some(mat.id.clone());
            material_id = Some(mat.id);
            derived_title = Some(mat.title);
        }
        "kp" => {
            let kid = kp_id
                .as_deref()
                .or(scope_id.as_deref())
                .ok_or_else(|| AppError::invalid_input("scopeId or kpId is required for kp scope"))?
                .to_string();
            let title = validate_kp_exists(conn, &kid)?;
            scope_id = Some(kid.clone());
            kp_id = Some(kid);
            derived_title = Some(title);
        }
        "mistake" => {
            let msid = mistake_id
                .as_deref()
                .or(scope_id.as_deref())
                .ok_or_else(|| {
                    AppError::invalid_input("scopeId or mistakeId is required for mistake scope")
                })?;
            let mv = learning::mistake_get(conn, msid)?;
            scope_id = Some(mv.id.clone());
            mistake_id = Some(mv.id);
            derived_title = mv
                .kp_title
                .filter(|s| !s.trim().is_empty())
                .or_else(|| Some(truncate_title(&mv.stem, 48)));
        }
        "artifact" => {
            let aid = artifact_id
                .as_deref()
                .or(scope_id.as_deref())
                .ok_or_else(|| {
                    AppError::invalid_input("scopeId or artifactId is required for artifact scope")
                })?;
            let art = tasks::artifact_get(conn, aid)?;
            scope_id = Some(art.summary.id.clone());
            artifact_id = Some(art.summary.id);
            derived_title = Some(art.summary.title);
        }
        _ => {}
    }

    if let Some(ref mid) = material_id
        && scope_type != "material"
    {
        let (mat, _) = materials::get_material(conn, mid)?;
        if derived_title.is_none() {
            derived_title = Some(mat.title);
        }
    }
    if let Some(ref kid) = kp_id
        && scope_type != "kp"
    {
        let title = validate_kp_exists(conn, kid)?;
        if derived_title.is_none() {
            derived_title = Some(title);
        }
    }
    if let Some(ref msid) = mistake_id
        && scope_type != "mistake"
    {
        let mv = learning::mistake_get(conn, msid)?;
        derived_title = mv
            .kp_title
            .filter(|s| !s.trim().is_empty())
            .or_else(|| Some(truncate_title(&mv.stem, 48)));
    }
    if let Some(ref aid) = artifact_id
        && scope_type != "artifact"
    {
        let art = tasks::artifact_get(conn, aid)?;
        derived_title = Some(art.summary.title);
    }

    Ok(ValidatedScopeRefs {
        scope_type,
        scope_id,
        material_id,
        kp_id,
        mistake_id,
        artifact_id,
        derived_title,
    })
}

pub fn validate_focus_overrides(
    conn: &Connection,
    material_id: Option<&str>,
    kp_id: Option<&str>,
    mistake_id: Option<&str>,
    artifact_id: Option<&str>,
) -> AppResult<()> {
    if let Some(mid) = material_id {
        let _ = materials::get_material(conn, mid)?;
    }
    if let Some(kid) = kp_id {
        let _ = validate_kp_exists(conn, kid)?;
    }
    if let Some(msid) = mistake_id {
        let _ = learning::mistake_get(conn, msid)?;
    }
    if let Some(aid) = artifact_id {
        let _ = tasks::artifact_get(conn, aid)?;
    }
    Ok(())
}

pub fn default_session_title(conn: &Connection) -> String {
    let ui_lang = settings::get_settings(conn)
        .map(|s| s.ui_lang)
        .unwrap_or_else(|_| "en-US".to_string());
    if ui_lang == "zh-CN" {
        "AI 辅导".to_string()
    } else {
        "New Tutor Session".to_string()
    }
}

pub fn truncate_title(raw: &str, max_chars: usize) -> String {
    let first_line = raw.lines().find(|l| !l.trim().is_empty()).unwrap_or(raw);
    let clean = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn map_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<TutorSession> {
    Ok(TutorSession {
        id: r.get(0)?,
        title: r.get(1)?,
        scope_type: r.get(2)?,
        scope_id: r.get(3)?,
        material_id: r.get(4)?,
        kp_id: r.get(5)?,
        mistake_id: r.get(6)?,
        artifact_id: r.get(7)?,
        provider_id: r.get(8)?,
        model_id: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}

fn parse_citations_json(raw: Option<&str>) -> Vec<ResolvedChunk> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<StoredResolvedChunk>>(s)
        .map(|items| items.into_iter().map(ResolvedChunk::from).collect())
        .unwrap_or_default()
}

fn parse_auto_selected_skills_json(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

fn map_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<TutorMessage> {
    let citations_json: Option<String> = r.get(4)?;
    let citations = parse_citations_json(citations_json.as_deref());
    let token_in: i64 = r.get(6)?;
    let token_out: i64 = r.get(7)?;
    let auto_skills_json: Option<String> = r.get(9)?;
    let auto_selected_skill_ids = parse_auto_selected_skills_json(auto_skills_json.as_deref());
    Ok(TutorMessage {
        id: r.get(0)?,
        session_id: r.get(1)?,
        role: r.get(2)?,
        content: r.get(3)?,
        citations,
        citations_json,
        context_snippet: r.get(5)?,
        target_page: r.get(10)?,
        finish_reason: r.get(11)?,
        token_in: token_in.max(0) as u64,
        token_out: token_out.max(0) as u64,
        created_at: r.get(8)?,
        auto_selected_skill_ids,
    })
}

pub fn tutor_session_list(
    conn: &Connection,
    scope_type: Option<&str>,
    scope_id: Option<&str>,
) -> AppResult<Vec<TutorSession>> {
    let norm_scope = match scope_type.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Some(normalize_scope_type(Some(s))?),
        None => None,
    };
    let norm_scope_id = normalize_opt(scope_id);

    let mut sql = format!(
        "SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                artifact_id, provider_id, model_id, created_at, updated_at
         FROM tutor_session
         WHERE agent_id = 'general_tutor' AND {LEARNING_SESSION}",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(st) = norm_scope {
        sql.push_str(" AND scope_type = ?");
        bind.push(SqlValue::Text(st));
    }
    if let Some(sid) = norm_scope_id {
        sql.push_str(" AND scope_id = ?");
        bind.push(SqlValue::Text(sid));
    }
    sql.push_str(" ORDER BY updated_at DESC, id DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_session)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn tutor_session_create(
    conn: &Connection,
    input: CreateTutorSessionInput,
) -> AppResult<TutorSession> {
    let refs = validate_session_scope_and_refs(conn, &input)?;
    let explicit_title = normalize_opt(input.title.as_deref());
    let title = explicit_title
        .or(refs.derived_title)
        .unwrap_or_else(|| default_session_title(conn));
    let provider_id = normalize_opt(input.provider_id.as_deref());
    let model_id = normalize_opt(input.model_id.as_deref());

    let id = Uuid::now_v7().to_string();
    let now = now_iso();
    conn.execute(
        "INSERT INTO tutor_session (
            id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
            artifact_id, provider_id, model_id, created_at, updated_at, state_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            id,
            title,
            refs.scope_type,
            refs.scope_id,
            refs.material_id,
            refs.kp_id,
            refs.mistake_id,
            refs.artifact_id,
            provider_id,
            model_id,
            now,
            now,
            "{}",
        ],
    )?;

    get_session(conn, &id)
}

pub fn get_session(conn: &Connection, session_id: &str) -> AppResult<TutorSession> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("sessionId cannot be empty"));
    }
    let session = conn
        .query_row(
            &format!("SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                    artifact_id, provider_id, model_id, created_at, updated_at
             FROM tutor_session
             WHERE id = ?1 AND {LEARNING_SESSION}"),
            [trimmed],
            map_session,
        )
        .optional()?;
    session.ok_or_else(|| AppError::tutor_session_not_found(trimmed))
}

pub fn tutor_session_get(conn: &Connection, session_id: &str) -> AppResult<TutorSessionDetail> {
    let session = get_session(conn, session_id)?;
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, citations_json, context_snippet,
                token_in, token_out, created_at, auto_selected_skills_json, target_page, finish_reason
         FROM tutor_message
         WHERE session_id = ?1
           AND visibility = 'visible'
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([&session.id], map_message)?;
    let mut messages = Vec::new();
    for r in rows {
        messages.push(r?);
    }
    Ok(TutorSessionDetail { session, messages })
}

pub(super) fn lock_turn(session_id: &str) -> AppResult<tokio::sync::OwnedMutexGuard<()>> {
    super::agent_session::acquire_session_turn_mutex(session_id)
        .try_lock_owned()
        .map_err(|_| AppError::new("tutor_busy", "This conversation is already generating a reply"))
}

pub fn tutor_session_rename(
    conn: &Connection,
    session_id: &str,
    title: &str,
) -> AppResult<TutorSession> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 120 || title.contains(['\r', '\n']) {
        return Err(AppError::invalid_input("Expected a title of 1–120 characters"));
    }
    let changed = conn.execute(
        &format!("UPDATE tutor_session SET title = ?1, updated_at = ?2
                  WHERE id = ?3 AND agent_id = 'general_tutor' AND {LEARNING_SESSION}"),
        params![title, now_iso(), session_id.trim()],
    )?;
    if changed == 0 {
        return Err(AppError::tutor_session_not_found(session_id));
    }
    get_session(conn, session_id)
}

// Both the standalone recall and the atomic resend use the same ordering as
// tutor_session_get. Never delete tool records, internal prompts or write receipts.
pub(super) fn truncate_visible_turns(
    tx: &rusqlite::Transaction<'_>,
    session_id: &str,
    user_message_id: &str,
    expected_last_message_id: &str,
) -> AppResult<()> {
    let row = agent_session_get_row(tx, session_id)?;
    if row.agent_id != "general_tutor" {
        return Err(AppError::invalid_input("Expected a general tutor conversation"));
    }
    let changed = tx.execute(
        "DELETE FROM tutor_message
         WHERE session_id = ?1 AND visibility = 'visible' AND role IN ('user', 'assistant')
           AND (created_at, id) >= (
             SELECT created_at, id FROM tutor_message
             WHERE session_id = ?1 AND id = ?2 AND role = 'user' AND visibility = 'visible'
           )
           AND ?3 = (
             SELECT id FROM tutor_message
             WHERE session_id = ?1 AND visibility = 'visible'
               AND (role = 'user' OR (role = 'assistant' AND trim(content) != ''))
             ORDER BY created_at DESC, id DESC LIMIT 1
           )",
        params![row.session.id, user_message_id, expected_last_message_id],
    )?;
    if changed == 0 {
        return Err(AppError::new("tutor_history_changed", "Conversation changed"));
    }
    Ok(())
}

pub fn tutor_turn_recall(
    conn: &Connection,
    session_id: &str,
    user_message_id: &str,
    expected_last_message_id: &str,
) -> AppResult<TutorSessionDetail> {
    let session_id = session_id.trim();
    let _turn = lock_turn(session_id)?;
    let tx = conn.unchecked_transaction()?;
    truncate_visible_turns(&tx, session_id, user_message_id, expected_last_message_id)?;
    touch_session_updated(&tx, session_id, &now_iso())?;
    let detail = tutor_session_get(&tx, session_id)?;
    tx.commit()?;
    Ok(detail)
}

pub fn tutor_session_delete(conn: &Connection, session_id: &str) -> AppResult<()> {
    let _turn = lock_turn(session_id)?;
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("sessionId cannot be empty"));
    }
    let affected = conn.execute(
        &format!("DELETE FROM tutor_session WHERE id = ?1 AND {LEARNING_SESSION}"),
        [trimmed],
    )?;
    if affected == 0 {
        return Err(AppError::tutor_session_not_found(trimmed));
    }
    Ok(())
}

pub struct InsertTutorMessageParams<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub role: &'a str,
    pub content: &'a str,
    pub citations_json: Option<&'a str>,
    pub context_snippet: Option<&'a str>,
    pub created_at: &'a str,
}

pub fn insert_message(conn: &Connection, msg: InsertTutorMessageParams<'_>) -> AppResult<()> {
    conn.execute(
        "INSERT INTO tutor_message (
            id, session_id, role, content, citations_json, context_snippet,
            token_in, token_out, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7)",
        params![
            msg.id,
            msg.session_id,
            msg.role,
            msg.content,
            msg.citations_json,
            msg.context_snippet,
            msg.created_at,
        ],
    )?;
    Ok(())
}

pub fn update_assistant_message(
    conn: &Connection,
    message_id: &str,
    content: &str,
    citations_json: Option<&str>,
    token_in: u64,
    token_out: u64,
) -> AppResult<()> {
    conn.execute(
        "UPDATE tutor_message
         SET content = ?1,
             citations_json = ?2,
             token_in = ?3,
             token_out = ?4
         WHERE id = ?5",
        params![
            content,
            citations_json,
            token_in as i64,
            token_out as i64,
            message_id,
        ],
    )?;
    Ok(())
}

pub fn delete_message(conn: &Connection, message_id: &str) -> AppResult<()> {
    conn.execute("DELETE FROM tutor_message WHERE id = ?1", [message_id])?;
    Ok(())
}

pub fn touch_session_updated(conn: &Connection, session_id: &str, updated_at: &str) -> AppResult<()> {
    conn.execute(
        "UPDATE tutor_session SET updated_at = ?1 WHERE id = ?2",
        params![updated_at, session_id],
    )?;
    Ok(())
}

pub fn maybe_auto_title_session(
    conn: &Connection,
    session: &TutorSession,
    first_user_prompt: &str,
    updated_at: &str,
) -> AppResult<()> {
    if session.scope_type != "global" {
        return touch_session_updated(conn, &session.id, updated_at);
    }
    let is_default = session.title == "New Tutor Session" || session.title == "AI 辅导";
    if !is_default {
        return touch_session_updated(conn, &session.id, updated_at);
    }
    let derived = truncate_title(first_user_prompt, 48);
    if derived.is_empty() {
        return touch_session_updated(conn, &session.id, updated_at);
    }
    conn.execute(
        "UPDATE tutor_session SET title = ?1, updated_at = ?2 WHERE id = ?3",
        params![derived, updated_at, session.id],
    )?;
    Ok(())
}

pub fn load_prior_messages(
    conn: &Connection,
    session_id: &str,
    exclude_ids: &[&str],
) -> AppResult<Vec<TutorMessage>> {
    let detail = tutor_session_get(conn, session_id)?;
    // A failed request can leave a question without an answer, or a partial
    // answer. Neither should become instructions for an unrelated next turn.
    let mut failed = false;
    Ok(detail
        .messages
        .into_iter()
        .filter(|m| {
            if m.role == "user" {
                failed = m.finish_reason.as_deref() == Some("failed");
            }
            !failed
                && !exclude_ids.contains(&m.id.as_str())
                && matches!(m.role.as_str(), "user" | "assistant")
                && !m.content.trim().is_empty()
        })
        .collect())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TutorSaveToNoteInput {
    pub session_id: String,
    #[serde(default)]
    pub message_ids: Option<Vec<String>>,
    #[serde(default)]
    pub title: Option<String>,
}

fn resolve_tutor_note_scope(
    conn: &Connection,
    session: &TutorSession,
) -> (Option<String>, Option<String>, Option<String>) {
    let mut material_id = session.material_id.clone().or_else(|| {
        if session.scope_type == "material" {
            session.scope_id.clone()
        } else {
            None
        }
    });
    let mut plan_id = if session.scope_type == "plan" {
        session.scope_id.clone()
    } else {
        None
    };
    let mut course_id = if session.scope_type == "course" {
        session.scope_id.clone()
    } else {
        None
    };

    if let Some(ref aid) = session.artifact_id
        && let Ok(art) = tasks::artifact_get(conn, aid)
    {
        if course_id.is_none() {
            course_id = art.summary.course_id;
        }
        if material_id.is_none() {
            material_id = art.summary.material_id;
        }
        if plan_id.is_none() {
            plan_id = art.summary.plan_id;
        }
    }

    if let Some(ref mid) = material_id.clone() {
        if let Ok((mat, _)) = materials::get_material(conn, mid) {
            if course_id.is_none() {
                course_id = Some(mat.course_id);
            }
        } else {
            material_id = None;
        }
    }

    if let Some(ref pid) = plan_id.clone() {
        let plan_cid: Option<Option<String>> = conn
            .query_row(
                "SELECT sp.course_id
                 FROM study_plan sp
                 LEFT JOIN course c ON c.id = sp.course_id
                 WHERE sp.id = ?1
                   AND sp.deleted_at IS NULL
                   AND (sp.course_id IS NULL OR (c.deleted_at IS NULL AND c.is_implicit <> 2))",
                [pid],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        match plan_cid {
            Some(maybe_cid) => {
                if course_id.is_none() {
                    course_id = maybe_cid.or_else(|| {
                        conn.query_row(
                            "SELECT m.course_id
                             FROM plan_material pm
                             JOIN material m ON m.id = pm.material_id
                             JOIN course c ON c.id = m.course_id
                             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit <> 2
                             LIMIT 1",
                            [pid],
                            |r| r.get(0),
                        )
                        .optional()
                        .unwrap_or(None)
                    });
                }
            }
            None => {
                plan_id = None;
            }
        }
    }

    if course_id.is_none()
        && let Some(ref kid) = session.kp_id
    {
        course_id = conn
            .query_row(
                "SELECT kp.course_id
                 FROM knowledge_point kp
                 JOIN course c ON c.id = kp.course_id
                 WHERE kp.id = ?1 AND kp.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit <> 2",
                [kid],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
    }

    if course_id.is_none()
        && let Some(ref msid) = session.mistake_id
    {
        course_id = conn
            .query_row(
                "SELECT m.course_id
                 FROM mistake m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit <> 2",
                [msid],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
    }

    if let Some(ref cid) = course_id.clone()
        && materials::get_course(conn, cid).is_err()
    {
        course_id = None;
    }

    (course_id, material_id, plan_id)
}

pub fn save_tutor_to_note(
    conn: &Connection,
    input: TutorSaveToNoteInput,
) -> AppResult<ArtifactDetail> {
    let detail = tutor_session_get(conn, &input.session_id)?;
    let filter_ids: Option<std::collections::HashSet<String>> = input.message_ids.as_ref().and_then(|ids| {
        let set: std::collections::HashSet<String> = ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if set.is_empty() { None } else { Some(set) }
    });

    let selected: Vec<&TutorMessage> = detail
        .messages
        .iter()
        .filter(|m| {
            m.role != "system"
                && !m.content.trim().is_empty()
                && filter_ids
                    .as_ref()
                    .is_none_or(|set| set.contains(m.id.as_str()))
        })
        .collect();

    if selected.is_empty() {
        return Err(AppError::invalid_input(
            if filter_ids.is_some() {
                "No matching tutor messages found to save"
            } else {
                "Tutor session has no messages to save"
            },
        ));
    }

    let app_settings = settings::get_settings(conn)?;
    let out_lang = app_settings
        .output_lang
        .unwrap_or_else(|| app_settings.ui_lang.clone());
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");

    let doc_title = normalize_opt(input.title.as_deref())
        .or_else(|| normalize_opt(Some(&detail.session.title)))
        .unwrap_or_else(|| {
            if is_zh {
                "助教学习笔记".to_string()
            } else {
                "Tutor Study Note".to_string()
            }
        });

    let mut content_md = format!("# {doc_title}\n\n");
    let mut saved_message_ids = Vec::with_capacity(selected.len());

    for msg in &selected {
        saved_message_ids.push(msg.id.clone());
        let role_heading = match msg.role.as_str() {
            "user" => {
                if is_zh {
                    "用户提问"
                } else {
                    "Question"
                }
            }
            "assistant" => {
                if is_zh {
                    "AI 助教解答"
                } else {
                    "AI Tutor"
                }
            }
            other => other,
        };
        content_md.push_str(&format!("### {role_heading}\n\n"));

        if let Some(ref snippet) = msg.context_snippet
            && !snippet.trim().is_empty()
        {
            for line in snippet.trim().lines() {
                if line.trim().is_empty() {
                    content_md.push_str(">\n");
                } else {
                    content_md.push_str(&format!("> {line}\n"));
                }
            }
            content_md.push('\n');
        }

        content_md.push_str(msg.content.trim());
        content_md.push_str("\n\n");
    }

    let (course_id, material_id, plan_id) = resolve_tutor_note_scope(conn, &detail.session);
    let cited_ids = crate::tutor::citations::extract_citation_ids(&content_md);
    let meta = serde_json::json!({
        "sessionId": detail.session.id,
        "messageIds": saved_message_ids,
        "citedChunkIds": cited_ids,
        "citationCount": cited_ids.len(),
    });
    let stage = "learn";
    let metadata_json = serde_json::to_string(&meta)?;

    let artifact_id = Uuid::now_v7().to_string();
    let now = now_millis();

    conn.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, NULL, 'tutor.note', ?5, 'document', ?6, ?7, ?8, NULL, ?9, ?10, ?10)",
        params![
            &artifact_id,
            &course_id,
            &material_id,
            &plan_id,
            stage,
            &doc_title,
            &content_md,
            &out_lang,
            &metadata_json,
            now,
        ],
    )?;

    tasks::artifact_get(conn, &artifact_id)
}

#[derive(Debug, Clone)]
pub struct StoredAgentSessionRow {
    pub session: TutorSession,
    pub agent_id: String,
    pub state_json: String,
}

#[derive(Debug, Clone)]
pub struct StoredAgentMessageRow {
    pub message: TutorMessage,
    pub visibility: String,
    pub tool_calls_json: Option<String>,
    pub tool_call_id: Option<String>,
}

pub struct InsertAgentMessageParams<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub role: &'a str,
    pub content: &'a str,
    pub citations_json: Option<&'a str>,
    pub context_snippet: Option<&'a str>,
    pub token_in: u64,
    pub token_out: u64,
    pub created_at: &'a str,
    pub tool_calls_json: Option<&'a str>,
    pub tool_call_id: Option<&'a str>,
    pub visibility: &'a str,
}

fn map_agent_session_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAgentSessionRow> {
    let state_json: String = r.get(13)?;
    Ok(StoredAgentSessionRow {
        session: TutorSession {
            id: r.get(0)?,
            title: r.get(1)?,
            scope_type: r.get(2)?,
            scope_id: r.get(3)?,
            material_id: r.get(4)?,
            kp_id: r.get(5)?,
            mistake_id: r.get(6)?,
            artifact_id: r.get(7)?,
            provider_id: r.get(8)?,
            model_id: r.get(9)?,
            created_at: r.get(10)?,
            updated_at: r.get(11)?,
        },
        agent_id: r.get(12)?,
        state_json,
    })
}

fn map_agent_message_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StoredAgentMessageRow> {
    let citations_json: Option<String> = r.get(4)?;
    let citations = parse_citations_json(citations_json.as_deref());
    let token_in: i64 = r.get(6)?;
    let token_out: i64 = r.get(7)?;
    let auto_skills_json: Option<String> = r.get(9)?;
    let auto_selected_skill_ids = parse_auto_selected_skills_json(auto_skills_json.as_deref());
    Ok(StoredAgentMessageRow {
        message: TutorMessage {
            id: r.get(0)?,
            session_id: r.get(1)?,
            role: r.get(2)?,
            content: r.get(3)?,
            citations,
            citations_json,
            context_snippet: r.get(5)?,
            target_page: r.get(13)?,
            finish_reason: r.get(14)?,
            token_in: token_in.max(0) as u64,
            token_out: token_out.max(0) as u64,
            created_at: r.get(8)?,
            auto_selected_skill_ids,
        },
        tool_calls_json: r.get(10)?,
        tool_call_id: r.get(11)?,
        visibility: r.get(12)?,
    })
}

pub fn agent_session_create(
    conn: &Connection,
    input: CreateTutorSessionInput,
    agent_id: &str,
    initial_state_json: &str,
) -> AppResult<StoredAgentSessionRow> {
    let refs = validate_session_scope_and_refs(conn, &input)?;
    let explicit_title = normalize_opt(input.title.as_deref());
    let title = explicit_title
        .or(refs.derived_title)
        .unwrap_or_else(|| default_session_title(conn));
    let provider_id = normalize_opt(input.provider_id.as_deref());
    let model_id = normalize_opt(input.model_id.as_deref());
    let clean_agent_id = agent_id.trim();
    if clean_agent_id.is_empty() {
        return Err(AppError::invalid_input("agentId cannot be empty"));
    }

    let id = Uuid::now_v7().to_string();
    let now = now_iso();
    conn.execute(
        "INSERT INTO tutor_session (
            id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
            artifact_id, provider_id, model_id, created_at, updated_at, agent_id, state_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            id,
            title,
            refs.scope_type,
            refs.scope_id,
            refs.material_id,
            refs.kp_id,
            refs.mistake_id,
            refs.artifact_id,
            provider_id,
            model_id,
            now,
            now,
            clean_agent_id,
            initial_state_json,
        ],
    )?;

    agent_session_get_row(conn, &id)
}

pub fn agent_session_get_row(
    conn: &Connection,
    session_id: &str,
) -> AppResult<StoredAgentSessionRow> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("sessionId cannot be empty"));
    }
    let row = conn
        .query_row(
            &format!("SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                    artifact_id, provider_id, model_id, created_at, updated_at, agent_id, state_json
             FROM tutor_session
             WHERE id = ?1 AND {LEARNING_SESSION}"),
            [trimmed],
            map_agent_session_row,
        )
        .optional()?;
    row.ok_or_else(|| AppError::tutor_session_not_found(trimmed))
}

pub fn agent_session_list_recent(
    conn: &Connection,
    agent_id: &str,
    scope_type: Option<&str>,
    scope_id: Option<&str>,
    kp_id: Option<&str>,
    limit: usize,
) -> AppResult<Vec<StoredAgentSessionRow>> {
    let mut sql = format!(
        "SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                artifact_id, provider_id, model_id, created_at, updated_at, agent_id, state_json
         FROM tutor_session
         WHERE agent_id = ? AND {LEARNING_SESSION}",
    );
    let mut bind: Vec<SqlValue> = vec![SqlValue::Text(agent_id.trim().to_string())];
    if let Some(st) = normalize_opt(scope_type) {
        sql.push_str(" AND scope_type = ?");
        bind.push(SqlValue::Text(st));
    }
    if let Some(sid) = normalize_opt(scope_id) {
        sql.push_str(" AND scope_id = ?");
        bind.push(SqlValue::Text(sid));
    }
    if let Some(kid) = normalize_opt(kp_id) {
        sql.push_str(" AND kp_id = ?");
        bind.push(SqlValue::Text(kid));
    }
    sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
    bind.push(SqlValue::Integer(limit.max(1) as i64));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_agent_session_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn agent_session_update_state(
    conn: &Connection,
    session_id: &str,
    state_json: &str,
    updated_at: &str,
) -> AppResult<()> {
    conn.execute(
        "UPDATE tutor_session
         SET state_json = ?1,
             updated_at = ?2
         WHERE id = ?3",
        params![state_json, updated_at, session_id],
    )?;
    Ok(())
}

pub fn agent_message_insert(
    conn: &Connection,
    msg: InsertAgentMessageParams<'_>,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO tutor_message (
            id, session_id, role, content, citations_json, context_snippet,
            token_in, token_out, created_at, tool_calls_json, tool_call_id, visibility
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            msg.id,
            msg.session_id,
            msg.role,
            msg.content,
            msg.citations_json,
            msg.context_snippet,
            msg.token_in as i64,
            msg.token_out as i64,
            msg.created_at,
            msg.tool_calls_json,
            msg.tool_call_id,
            msg.visibility,
        ],
    )?;
    Ok(())
}

pub fn agent_messages_list_visible(
    conn: &Connection,
    session_id: &str,
) -> AppResult<Vec<TutorMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, citations_json, context_snippet,
                token_in, token_out, created_at, auto_selected_skills_json, target_page, finish_reason
         FROM tutor_message
         WHERE session_id = ?1
           AND visibility = 'visible'
           AND role IN ('user', 'assistant')
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([session_id], map_message)?;
    let mut messages = Vec::new();
    for r in rows {
        messages.push(r?);
    }
    Ok(messages)
}

pub fn agent_messages_list_all(
    conn: &Connection,
    session_id: &str,
) -> AppResult<Vec<StoredAgentMessageRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, citations_json, context_snippet,
                token_in, token_out, created_at, auto_selected_skills_json,
                tool_calls_json, tool_call_id, visibility, target_page, finish_reason
         FROM tutor_message
         WHERE session_id = ?1
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([session_id], map_agent_message_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;
    use crate::db::open_memory;
    use crate::materials::course_create;

    fn open_v8_memory() -> Connection {
        let conn = open_memory().unwrap();
        let ver: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        if ver < 8 {
            conn.execute_batch(include_str!(
                "../../migrations/0008_interactive_and_skills.sql"
            ))
            .unwrap();
        }
        conn
    }

    #[test]
    fn recall_is_scoped_ordered_and_preserves_internal_records() {
        let conn = open_memory().unwrap();
        let s = tutor_session_create(&conn, Default::default()).unwrap();
        let other = tutor_session_create(&conn, Default::default()).unwrap();
        conn.execute(
            "INSERT INTO tutor_message (id, session_id, role, content, created_at, visibility) VALUES
               ('a', ?1, 'user', 'intro', '1', 'visible'),
               ('b', ?1, 'assistant', 'first answer', '1', 'visible'),
               ('c', ?1, 'user', 'second question', '1', 'visible'),
               ('d', ?1, 'assistant', 'partial', '1', 'visible'),
               ('e', ?1, 'user', 'follow-up', '2', 'visible'),
               ('f', ?1, 'tool', 'internal tool result', '2', 'internal'),
               ('g', ?2, 'user', 'unrelated', '3', 'visible')",
            params![s.id, other.id],
        ).unwrap();
        conn.execute("INSERT INTO tutor_write_receipt VALUES (?1, 'saved', '{}')", [&s.id]).unwrap();
        conn.execute("UPDATE tutor_message SET target_page=5, finish_reason='failed' WHERE id='c'", []).unwrap();
        let before = tutor_session_get(&conn, &s.id).unwrap();
        assert_eq!(before.messages[2].target_page, Some(5));
        let prior = load_prior_messages(&conn, &s.id, &[]).unwrap();
        assert_eq!(prior.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b", "e"]);
        for (start, last) in [("c", "d"), ("b", "e"), ("g", "e")] {
            assert_eq!(tutor_turn_recall(&conn, &s.id, start, last).unwrap_err().code, "tutor_history_changed");
        }
        let busy = lock_turn(&s.id).unwrap();
        assert_eq!(tutor_turn_recall(&conn, &s.id, "c", "e").unwrap_err().code, "tutor_busy");
        assert_eq!(tutor_session_delete(&conn, &s.id).unwrap_err().code, "tutor_busy");
        drop(busy);
        assert_eq!(tutor_session_get(&conn, &s.id).unwrap(), before);
        let result = tutor_turn_recall(&conn, &s.id, "c", "e").unwrap();
        assert_eq!(result.messages, before.messages[..2]);
        assert_eq!(tutor_session_get(&conn, &other.id).unwrap().messages.len(), 1);
        assert_eq!(agent_messages_list_all(&conn, &s.id).unwrap().len(), 3);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM tutor_write_receipt", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn rename_and_recall_only_change_general_tutor_sessions() {
        let conn = open_memory().unwrap();
        let s = tutor_session_create(&conn, Default::default()).unwrap();
        assert!(tutor_session_rename(&conn, &s.id, "   ").is_err());
        assert!(tutor_session_rename(&conn, &s.id, &"x".repeat(121)).is_err());
        tutor_session_rename(&conn, &s.id, "  原理与应用  ").unwrap();
        assert_eq!(get_session(&conn, &s.id).unwrap().title, "原理与应用");
        conn.execute("UPDATE tutor_session SET agent_id='socratic-coach' WHERE id=?1", [&s.id]).unwrap();
        assert!(tutor_session_rename(&conn, &s.id, "no").is_err());
        assert!(tutor_turn_recall(&conn, &s.id, "a", "z").is_err());
    }

    #[test]
    fn legacy_document_sessions_stay_hidden_and_unchanged() {
        let conn = open_memory().unwrap();
        conn.execute(
            "INSERT INTO tutor_session (id, title, scope_type, scope_id, created_at, updated_at)
             VALUES ('old', 'Old', 'paper', 'doc', '1', '1')",
            [],
        )
        .unwrap();
        assert!(tutor_session_list(&conn, None, None).unwrap().is_empty());
        assert!(get_session(&conn, "old").is_err());
        assert!(tutor_session_delete(&conn, "old").is_err());

        let session = tutor_session_create(&conn, Default::default()).unwrap();
        let visible = tutor_session_list(&conn, None, None).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, session.id);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tutor_session", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn save_tutor_to_note_preserves_citations_and_maps_auto_skills() {
        let conn = open_v8_memory();
        let course = course_create(&conn, "Algorithms", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_t1', ?1, 'pdf', 'CLRS.pdf', 'clrs.pdf', 'sha', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_t1', 'mat_t1', NULL, 0, 1, 'Sorting', 10, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, text, token_count, page_start, page_end)
             VALUES ('ck_t1', 'mat_t1', 'sec_t1', 0, 'Merge sort runs in O(n log n) time.', 10, 11, 13),
                    ('ck_t2', 'mat_t1', 'sec_t1', 1, 'Code example only', 5, 14, 14)",
            [],
        )
        .unwrap();

        let session = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                title: Some("Sorting Help".to_string()),
                scope_type: Some("material".to_string()),
                scope_id: Some("mat_t1".to_string()),
                material_id: Some("mat_t1".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        insert_message(
            &conn,
            InsertTutorMessageParams {
                id: "m_sys",
                session_id: &session.id,
                role: "system",
                content: "internal system prompt",
                citations_json: None,
                context_snippet: None,
                created_at: "2026-01-01T00:00:00.000Z",
            },
        )
        .unwrap();
        insert_message(
            &conn,
            InsertTutorMessageParams {
                id: "m_u1",
                session_id: &session.id,
                role: "user",
                content: "Why is merge sort O(n log n)?",
                citations_json: None,
                context_snippet: Some("Merge sort recurrence"),
                created_at: "2026-01-01T00:00:01.000Z",
            },
        )
        .unwrap();
        insert_message(
            &conn,
            InsertTutorMessageParams {
                id: "m_a1",
                session_id: &session.id,
                role: "assistant",
                content: "By Master Theorem [[cite:ck_t1|p.12]]. Example \x60[[cite:ck_t2|p.14]]\x60.",
                citations_json: None,
                context_snippet: None,
                created_at: "2026-01-01T00:00:02.000Z",
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE tutor_message SET auto_selected_skills_json = ?1 WHERE id = 'm_a1'",
            [r#"["community.brainstorming"]"#],
        )
        .unwrap();

        let detail = tutor_session_get(&conn, &session.id).unwrap();
        assert_eq!(
            detail.messages[2].auto_selected_skill_ids,
            vec!["community.brainstorming".to_string()]
        );

        let note = save_tutor_to_note(
            &conn,
            TutorSaveToNoteInput {
                session_id: session.id,
                message_ids: None,
                title: Some("Merge Sort Notes".to_string()),
            },
        )
        .unwrap();

        assert_eq!(note.summary.output_type, "document");
        assert_eq!(note.summary.skill_id, "tutor.note");
        assert_eq!(note.summary.course_id.as_deref(), Some(course.id.as_str()));
        assert_eq!(note.summary.material_id.as_deref(), Some("mat_t1"));
        assert!(!note.content_md.contains("internal system prompt"));
        assert!(note.content_md.contains("[[cite:ck_t1|p.12]]"));
        assert_eq!(note.citations.len(), 1);
        assert_eq!(note.citations["ck_t1"].page_start, 12);
        assert!(!note.metadata_json.contains("ck_t2"));
        let reopened = tasks::artifact_get(&conn, &note.summary.id).unwrap();
        assert_eq!(reopened.citations, note.citations);
        let stale = crate::tutor::citations::resolve_note_citations(
            &conn, "[[cite:ck_t1|p.401]]",
        ).unwrap();
        assert_eq!((stale[0].page_start, stale[0].page_end), (11, 13));
    }
}
