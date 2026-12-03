use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::Deserialize;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::learning;
use crate::materials;
use crate::settings;
use crate::tasks::{self, ResolvedChunk};
use crate::tutor::types::{
    CreateTutorSessionInput, TutorMessage, TutorSession, TutorSessionDetail,
};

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
               AND (sp.course_id IS NULL OR c.deleted_at IS NULL)",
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
               AND c.deleted_at IS NULL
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

fn map_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<TutorMessage> {
    let citations_json: Option<String> = r.get(4)?;
    let citations = parse_citations_json(citations_json.as_deref());
    let token_in: i64 = r.get(6)?;
    let token_out: i64 = r.get(7)?;
    Ok(TutorMessage {
        id: r.get(0)?,
        session_id: r.get(1)?,
        role: r.get(2)?,
        content: r.get(3)?,
        citations,
        citations_json,
        context_snippet: r.get(5)?,
        token_in: token_in.max(0) as u64,
        token_out: token_out.max(0) as u64,
        created_at: r.get(8)?,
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

    let mut sql = String::from(
        "SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                artifact_id, provider_id, model_id, created_at, updated_at
         FROM tutor_session
         WHERE 1=1",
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
            artifact_id, provider_id, model_id, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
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
            "SELECT id, title, scope_type, scope_id, material_id, kp_id, mistake_id,
                    artifact_id, provider_id, model_id, created_at, updated_at
             FROM tutor_session
             WHERE id = ?1",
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
                token_in, token_out, created_at
         FROM tutor_message
         WHERE session_id = ?1
         ORDER BY created_at ASC, id ASC",
    )?;
    let rows = stmt.query_map([&session.id], map_message)?;
    let mut messages = Vec::new();
    for r in rows {
        messages.push(r?);
    }
    Ok(TutorSessionDetail { session, messages })
}

pub fn tutor_session_delete(conn: &Connection, session_id: &str) -> AppResult<()> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("sessionId cannot be empty"));
    }
    let affected = conn.execute("DELETE FROM tutor_session WHERE id = ?1", [trimmed])?;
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
    Ok(detail
        .messages
        .into_iter()
        .filter(|m| {
            !exclude_ids.contains(&m.id.as_str())
                && matches!(m.role.as_str(), "user" | "assistant")
                && !m.content.trim().is_empty()
        })
        .collect())
}
