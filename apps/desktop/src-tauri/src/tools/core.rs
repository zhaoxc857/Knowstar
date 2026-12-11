use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::Serialize;
use serde_json::json;

use crate::error::{AppError, AppResult};
use crate::rag::search::{rag_search, rag_search_materials};
use crate::tasks::repo::artifact_get;
use crate::tools::registry::{AgentTool, ToolAccess, ToolContext, ToolOutput};
use crate::tutor::memory::{
    AgentMemoryListFilter, AgentMemoryScope, AgentMemoryUpsertInput, list_agent_memories,
    resolve_memory_scope_for_context, touch_memory_access_counts, upsert_agent_memory,
};

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        (format!("{head}…"), true)
    } else {
        (head, false)
    }
}

fn tool_access_denied(msg: impl Into<String>) -> AppError {
    AppError::new("tool_access_denied", msg.into())
}

fn ensure_material_belongs_to_course(
    conn: &Connection,
    material_id: &str,
    course_id: &str,
) -> AppResult<()> {
    let matches_course: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM material
             WHERE id = ?1 AND course_id = ?2 AND deleted_at IS NULL
         )",
        params![material_id, course_id],
        |r| r.get(0),
    )?;
    if !matches_course {
        return Err(tool_access_denied(format!(
            "Cross-scope access denied: material '{material_id}' does not belong to course '{course_id}'"
        )));
    }
    Ok(())
}

fn ensure_material_belongs_to_plan(
    conn: &Connection,
    material_id: &str,
    plan_id: &str,
) -> AppResult<()> {
    let matches_plan: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM plan_material pm
             JOIN material m ON m.id = pm.material_id
             WHERE pm.plan_id = ?1 AND pm.material_id = ?2 AND m.deleted_at IS NULL
         ) OR EXISTS(
             SELECT 1 FROM study_plan sp
             JOIN material m ON m.course_id = sp.course_id
             WHERE sp.id = ?1 AND m.id = ?2 AND sp.deleted_at IS NULL AND m.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM plan_material pm2 WHERE pm2.plan_id = ?1)
         )",
        params![plan_id, material_id],
        |r| r.get(0),
    )?;
    if !matches_plan {
        return Err(tool_access_denied(format!(
            "Cross-scope access denied: material '{material_id}' does not belong to plan '{plan_id}'"
        )));
    }
    Ok(())
}

fn ensure_chunk_in_scope(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    chunk_id: &str,
    chunk_material_id: &str,
    chunk_course_id: &str,
) -> AppResult<bool> {
    let sk = scope_kind.trim().to_ascii_lowercase();
    let sid = scope_id.trim();
    if sid.is_empty() || sk.is_empty() || sk == "global" {
        return Ok(true);
    }
    let allowed = match sk.as_str() {
        "course" => chunk_course_id == sid,
        "material" => chunk_material_id == sid,
        "plan" | "study_plan" => ensure_material_belongs_to_plan(conn, chunk_material_id, sid).is_ok(),
        "kp" | "knowledge_point" => {
            let kp_course: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            kp_course.as_deref() == Some(chunk_course_id)
        }
        "mistake" => {
            let m_course: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            m_course.as_deref() == Some(chunk_course_id)
        }
        "paper" => {
            let p_mat: Option<String> = conn
                .query_row(
                    "SELECT material_id FROM paper WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            p_mat.as_deref() == Some(chunk_material_id)
        }
        "research_project" | "project" | "researchproject" => {
            let cite_needle = format!("%[[cite:{chunk_id}%");
            let link_needle = format!("%chunk:{chunk_id}%");
            conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM research_project_paper rpp
                     JOIN paper p ON p.id = rpp.paper_id
                     WHERE rpp.project_id = ?1
                       AND p.material_id = ?2
                       AND p.deleted_at IS NULL
                 ) OR EXISTS(
                     SELECT 1 FROM manuscript_section ms
                     WHERE ms.project_id = ?1
                       AND ms.draft_md LIKE ?3
                 ) OR EXISTS(
                     SELECT 1 FROM claim_audit ca
                     WHERE ca.project_id = ?1
                       AND ca.evidence_links_json LIKE ?4
                 )",
                params![sid, chunk_material_id, cite_needle, link_needle],
                |r| r.get(0),
            )?
        }
        _ => true,
    };
    Ok(allowed)
}

fn ensure_artifact_in_scope(
    conn: &Connection,
    ctx: &ToolContext,
    detail: &crate::tasks::types::ArtifactDetail,
) -> AppResult<()> {
    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
    let sid = ctx.scope_id.trim();
    if sid.is_empty() || sk.is_empty() || sk == "global" {
        return Ok(());
    }

    let resolve_artifact_course = || -> AppResult<Option<String>> {
        if let Some(ref cid) = detail.summary.course_id {
            return Ok(Some(cid.clone()));
        }
        if let Some(ref mid) = detail.summary.material_id {
            return conn
                .query_row(
                    "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
                    [mid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(Into::into);
        }
        if let Some(ref pid) = detail.summary.plan_id {
            return conn
                .query_row(
                    "SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                    [pid],
                    |r| r.get(0),
                )
                .optional()
                .map(|o| o.flatten())
                .map_err(Into::into);
        }
        Ok(None)
    };

    let allowed = match sk.as_str() {
        "course" => resolve_artifact_course()?.as_deref() == Some(sid),
        "material" => {
            detail.summary.material_id.as_deref() == Some(sid)
                || conn.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM artifact_section asec
                         JOIN section s ON s.id = asec.section_id
                         WHERE asec.artifact_id = ?1 AND s.material_id = ?2
                     )",
                    params![&detail.summary.id, sid],
                    |r| r.get::<_, bool>(0),
                )?
        }
        "plan" | "study_plan" => {
            detail.summary.plan_id.as_deref() == Some(sid)
                || detail
                    .summary
                    .material_id
                    .as_deref()
                    .is_some_and(|mid| ensure_material_belongs_to_plan(conn, mid, sid).is_ok())
        }
        "kp" | "knowledge_point" => {
            let kp_course: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            kp_course.is_some() && resolve_artifact_course()? == kp_course
        }
        "mistake" => {
            let m_course: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            m_course.is_some() && resolve_artifact_course()? == m_course
        }
        "research_project" | "project" | "researchproject" => conn.query_row(
            "SELECT EXISTS(
                 SELECT 1
                 FROM artifact a
                 LEFT JOIN task t ON t.id = a.task_id
                 WHERE a.id = ?1
                   AND (
                       (t.scope_kind IN ('research_project', 'project') AND t.scope_id = ?2)
                       OR json_extract(a.metadata_json, '$.researchProjectId') = ?2
                       OR EXISTS (
                           SELECT 1 FROM research_project_paper rpp
                           LEFT JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                           WHERE rpp.project_id = ?2
                             AND (
                                 (t.scope_kind = 'paper' AND t.scope_id = rpp.paper_id)
                                 OR json_extract(a.metadata_json, '$.paperId') = rpp.paper_id
                                 OR (a.material_id IS NOT NULL AND a.material_id = p.material_id)
                                 OR (
                                     json_type(a.metadata_json, '$.paperIds') = 'array'
                                     AND EXISTS (
                                         SELECT 1 FROM json_each(a.metadata_json, '$.paperIds') je
                                         WHERE je.value = rpp.paper_id
                                     )
                                 )
                             )
                       )
                   )
             )",
            params![&detail.summary.id, sid],
            |r| r.get(0),
        )?,
        "paper" => conn.query_row(
            "SELECT EXISTS(
                 SELECT 1
                 FROM artifact a
                 LEFT JOIN task t ON t.id = a.task_id
                 WHERE a.id = ?1
                   AND (
                       (t.scope_kind = 'paper' AND t.scope_id = ?2)
                       OR json_extract(a.metadata_json, '$.paperId') = ?2
                       OR (
                           a.material_id IS NOT NULL
                           AND a.material_id = (
                               SELECT p.material_id FROM paper p WHERE p.id = ?2 AND p.deleted_at IS NULL
                           )
                       )
                       OR (
                           json_type(a.metadata_json, '$.paperIds') = 'array'
                           AND EXISTS (
                               SELECT 1 FROM json_each(a.metadata_json, '$.paperIds') je
                               WHERE je.value = ?2
                           )
                       )
                   )
             )",
            params![&detail.summary.id, sid],
            |r| r.get(0),
        )?,
        _ => true,
    };

    if !allowed {
        return Err(tool_access_denied(format!(
            "Cross-scope access denied: artifact '{}' does not belong to active {} scope '{}'",
            detail.summary.id, ctx.scope_kind, sid
        )));
    }
    Ok(())
}

pub struct RagSearchScopeTool;

#[async_trait]
impl AgentTool for RagSearchScopeTool {
    fn name(&self) -> &'static str {
        "rag_search_scope"
    }

    fn description(&self) -> &'static str {
        "Search indexed course, material, study plan, paper, or research project chunks within the active scope using KnowStar hybrid lexical+vector RAG."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query text targeting concepts, equations, methods, or claims."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of chunks to return (1-25, default 8).",
                    "minimum": 1,
                    "maximum": 25
                },
                "materialId": {
                    "type": "string",
                    "description": "Optional material ID to narrow search within the current scope."
                }
            },
            "required": ["query"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::invalid_input("rag_search_scope requires non-empty 'query'"))?
            .to_string();

        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 25) as u32)
            .unwrap_or(8);

        let material_override = args
            .get("materialId")
            .or_else(|| args.get("material_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let scope_kind = ctx.scope_kind.trim().to_ascii_lowercase();
        let scope_id = ctx.scope_id.trim().to_string();

        let hits = match scope_kind.as_str() {
            "course" if !scope_id.is_empty() => {
                if let Some(ref mid) = material_override {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    ensure_material_belongs_to_course(&conn, mid, &scope_id)?;
                }
                rag_search(
                    &ctx.state,
                    query,
                    Some(scope_id),
                    material_override,
                    None,
                    Some(limit),
                )
                .await?
            }
            "material" if !scope_id.is_empty() => {
                if let Some(ref mid) = material_override
                    && mid != &scope_id
                {
                    return Err(tool_access_denied(format!(
                        "Cross-scope access denied: active material scope is '{scope_id}', cannot query '{mid}'"
                    )));
                }
                rag_search(&ctx.state, query, None, Some(scope_id), None, Some(limit)).await?
            }
            "plan" | "study_plan" if !scope_id.is_empty() => {
                if let Some(ref mid) = material_override {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    ensure_material_belongs_to_plan(&conn, mid, &scope_id)?;
                }
                rag_search(
                    &ctx.state,
                    query,
                    None,
                    material_override,
                    Some(scope_id),
                    Some(limit),
                )
                .await?
            }
            "paper" if !scope_id.is_empty() => {
                let linked_material_id: Option<String> = {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    conn.query_row(
                        "SELECT material_id FROM paper WHERE id = ?1 AND deleted_at IS NULL",
                        [&scope_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten()
                };
                match linked_material_id {
                    Some(mid) => {
                        if let Some(ref req_mid) = material_override
                            && req_mid != &mid
                        {
                            return Err(tool_access_denied(format!(
                                "Cross-scope access denied: material '{req_mid}' is not linked to paper '{scope_id}'"
                            )));
                        }
                        rag_search(&ctx.state, query, None, Some(mid), None, Some(limit)).await?
                    }
                    None => {
                        return Ok(ToolOutput::ok(
                            format!("No indexed PDF material linked to paper '{scope_id}'."),
                            Some(json!({ "hits": [] })),
                        ));
                    }
                }
            }
            "research_project" | "project" | "researchproject" if !scope_id.is_empty() => {
                let project_material_ids: Vec<String> = {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let mut stmt = conn.prepare(
                        "SELECT DISTINCT p.material_id
                         FROM research_project_paper rpp
                         JOIN paper p ON p.id = rpp.paper_id
                         WHERE rpp.project_id = ?1
                           AND p.deleted_at IS NULL
                           AND p.material_id IS NOT NULL",
                    )?;
                    let rows = stmt.query_map([&scope_id], |r| r.get::<_, String>(0))?;
                    rows.collect::<Result<Vec<_>, _>>()?
                };
                if let Some(ref req_mid) = material_override
                    && !project_material_ids.iter().any(|m| m == req_mid)
                {
                    return Err(tool_access_denied(format!(
                        "Cross-scope access denied: material '{req_mid}' does not belong to research project '{scope_id}'"
                    )));
                }
                if project_material_ids.is_empty() {
                    return Ok(ToolOutput::ok(
                        format!(
                            "No indexed PDF materials linked to research project '{scope_id}'."
                        ),
                        Some(json!({ "hits": [] })),
                    ));
                }
                rag_search_materials(
                    &ctx.state,
                    query,
                    None,
                    material_override,
                    None,
                    Some(project_material_ids),
                    Some(limit),
                )
                .await?
            }
            "knowledge_point" | "kp" if !scope_id.is_empty() => {
                let kp_scope: Option<(String, Option<String>)> = {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let found: Option<(String, Option<String>)> = conn
                        .query_row(
                            "SELECT course_id, material_id
                             FROM knowledge_point
                             WHERE id = ?1 AND deleted_at IS NULL",
                            [&scope_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let (Some((cid, _)), Some(req_mid)) = (&found, &material_override) {
                        ensure_material_belongs_to_course(&conn, req_mid, cid)?;
                    }
                    found
                };
                match kp_scope {
                    Some((course_id, kp_mat_id)) => {
                        rag_search(
                            &ctx.state,
                            query,
                            Some(course_id),
                            material_override.or(kp_mat_id),
                            None,
                            Some(limit),
                        )
                        .await?
                    }
                    None => {
                        return Ok(ToolOutput::ok(
                            format!("Knowledge point '{scope_id}' not found."),
                            Some(json!({ "hits": [] })),
                        ));
                    }
                }
            }
            "mistake" if !scope_id.is_empty() => {
                let mistake_course: Option<String> = {
                    let conn = ctx
                        .state
                        .db
                        .lock()
                        .map_err(|_| AppError::db("DB lock poisoned"))?;
                    let cid: Option<String> = conn
                        .query_row(
                            "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                            [&scope_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let (Some(c), Some(req_mid)) = (&cid, &material_override) {
                        ensure_material_belongs_to_course(&conn, req_mid, c)?;
                    }
                    cid
                };
                match mistake_course {
                    Some(cid) => {
                        rag_search(
                            &ctx.state,
                            query,
                            Some(cid),
                            material_override,
                            None,
                            Some(limit),
                        )
                        .await?
                    }
                    None => {
                        return Ok(ToolOutput::ok(
                            format!("Mistake '{scope_id}' not found."),
                            Some(json!({ "hits": [] })),
                        ));
                    }
                }
            }
            _ => {
                rag_search(&ctx.state, query, None, material_override, None, Some(limit)).await?
            }
        };

        if hits.is_empty() {
            return Ok(ToolOutput::ok(
                "No matching chunks found in the current scope.",
                Some(json!({ "hits": [] })),
            ));
        }

        let formatted = hits
            .iter()
            .map(|h| {
                format!(
                    "[chunk:{}|p.{}] ({} — {})\n{}",
                    h.chunk_id, h.page_start, h.material_title, h.section_title, h.snippet
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");

        Ok(ToolOutput::ok(
            formatted,
            Some(json!({ "hits": serde_json::to_value(&hits)? })),
        ))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchedChunkRecord {
    chunk_id: String,
    material_id: String,
    material_title: String,
    section_id: String,
    section_title: String,
    page_start: i32,
    page_end: i32,
    text: String,
    truncated: bool,
}

pub struct FetchChunksByIdTool;

#[async_trait]
impl AgentTool for FetchChunksByIdTool {
    fn name(&self) -> &'static str {
        "fetch_chunks_by_id"
    }

    fn description(&self) -> &'static str {
        "Fetch verbatim source text and page provenance for one or more exact chunk IDs so claims and citations can be verified word-for-word."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "chunkIds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "List of exact chunk IDs to resolve (maximum 50 per call)."
                },
                "maxCharsPerChunk": {
                    "type": "integer",
                    "description": "Maximum characters returned per chunk (200-12000, default 4000).",
                    "minimum": 200,
                    "maximum": 12000
                }
            },
            "required": ["chunkIds"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let raw_ids = args
            .get("chunkIds")
            .or_else(|| args.get("chunk_ids"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                AppError::invalid_input("fetch_chunks_by_id requires array field 'chunkIds'")
            })?;

        let max_chars = args
            .get("maxCharsPerChunk")
            .or_else(|| args.get("max_chars_per_chunk"))
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(200, 12_000) as usize)
            .unwrap_or(4_000);

        let mut ordered_unique = Vec::new();
        let mut seen = HashSet::new();
        for item in raw_ids {
            if let Some(id) = item.as_str().map(str::trim).filter(|s| !s.is_empty())
                && seen.insert(id.to_string())
            {
                ordered_unique.push(id.to_string());
                if ordered_unique.len() >= 50 {
                    break;
                }
            }
        }

        if ordered_unique.is_empty() {
            return Ok(ToolOutput::ok(
                "No valid chunkIds provided.",
                Some(json!({ "chunks": [], "missingChunkIds": [] })),
            ));
        }

        let by_id: HashMap<String, FetchedChunkRecord> = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let mut map = HashMap::new();
            for batch in ordered_unique.chunks(200) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                            c.page_start, c.page_end, c.text, m.course_id
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     JOIN material m ON m.id = c.material_id
                     JOIN course co ON co.id = m.course_id
                     WHERE c.id IN ({placeholders})
                       AND m.deleted_at IS NULL
                       AND co.deleted_at IS NULL"
                );
                let bind: Vec<SqlValue> = batch
                    .iter()
                    .map(|id| SqlValue::Text(id.clone()))
                    .collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(bind), |r| {
                    let raw_text: String = r.get(7)?;
                    let chunk_course_id: String = r.get(8)?;
                    let (text, truncated) = truncate_chars(&raw_text, max_chars);
                    Ok((
                        FetchedChunkRecord {
                            chunk_id: r.get(0)?,
                            material_id: r.get(1)?,
                            material_title: r.get(2)?,
                            section_id: r.get(3)?,
                            section_title: r.get(4)?,
                            page_start: r.get(5)?,
                            page_end: r.get(6)?,
                            text,
                            truncated,
                        },
                        chunk_course_id,
                    ))
                })?;
                for row in rows {
                    let (rec, chunk_course_id) = row?;
                    if !ensure_chunk_in_scope(
                        &conn,
                        &ctx.scope_kind,
                        &ctx.scope_id,
                        &rec.chunk_id,
                        &rec.material_id,
                        &chunk_course_id,
                    )? {
                        return Err(tool_access_denied(format!(
                            "Cross-scope access denied: chunk '{}' does not belong to active {} scope '{}'",
                            rec.chunk_id, ctx.scope_kind, ctx.scope_id
                        )));
                    }
                    map.insert(rec.chunk_id.clone(), rec);
                }
            }
            map
        };

        let mut chunks = Vec::new();
        let mut missing = Vec::new();
        for id in ordered_unique {
            if let Some(rec) = by_id.get(&id) {
                chunks.push(rec.clone());
            } else {
                missing.push(id);
            }
        }

        let mut lines = Vec::new();
        for rec in &chunks {
            let page_label = if rec.page_start == rec.page_end {
                format!("p.{}", rec.page_start)
            } else {
                format!("p.{}-{}", rec.page_start, rec.page_end)
            };
            lines.push(format!(
                "[chunk:{}|{}] ({} — {})\n{}",
                rec.chunk_id, page_label, rec.material_title, rec.section_title, rec.text
            ));
        }
        if !missing.is_empty() {
            lines.push(format!("Missing chunk IDs (not found): {}", missing.join(", ")));
        }

        let content = if lines.is_empty() {
            "No matching chunks found.".to_string()
        } else {
            lines.join("\n\n")
        };

        Ok(ToolOutput::ok(
            content,
            Some(json!({
                "chunks": chunks,
                "missingChunkIds": missing,
            })),
        ))
    }
}

pub struct ReadArtifactTool;

#[async_trait]
impl AgentTool for ReadArtifactTool {
    fn name(&self) -> &'static str {
        "read_artifact"
    }

    fn description(&self) -> &'static str {
        "Read an existing KnowStar artifact (lecture notes, review summary, paper quick card, or report) by ID in read-only mode."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "artifactId": {
                    "type": "string",
                    "description": "Exact artifact ID to load."
                },
                "maxChars": {
                    "type": "integer",
                    "description": "Maximum markdown characters to return (500-60000, default 16000).",
                    "minimum": 500,
                    "maximum": 60000
                }
            },
            "required": ["artifactId"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let artifact_id = args
            .get("artifactId")
            .or_else(|| args.get("artifact_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::invalid_input("read_artifact requires non-empty string 'artifactId'")
            })?
            .to_string();

        let max_chars = args
            .get("maxChars")
            .or_else(|| args.get("max_chars"))
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(500, 60_000) as usize)
            .unwrap_or(16_000);

        let detail = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let loaded = artifact_get(&conn, &artifact_id)?;
            ensure_artifact_in_scope(&conn, ctx, &loaded)?;
            loaded
        };

        let (body, truncated) = truncate_chars(&detail.content_md, max_chars);
        let content = format!(
            "# {} (artifact:{}, skill:{}, stage:{})\n\n{}",
            detail.summary.title, detail.summary.id, detail.summary.skill_id, detail.summary.stage, body
        );

        Ok(ToolOutput::ok(
            content,
            Some(json!({
                "id": detail.summary.id,
                "title": detail.summary.title,
                "skillId": detail.summary.skill_id,
                "stage": detail.summary.stage,
                "outputType": detail.summary.output_type,
                "outLang": detail.summary.out_lang,
                "truncated": truncated,
                "citationCount": detail.citations.len(),
            })),
        ))
    }
}

pub struct RecallAgentMemoriesTool;

#[async_trait]
impl AgentTool for RecallAgentMemoriesTool {
    fn name(&self) -> &'static str {
        "recall_agent_memories"
    }

    fn description(&self) -> &'static str {
        "Recall persisted cross-session agent memories for the active course, research project, and global scope, optionally filtered by keyword query or category."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional keyword query matching memory key or content."
                },
                "category": {
                    "type": "string",
                    "enum": [
                        "hypothesis",
                        "dataset_spec",
                        "weakness_profile",
                        "finding",
                        "preference",
                        "constraint"
                    ],
                    "description": "Optional memory category filter."
                },
                "includeGlobal": {
                    "type": "boolean",
                    "description": "Whether to also include global memories alongside the active scope (default true)."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 30,
                    "description": "Maximum memories to return (1-30, default 12)."
                }
            }
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let query = args
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let category = args
            .get("category")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let include_global = args
            .get("includeGlobal")
            .or_else(|| args.get("include_global"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 30) as u32)
            .unwrap_or(12);

        let records = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (resolved_scope, resolved_id) =
                resolve_memory_scope_for_context(&conn, &ctx.scope_kind, &ctx.scope_id);
            let items = list_agent_memories(
                &conn,
                Some(AgentMemoryListFilter {
                    scope_kind: Some(resolved_scope.as_str().to_string()),
                    scope_id: if resolved_scope == AgentMemoryScope::Global {
                        None
                    } else {
                        Some(resolved_id)
                    },
                    category,
                    query,
                    include_global: Some(include_global),
                    pinned_only: None,
                    limit: Some(limit),
                }),
            )?;
            let ids: Vec<String> = items.iter().map(|m| m.id.clone()).collect();
            let _ = touch_memory_access_counts(&conn, &ids);
            items
        };

        if records.is_empty() {
            return Ok(ToolOutput::ok(
                "No matching scoped or global agent memories found.",
                Some(json!({ "count": 0, "memories": [] })),
            ));
        }

        let lines: Vec<String> = records
            .iter()
            .map(|m| {
                let pin = if m.pinned { " [PINNED]" } else { "" };
                format!(
                    "- [{}:{}{}] ({}) {}",
                    m.scope_kind.as_str(),
                    m.category.as_str(),
                    pin,
                    m.memory_key,
                    m.content
                )
            })
            .collect();

        Ok(ToolOutput::ok(
            lines.join("\n"),
            Some(json!({
                "count": records.len(),
                "memories": records,
            })),
        ))
    }
}

pub struct SaveAgentMemoryTool;

#[async_trait]
impl AgentTool for SaveAgentMemoryTool {
    fn name(&self) -> &'static str {
        "save_agent_memory"
    }

    fn description(&self) -> &'static str {
        "Persist a concise cross-session memory (research hypothesis, validated dataset spec, learner weakness rule, key finding, preference, or constraint) into the active course, research project, or global scope."
    }

    fn parameters_schema(&self) -> serde_json::Value {
        json!({
            "type": "object",
            "properties": {
                "memoryKey": {
                    "type": "string",
                    "description": "Stable snake_case identifier for deduplication/updates within the scope (e.g. 'h1_sparse_routing' or 'chain_rule_inner_deriv')."
                },
                "category": {
                    "type": "string",
                    "enum": [
                        "hypothesis",
                        "dataset_spec",
                        "weakness_profile",
                        "finding",
                        "preference",
                        "constraint"
                    ],
                    "description": "Semantic category of the memory entry."
                },
                "content": {
                    "type": "string",
                    "description": "Concise, factual memory statement (<= 2000 characters)."
                },
                "scopeKind": {
                    "type": "string",
                    "enum": ["global", "course", "research_project"],
                    "description": "Optional target scope override; defaults to the active course or research_project scope."
                },
                "confidence": {
                    "type": "number",
                    "minimum": 0.0,
                    "maximum": 1.0,
                    "description": "Optional confidence score in [0.0, 1.0] (default 0.85)."
                },
                "pinned": {
                    "type": "boolean",
                    "description": "Optional pin flag so high-priority invariants are always injected first."
                }
            },
            "required": ["category", "content"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput> {
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::invalid_input("save_agent_memory requires non-empty 'content'")
            })?
            .to_string();

        let category = args
            .get("category")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("finding")
            .to_string();

        let memory_key = args
            .get("memoryKey")
            .or_else(|| args.get("memory_key"))
            .or_else(|| args.get("key"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let requested_scope = args
            .get("scopeKind")
            .or_else(|| args.get("scope_kind"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let requested_scope_id = args
            .get("scopeId")
            .or_else(|| args.get("scope_id"))
            .or_else(|| args.get("courseId"))
            .or_else(|| args.get("course_id"))
            .or_else(|| args.get("projectId"))
            .or_else(|| args.get("project_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let confidence = args.get("confidence").and_then(|v| v.as_f64());
        let pinned = args.get("pinned").and_then(|v| v.as_bool());

        let saved = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (default_scope, default_scope_id) =
                resolve_memory_scope_for_context(&conn, &ctx.scope_kind, &ctx.scope_id);

            if let Some(req_sid) = requested_scope_id
                && (default_scope == AgentMemoryScope::Global || req_sid != default_scope_id)
            {
                return Err(tool_access_denied(format!(
                    "Cross-scope memory write denied: cannot target scope id '{req_sid}' from active {} scope '{}'",
                    ctx.scope_kind, ctx.scope_id
                )));
            }

            let (eff_scope_kind, eff_scope_id) = match requested_scope {
                Some(raw) => {
                    let parsed = AgentMemoryScope::from_raw(raw)?;
                    match parsed {
                        AgentMemoryScope::Global => ("global".to_string(), None),
                        sc if sc == default_scope && !default_scope_id.is_empty() => {
                            (sc.as_str().to_string(), Some(default_scope_id))
                        }
                        sc => {
                            return Err(tool_access_denied(format!(
                                "Cross-scope memory write denied: requested scopeKind '{}' is incompatible with active {} scope (resolved '{}')",
                                sc.as_str(),
                                ctx.scope_kind,
                                default_scope.as_str()
                            )));
                        }
                    }
                }
                None => (
                    default_scope.as_str().to_string(),
                    if default_scope == AgentMemoryScope::Global {
                        None
                    } else {
                        Some(default_scope_id)
                    },
                ),
            };

            upsert_agent_memory(
                &conn,
                AgentMemoryUpsertInput {
                    id: None,
                    scope_kind: eff_scope_kind,
                    scope_id: eff_scope_id,
                    category: Some(category),
                    memory_key,
                    content,
                    source_agent_id: Some(ctx.agent_id.clone()),
                    confidence,
                    pinned,
                },
            )?
        };

        Ok(ToolOutput::ok(
            format!(
                "Saved agent memory '{}' ({}:{})",
                saved.memory_key,
                saved.scope_kind.as_str(),
                saved.category.as_str()
            ),
            Some(json!({ "memory": saved })),
        ))
    }
}
