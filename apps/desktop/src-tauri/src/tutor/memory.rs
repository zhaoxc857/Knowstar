use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::materials::import::{EMBEDDING_DIM, f32_slice_to_le_bytes};
use crate::db::RESEARCH_LIBRARY_COURSE_ID;
use crate::sidecar::EmbedParams;
use crate::state::AppState;

const MAX_MEMORY_CONTENT_CHARS: usize = 2_000;
const MAX_MEMORY_KEY_CHARS: usize = 160;
const MAX_UNPINNED_MEMORIES_PER_SCOPE: usize = 200;
const MAX_LIST_LIMIT: usize = 100;
const MEMORY_SEMANTIC_MAX_COSINE_DISTANCE: f64 = 0.72;
const MEMORY_NEAR_DUP_JACCARD_THRESHOLD: f64 = 0.82;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMemoryScope {
    #[default]
    Global,
    Course,
    ResearchProject,
}

impl AgentMemoryScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Course => "course",
            Self::ResearchProject => "research_project",
        }
    }

    pub fn from_raw(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "global" => Ok(Self::Global),
            "course" => Ok(Self::Course),
            "research_project" | "researchproject" | "project" => Ok(Self::ResearchProject),
            other => Err(AppError::invalid_input(format!(
                "Invalid agent memory scopeKind '{other}': expected global, course, or research_project"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMemoryCategory {
    Hypothesis,
    DatasetSpec,
    WeaknessProfile,
    #[default]
    Finding,
    Preference,
    Constraint,
}

impl AgentMemoryCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hypothesis => "hypothesis",
            Self::DatasetSpec => "dataset_spec",
            Self::WeaknessProfile => "weakness_profile",
            Self::Finding => "finding",
            Self::Preference => "preference",
            Self::Constraint => "constraint",
        }
    }

    pub fn from_raw(raw: &str) -> AppResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "hypothesis" => Ok(Self::Hypothesis),
            "dataset_spec" | "datasetspec" => Ok(Self::DatasetSpec),
            "weakness_profile" | "weaknessprofile" => Ok(Self::WeaknessProfile),
            "finding" => Ok(Self::Finding),
            "preference" => Ok(Self::Preference),
            "constraint" => Ok(Self::Constraint),
            other => Err(AppError::invalid_input(format!(
                "Invalid agent memory category '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryRecord {
    pub id: String,
    pub scope_kind: AgentMemoryScope,
    pub scope_id: String,
    pub category: AgentMemoryCategory,
    pub memory_key: String,
    pub content: String,
    pub source_agent_id: Option<String>,
    pub confidence: f64,
    pub pinned: bool,
    pub access_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryListFilter {
    #[serde(default)]
    pub scope_kind: Option<String>,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub include_global: Option<bool>,
    #[serde(default)]
    pub pinned_only: Option<bool>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMemoryUpsertInput {
    #[serde(default)]
    pub id: Option<String>,
    pub scope_kind: String,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default, alias = "key")]
    pub memory_key: Option<String>,
    pub content: String,
    #[serde(default)]
    pub source_agent_id: Option<String>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

fn clamp_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    head
}

fn derive_memory_key(category: AgentMemoryCategory, content: &str) -> String {
    let slug: String = content
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ')
        .take(36)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .to_ascii_lowercase();
    let mut hasher = Sha256::new();
    hasher.update(category.as_str().as_bytes());
    hasher.update([0u8]);
    hasher.update(content.as_bytes());
    let digest = hasher.finalize();
    let short_hex = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    if slug.is_empty() {
        format!("{}_{}", category.as_str(), short_hex)
    } else {
        format!("{}_{}_{}", category.as_str(), slug, short_hex)
    }
}

fn map_memory_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentMemoryRecord> {
    let scope_raw: String = row.get(1)?;
    let category_raw: String = row.get(3)?;
    let scope_kind = AgentMemoryScope::from_raw(&scope_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    let category = AgentMemoryCategory::from_raw(&category_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.message,
            )),
        )
    })?;
    let pinned_int: i64 = row.get(8)?;
    Ok(AgentMemoryRecord {
        id: row.get(0)?,
        scope_kind,
        scope_id: row.get(2)?,
        category,
        memory_key: row.get(4)?,
        content: row.get(5)?,
        source_agent_id: row.get(6)?,
        confidence: row.get(7)?,
        pinned: pinned_int != 0,
        access_count: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn is_course_soft_deleted(conn: &Connection, course_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM course WHERE id = ?1 AND deleted_at IS NOT NULL)",
        [course_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn is_course_active(conn: &Connection, course_id: &str) -> bool {
    let cid = course_id.trim();
    !cid.is_empty()
        && cid != RESEARCH_LIBRARY_COURSE_ID
        && conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM course WHERE id = ?1 AND deleted_at IS NULL)",
                [cid],
                |r| r.get(0),
            )
            .unwrap_or(false)
}

fn is_research_project_soft_deleted(conn: &Connection, project_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM research_project WHERE id = ?1 AND deleted_at IS NOT NULL)",
        [project_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn is_research_project_active(conn: &Connection, project_id: &str) -> bool {
    let pid = project_id.trim();
    !pid.is_empty()
        && conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM research_project WHERE id = ?1 AND deleted_at IS NULL)",
                [pid],
                |r| r.get(0),
            )
            .unwrap_or(false)
}

fn resolve_material_active_course_id(conn: &Connection, material_id: &str) -> Option<String> {
    let mid = material_id.trim();
    if mid.is_empty() {
        return None;
    }
    conn.query_row(
        "SELECT m.course_id
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.id = ?1
           AND m.deleted_at IS NULL
           AND c.deleted_at IS NULL",
        [mid],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|c| !c.is_empty() && c != RESEARCH_LIBRARY_COURSE_ID)
}

fn resolve_plan_active_course_id(conn: &Connection, plan_id: &str) -> Option<String> {
    let pid = plan_id.trim();
    if pid.is_empty() {
        return None;
    }
    let row: Option<Option<String>> = conn
        .query_row(
            "SELECT CASE
                      WHEN sp.course_id IS NOT NULL AND c.deleted_at IS NULL THEN sp.course_id
                      ELSE NULL
                    END
             FROM study_plan sp
             LEFT JOIN course c ON c.id = sp.course_id
             WHERE sp.id = ?1
               AND sp.deleted_at IS NULL",
            [pid],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let plan_exists = row.is_some();
    if let Some(Some(cid)) = row
        && !cid.is_empty()
        && cid != RESEARCH_LIBRARY_COURSE_ID
    {
        return Some(cid);
    }
    if !plan_exists {
        return None;
    }
    conn.query_row(
        "SELECT m.course_id
         FROM plan_material pm
         JOIN material m ON m.id = pm.material_id
         JOIN course c ON c.id = m.course_id
         WHERE pm.plan_id = ?1
           AND m.deleted_at IS NULL
           AND c.deleted_at IS NULL
         ORDER BY pm.ord ASC, pm.rowid ASC
         LIMIT 1",
        [pid],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|c| !c.is_empty() && c != RESEARCH_LIBRARY_COURSE_ID)
}

fn resolve_paper_active_project_id(conn: &Connection, paper_id: &str) -> Option<String> {
    paper_project_id(conn, paper_id, None)
}

pub(super) fn paper_project_id(
    conn: &Connection,
    paper_id: &str,
    requested_project: Option<&str>,
) -> Option<String> {
    let pid = paper_id.trim();
    if pid.is_empty() {
        return None;
    }
    // A paper may belong to several projects. A legacy or library session
    // without explicit provenance can only infer an unambiguous association.
    conn.query_row(
        "SELECT MIN(rpp.project_id)
         FROM research_project_paper rpp
         JOIN paper p ON p.id = rpp.paper_id
         JOIN research_project rp ON rp.id = rpp.project_id
         WHERE rpp.paper_id = ?1
           AND p.deleted_at IS NULL
           AND rp.deleted_at IS NULL
           AND (?2 IS NULL OR rpp.project_id = ?2)
         HAVING COUNT(*) = 1",
        params![pid, requested_project],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|s| !s.trim().is_empty())
}

pub fn resolve_memory_scope_for_context(
    conn: &Connection,
    raw_scope_kind: &str,
    raw_scope_id: &str,
) -> (AgentMemoryScope, String) {
    let kind = raw_scope_kind.trim().to_ascii_lowercase();
    let sid = raw_scope_id.trim();
    if sid.is_empty() {
        return (AgentMemoryScope::Global, String::new());
    }
    match kind.as_str() {
        "research_project" | "researchproject" | "project" => {
            if is_research_project_soft_deleted(conn, sid) {
                (AgentMemoryScope::Global, String::new())
            } else {
                (AgentMemoryScope::ResearchProject, sid.to_string())
            }
        }
        "course" => {
            if sid == RESEARCH_LIBRARY_COURSE_ID || is_course_soft_deleted(conn, sid) {
                (AgentMemoryScope::Global, String::new())
            } else {
                (AgentMemoryScope::Course, sid.to_string())
            }
        }
        "material" => match resolve_material_active_course_id(conn, sid) {
            Some(c) => (AgentMemoryScope::Course, c),
            None => (AgentMemoryScope::Global, String::new()),
        },
        "kp" | "knowledge_point" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT kp.course_id
                     FROM knowledge_point kp
                     JOIN course c ON c.id = kp.course_id
                     WHERE kp.id = ?1
                       AND kp.deleted_at IS NULL
                       AND c.deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            match cid {
                Some(c) if !c.is_empty() && c != RESEARCH_LIBRARY_COURSE_ID => {
                    (AgentMemoryScope::Course, c)
                }
                _ => (AgentMemoryScope::Global, String::new()),
            }
        }
        "mistake" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT m.course_id
                     FROM mistake m
                     JOIN course c ON c.id = m.course_id
                     WHERE m.id = ?1
                       AND m.deleted_at IS NULL
                       AND c.deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            match cid {
                Some(c) if !c.is_empty() && c != RESEARCH_LIBRARY_COURSE_ID => {
                    (AgentMemoryScope::Course, c)
                }
                _ => (AgentMemoryScope::Global, String::new()),
            }
        }
        "paper" => match resolve_paper_active_project_id(conn, sid) {
            Some(pid) => (AgentMemoryScope::ResearchProject, pid),
            None => (AgentMemoryScope::Global, String::new()),
        },
        "plan" | "study_plan" => match resolve_plan_active_course_id(conn, sid) {
            Some(cid) => (AgentMemoryScope::Course, cid),
            None => (AgentMemoryScope::Global, String::new()),
        },
        "artifact" => {
            type ArtifactScopeRow = (
                Option<String>,
                Option<String>,
                Option<String>,
                String,
                String,
            );
            let row: Option<ArtifactScopeRow> = conn
                .query_row(
                    "SELECT course_id, material_id, plan_id, stage, metadata_json
                     FROM artifact
                     WHERE id = ?1
                       AND deleted_at IS NULL",
                    [sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .ok()
                .flatten();
            let Some((course_id, material_id, plan_id, stage, metadata_json)) = row else {
                return (AgentMemoryScope::Global, String::new());
            };
            let meta: serde_json::Value =
                serde_json::from_str(&metadata_json).unwrap_or_else(|_| serde_json::json!({}));
            let is_research = stage == "research"
                || course_id.as_deref() == Some(RESEARCH_LIBRARY_COURSE_ID)
                || meta.get("researchProjectId").is_some()
                || meta.get("projectId").is_some()
                || meta.get("paperId").is_some()
                || meta.get("paperIds").is_some();
            if is_research {
                let explicit_proj = ["researchProjectId", "projectId"]
                    .into_iter()
                    .find_map(|key| {
                        meta.get(key)
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    });
                if let Some(rpid) = explicit_proj {
                    return if is_research_project_active(conn, rpid) {
                        (AgentMemoryScope::ResearchProject, rpid.to_string())
                    } else {
                        (AgentMemoryScope::Global, String::new())
                    };
                }
                if let Some(pid) = meta
                    .get("paperId")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && let Some(rpid) = resolve_paper_active_project_id(conn, pid)
                {
                    return (AgentMemoryScope::ResearchProject, rpid);
                }
                if let Some(arr) = meta.get("paperIds").and_then(|v| v.as_array()) {
                    for v in arr {
                        if let Some(pid) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
                            && let Some(rpid) = resolve_paper_active_project_id(conn, pid)
                        {
                            return (AgentMemoryScope::ResearchProject, rpid);
                        }
                    }
                }
            }
            if let Some(cid) = course_id.as_deref().map(str::trim)
                && is_course_active(conn, cid)
            {
                return (AgentMemoryScope::Course, cid.to_string());
            }
            if let Some(mid) = material_id.as_deref()
                && let Some(cid) = resolve_material_active_course_id(conn, mid)
            {
                return (AgentMemoryScope::Course, cid);
            }
            if let Some(pid) = plan_id.as_deref()
                && let Some(cid) = resolve_plan_active_course_id(conn, pid)
            {
                return (AgentMemoryScope::Course, cid);
            }
            (AgentMemoryScope::Global, String::new())
        }
        _ => (AgentMemoryScope::Global, String::new()),
    }
}

pub fn list_agent_memories(
    conn: &Connection,
    filter: Option<AgentMemoryListFilter>,
) -> AppResult<Vec<AgentMemoryRecord>> {
    let f = filter.unwrap_or_default();
    let limit = f
        .limit
        .map(|n| (n as usize).clamp(1, MAX_LIST_LIMIT))
        .unwrap_or(MAX_LIST_LIMIT);

    let mut clauses: Vec<String> = Vec::new();
    let mut binds: Vec<SqlValue> = Vec::new();

    if let Some(raw_scope) = f
        .scope_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let scope = AgentMemoryScope::from_raw(raw_scope)?;
        let scope_id_opt = f
            .scope_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let include_global = f.include_global.unwrap_or(false) && scope != AgentMemoryScope::Global;

        match (scope, scope_id_opt, include_global) {
            (AgentMemoryScope::Global, _, _) => {
                clauses.push("(scope_kind = 'global' AND scope_id = '')".to_string());
            }
            (sc, Some(sid), true) => {
                clauses.push(
                    "((scope_kind = ? AND scope_id = ?) OR (scope_kind = 'global' AND scope_id = ''))"
                        .to_string(),
                );
                binds.push(SqlValue::Text(sc.as_str().to_string()));
                binds.push(SqlValue::Text(sid.to_string()));
            }
            (sc, Some(sid), false) => {
                clauses.push("(scope_kind = ? AND scope_id = ?)".to_string());
                binds.push(SqlValue::Text(sc.as_str().to_string()));
                binds.push(SqlValue::Text(sid.to_string()));
            }
            (sc, None, true) => {
                clauses.push(
                    "(scope_kind = ? OR (scope_kind = 'global' AND scope_id = ''))".to_string(),
                );
                binds.push(SqlValue::Text(sc.as_str().to_string()));
            }
            (sc, None, false) => {
                clauses.push("scope_kind = ?".to_string());
                binds.push(SqlValue::Text(sc.as_str().to_string()));
            }
        }
    }

    if let Some(raw_cat) = f
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let cat = AgentMemoryCategory::from_raw(raw_cat)?;
        clauses.push("category = ?".to_string());
        binds.push(SqlValue::Text(cat.as_str().to_string()));
    }

    if f.pinned_only == Some(true) {
        clauses.push("pinned = 1".to_string());
    }

    if let Some(q) = f.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = q
            .to_ascii_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pat = format!("%{escaped}%");
        clauses.push(
            "(LOWER(memory_key) LIKE ? ESCAPE '\\' OR LOWER(content) LIKE ? ESCAPE '\\')"
                .to_string(),
        );
        binds.push(SqlValue::Text(pat.clone()));
        binds.push(SqlValue::Text(pat));
    }

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };

    binds.push(SqlValue::Integer(limit as i64));

    let sql = format!(
        "SELECT id, scope_kind, scope_id, category, memory_key, content, source_agent_id,
                confidence, pinned, access_count, created_at, updated_at
         FROM agent_memories
         {where_sql}
         ORDER BY pinned DESC, updated_at DESC, id DESC
         LIMIT ?"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(binds), map_memory_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn get_agent_memory_by_id(conn: &Connection, id: &str) -> AppResult<Option<AgentMemoryRecord>> {
    let row = conn
        .query_row(
            "SELECT id, scope_kind, scope_id, category, memory_key, content, source_agent_id,
                    confidence, pinned, access_count, created_at, updated_at
             FROM agent_memories
             WHERE id = ?1",
            [id],
            map_memory_row,
        )
        .optional()?;
    Ok(row)
}

const MEMORY_SQL_BATCH_SIZE: usize = 200;

fn delete_memory_vec_ids(conn: &Connection, ids: &[String]) {
    for batch in ids.chunks(MEMORY_SQL_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!("DELETE FROM memory_vec WHERE memory_id IN ({placeholders})");
        let binds: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let _ = conn.execute(&sql, params_from_iter(binds));
    }
}

fn normalize_memory_key_for_dedup(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn normalize_content_for_dedup(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn content_shingles(compact: &str) -> HashSet<String> {
    let chars: Vec<char> = compact.chars().collect();
    if chars.is_empty() {
        return HashSet::new();
    }
    if chars.len() <= 3 {
        let mut set = HashSet::with_capacity(1);
        set.insert(compact.to_string());
        return set;
    }
    let mut set = HashSet::with_capacity(chars.len());
    for win in chars.windows(3) {
        set.insert(win.iter().collect());
    }
    set
}

fn content_similarity(a: &str, b: &str) -> f64 {
    let ca = normalize_content_for_dedup(a);
    let cb = normalize_content_for_dedup(b);
    if ca.is_empty() || cb.is_empty() {
        return 0.0;
    }
    if ca == cb {
        return 1.0;
    }
    let sa = content_shingles(&ca);
    let sb = content_shingles(&cb);
    let inter = sa.intersection(&sb).count() as f64;
    let union = sa.union(&sb).count() as f64;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn is_near_duplicate_memory(existing: &AgentMemoryRecord, candidate: &AgentMemoryRecord) -> bool {
    if existing.id == candidate.id {
        return true;
    }
    let k1 = normalize_memory_key_for_dedup(&existing.memory_key);
    let k2 = normalize_memory_key_for_dedup(&candidate.memory_key);
    if !k1.is_empty() && k1 == k2 {
        return true;
    }
    content_similarity(&existing.content, &candidate.content) >= MEMORY_NEAR_DUP_JACCARD_THRESHOLD
}

fn prune_excess_unpinned_memories(
    conn: &Connection,
    scope_kind: AgentMemoryScope,
    scope_id: &str,
) -> AppResult<()> {
    let pruned_ids: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM agent_memories
             WHERE scope_kind = ?1
               AND scope_id = ?2
               AND pinned = 0
               AND id NOT IN (
                   SELECT id FROM agent_memories
                   WHERE scope_kind = ?1 AND scope_id = ?2 AND pinned = 0
                   ORDER BY updated_at DESC, id DESC
                   LIMIT ?3
               )",
        )?;
        let rows = stmt.query_map(
            params![
                scope_kind.as_str(),
                scope_id,
                MAX_UNPINNED_MEMORIES_PER_SCOPE as i64
            ],
            |r| r.get::<_, String>(0),
        )?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if pruned_ids.is_empty() {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM agent_memories
         WHERE scope_kind = ?1
           AND scope_id = ?2
           AND pinned = 0
           AND id NOT IN (
               SELECT id FROM agent_memories
               WHERE scope_kind = ?1 AND scope_id = ?2 AND pinned = 0
               ORDER BY updated_at DESC, id DESC
               LIMIT ?3
           )",
        params![
            scope_kind.as_str(),
            scope_id,
            MAX_UNPINNED_MEMORIES_PER_SCOPE as i64
        ],
    )?;
    delete_memory_vec_ids(conn, &pruned_ids);
    Ok(())
}

pub fn upsert_agent_memory(
    conn: &Connection,
    input: AgentMemoryUpsertInput,
) -> AppResult<AgentMemoryRecord> {
    let scope_kind = AgentMemoryScope::from_raw(&input.scope_kind)?;
    let scope_id = match scope_kind {
        AgentMemoryScope::Global => String::new(),
        AgentMemoryScope::Course | AgentMemoryScope::ResearchProject => input
            .scope_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::invalid_input(format!(
                    "scopeId is required when scopeKind is '{}'",
                    scope_kind.as_str()
                ))
            })?
            .to_string(),
    };

    let category = match input
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => AgentMemoryCategory::from_raw(raw)?,
        None => AgentMemoryCategory::Finding,
    };

    let trimmed_content = input.content.trim();
    if trimmed_content.is_empty() {
        return Err(AppError::invalid_input(
            "Agent memory content cannot be empty",
        ));
    }
    let content = clamp_chars(trimmed_content, MAX_MEMORY_CONTENT_CHARS);

    let explicit_key = input
        .memory_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|k| clamp_chars(k, MAX_MEMORY_KEY_CHARS));

    let mut memory_key = explicit_key
        .clone()
        .unwrap_or_else(|| derive_memory_key(category, &content));

    // When key is auto-derived on a new insert, collapse near-duplicate content in the same
    // (scope_kind, scope_id, category) onto the existing key to avoid memory drift.
    if input.id.as_deref().map(str::trim).unwrap_or("").is_empty() && explicit_key.is_none() {
        let mut stmt = conn.prepare(
            "SELECT memory_key, content FROM agent_memories
             WHERE scope_kind = ?1 AND scope_id = ?2 AND category = ?3
             ORDER BY updated_at DESC LIMIT 32",
        )?;
        let rows = stmt.query_map(params![scope_kind.as_str(), &scope_id, category.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows.flatten() {
            if content_similarity(&row.1, &content) >= 0.90 {
                memory_key = row.0;
                break;
            }
        }
    }

    let confidence = input
        .confidence
        .filter(|v| v.is_finite())
        .unwrap_or(0.85)
        .clamp(0.0, 1.0);

    let source_agent_id = input
        .source_agent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let now = now_millis();

    conn.execute_batch("SAVEPOINT sp_upsert_agent_memory;")?;
    let tx_res: AppResult<AgentMemoryRecord> = (|| {
        if let Some(existing_id) = input.id.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Some(existing) = get_agent_memory_by_id(conn, existing_id)?
        {
            let pinned_val = i64::from(input.pinned.unwrap_or(existing.pinned));
            if existing.scope_kind != scope_kind
                || existing.scope_id != scope_id
                || existing.category != category
                || existing.memory_key != memory_key
                || existing.content != content
            {
                conn.execute("DELETE FROM memory_vec WHERE memory_id = ?1", [existing_id])?;
            }
            let eff_source = source_agent_id.clone().or(existing.source_agent_id);
            // Remove any conflicting row with the same (scope_kind, scope_id, memory_key) if id differs
            let conflicting_ids: Vec<String> = {
                let mut stmt = conn.prepare(
                    "SELECT id FROM agent_memories
                     WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3 AND id != ?4",
                )?;
                let rows = stmt.query_map(
                    params![scope_kind.as_str(), &scope_id, &memory_key, existing_id],
                    |r| r.get::<_, String>(0),
                )?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            conn.execute(
                "DELETE FROM agent_memories
                 WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3 AND id != ?4",
                params![scope_kind.as_str(), &scope_id, &memory_key, existing_id],
            )?;
            delete_memory_vec_ids(conn, &conflicting_ids);
            conn.execute(
                "UPDATE agent_memories
                 SET scope_kind = ?1,
                     scope_id = ?2,
                     category = ?3,
                     memory_key = ?4,
                     content = ?5,
                     source_agent_id = ?6,
                     confidence = ?7,
                     pinned = ?8,
                     updated_at = ?9
                 WHERE id = ?10",
                params![
                    scope_kind.as_str(),
                    &scope_id,
                    category.as_str(),
                    &memory_key,
                    &content,
                    &eff_source,
                    confidence,
                    pinned_val,
                    now,
                    existing_id,
                ],
            )?;
            prune_excess_unpinned_memories(conn, scope_kind, &scope_id)?;
            return get_agent_memory_by_id(conn, existing_id)?
                .ok_or_else(|| AppError::db("Updated agent_memory row disappeared"));
        }

        let existing_pinned_and_source: Option<(i64, Option<String>)> = conn
            .query_row(
                "SELECT pinned, source_agent_id FROM agent_memories
                 WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3",
                params![scope_kind.as_str(), &scope_id, &memory_key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let pinned_int = match input.pinned {
            Some(p) => i64::from(p),
            None => existing_pinned_and_source
                .as_ref()
                .map(|(p, _)| *p)
                .unwrap_or(0),
        };
        let new_id = Uuid::now_v7().to_string();
        if existing_pinned_and_source.is_some() {
            conn.execute(
                "DELETE FROM memory_vec WHERE memory_id IN (
                    SELECT id FROM agent_memories
                    WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3
                      AND (category != ?4 OR content != ?5)
                )",
                params![scope_kind.as_str(), &scope_id, &memory_key, category.as_str(), &content],
            )?;
        }
        let eff_source =
            source_agent_id.or_else(|| existing_pinned_and_source.and_then(|(_, src)| src));
        conn.execute(
            "INSERT INTO agent_memories (
                id, scope_kind, scope_id, category, memory_key, content,
                source_agent_id, confidence, pinned, access_count, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?10)
             ON CONFLICT(scope_kind, scope_id, memory_key) DO UPDATE SET
                category = excluded.category,
                content = excluded.content,
                source_agent_id = COALESCE(excluded.source_agent_id, agent_memories.source_agent_id),
                confidence = excluded.confidence,
                pinned = excluded.pinned,
                updated_at = excluded.updated_at",
            params![
                &new_id,
                scope_kind.as_str(),
                &scope_id,
                category.as_str(),
                &memory_key,
                &content,
                &eff_source,
                confidence,
                pinned_int,
                now,
            ],
        )?;

        prune_excess_unpinned_memories(conn, scope_kind, &scope_id)?;

        conn.query_row(
            "SELECT id, scope_kind, scope_id, category, memory_key, content, source_agent_id,
                    confidence, pinned, access_count, created_at, updated_at
             FROM agent_memories
             WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3",
            params![scope_kind.as_str(), &scope_id, &memory_key],
            map_memory_row,
        )
        .map_err(Into::into)
    })();

    match tx_res {
        Ok(record) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_upsert_agent_memory;")?;
            Ok(record)
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT sp_upsert_agent_memory; RELEASE SAVEPOINT sp_upsert_agent_memory;",
            );
            Err(err)
        }
    }
}

pub fn delete_agent_memory(conn: &Connection, id: &str) -> AppResult<bool> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Memory id cannot be empty"));
    }
    let deleted = conn.execute("DELETE FROM agent_memories WHERE id = ?1", [trimmed])?;
    if deleted > 0 {
        delete_memory_vec_ids(conn, &[trimmed.to_string()]);
    }
    Ok(deleted > 0)
}

pub fn clear_agent_memories(
    conn: &Connection,
    raw_scope_kind: &str,
    raw_scope_id: Option<&str>,
    keep_pinned: bool,
) -> AppResult<usize> {
    let scope = AgentMemoryScope::from_raw(raw_scope_kind)?;
    let scope_id = match scope {
        AgentMemoryScope::Global => String::new(),
        AgentMemoryScope::Course | AgentMemoryScope::ResearchProject => raw_scope_id
            .map(str::trim)
            .unwrap_or("")
            .to_string(),
    };

    let (select_sql, delete_sql, binds): (&str, &str, Vec<SqlValue>) =
        if scope != AgentMemoryScope::Global && scope_id.is_empty() {
            if keep_pinned {
                (
                    "SELECT id FROM agent_memories WHERE scope_kind = ?1 AND pinned = 0",
                    "DELETE FROM agent_memories WHERE scope_kind = ?1 AND pinned = 0",
                    vec![SqlValue::Text(scope.as_str().to_string())],
                )
            } else {
                (
                    "SELECT id FROM agent_memories WHERE scope_kind = ?1",
                    "DELETE FROM agent_memories WHERE scope_kind = ?1",
                    vec![SqlValue::Text(scope.as_str().to_string())],
                )
            }
        } else if keep_pinned {
            (
                "SELECT id FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2 AND pinned = 0",
                "DELETE FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2 AND pinned = 0",
                vec![
                    SqlValue::Text(scope.as_str().to_string()),
                    SqlValue::Text(scope_id.clone()),
                ],
            )
        } else {
            (
                "SELECT id FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2",
                "DELETE FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2",
                vec![
                    SqlValue::Text(scope.as_str().to_string()),
                    SqlValue::Text(scope_id.clone()),
                ],
            )
        };

    let ids_to_delete: Vec<String> = {
        let mut stmt = conn.prepare(select_sql)?;
        let rows = stmt.query_map(params_from_iter(binds.iter().cloned()), |r| {
            r.get::<_, String>(0)
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let deleted = conn.execute(delete_sql, params_from_iter(binds))?;
    if !ids_to_delete.is_empty() {
        delete_memory_vec_ids(conn, &ids_to_delete);
    }
    Ok(deleted)
}

pub fn upsert_memory_embedding(
    conn: &Connection,
    record: &AgentMemoryRecord,
    embedding: &[f32],
) -> AppResult<()> {
    if embedding.len() != EMBEDDING_DIM {
        return Err(AppError::invalid_input(format!(
            "Memory embedding dim {} != expected {}",
            embedding.len(),
            EMBEDDING_DIM
        )));
    }
    let emb_bytes = f32_slice_to_le_bytes(embedding);
    conn.execute_batch("SAVEPOINT sp_upsert_memory_vec;")?;
    let res: AppResult<()> = (|| {
        // The embedding may have been in flight during an edit, a move or a deletion.
        // Compare its actual source as well as the timestamp (two edits may share a millisecond).
        let current = get_agent_memory_by_id(conn, &record.id)?;
        if !current.is_some_and(|latest| {
            latest.updated_at == record.updated_at
                && latest.scope_kind == record.scope_kind
                && latest.scope_id == record.scope_id
                && latest.category == record.category
                && latest.memory_key == record.memory_key
                && latest.content == record.content
        }) {
            return Err(AppError::invalid_input("Memory changed while embedding"));
        }
        conn.execute("DELETE FROM memory_vec WHERE memory_id = ?1", [&record.id])?;
        conn.execute(
            "INSERT INTO memory_vec (memory_id, scope_kind, scope_id, embedding)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                &record.id,
                record.scope_kind.as_str(),
                &record.scope_id,
                &emb_bytes,
            ],
        )?;
        Ok(())
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_upsert_memory_vec;")?;
            Ok(())
        }
        Err(err) => {
            let _ = conn.execute_batch(
                "ROLLBACK TO SAVEPOINT sp_upsert_memory_vec; RELEASE SAVEPOINT sp_upsert_memory_vec;",
            );
            Err(err)
        }
    }
}

pub async fn sync_memory_embedding_best_effort(
    state: &Arc<AppState>,
    record: &AgentMemoryRecord,
) -> bool {
    let embed_text = embedding_text(record);
    let resp = match state
        .sidecar
        .embed(EmbedParams {
            texts: vec![embed_text],
            batch_size: Some(1),
        })
        .await
    {
        Ok(r) => r,
        Err(err) => {
            log::debug!(
                "Skipping memory_vec sync for '{}' (sidecar embed unavailable: {})",
                record.id,
                err.message
            );
            return false;
        }
    };
    let Some(vec) = resp
        .embeddings
        .into_iter()
        .next()
        .filter(|v| v.len() == EMBEDDING_DIM)
    else {
        return false;
    };
    let Ok(conn) = state.db_write() else {
        return false;
    };
    upsert_memory_embedding(&conn, record, &vec).is_ok()
}

pub async fn upsert_agent_memory_with_vec(
    state: &Arc<AppState>,
    input: AgentMemoryUpsertInput,
) -> AppResult<AgentMemoryRecord> {
    let saved = {
        let conn = state.db_write()?;
        upsert_agent_memory(&conn, input)?
    };
    let _ = sync_memory_embedding_best_effort(state, &saved).await;
    Ok(saved)
}

pub fn touch_memory_access_counts(conn: &Connection, ids: &[String]) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    for batch in ids.chunks(MEMORY_SQL_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "UPDATE agent_memories SET access_count = access_count + 1 WHERE id IN ({placeholders})"
        );
        let binds: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        conn.execute(&sql, params_from_iter(binds))?;
    }
    Ok(())
}

/// Pure read-only memory selector and prompt formatter (safe on `state.db_read()`).
/// Returns `(formatted_lines, used_memory_ids)` so callers can touch access counts
/// conditionally on a writer connection outside the read-only guard.
pub fn select_memories_for_prompt(
    conn: &Connection,
    raw_scope_kind: &str,
    raw_scope_id: &str,
    max_chars: usize,
) -> AppResult<(String, Vec<String>)> {
    if max_chars == 0 {
        return Ok((String::new(), Vec::new()));
    }
    let (resolved_scope, resolved_id) =
        resolve_memory_scope_for_context(conn, raw_scope_kind, raw_scope_id);

    let records = list_agent_memories(
        conn,
        Some(AgentMemoryListFilter {
            scope_kind: Some(resolved_scope.as_str().to_string()),
            scope_id: if resolved_scope == AgentMemoryScope::Global {
                None
            } else {
                Some(resolved_id)
            },
            include_global: Some(true),
            limit: Some(24),
            ..Default::default()
        }),
    )?;

    if records.is_empty() {
        return Ok((String::new(), Vec::new()));
    }

    Ok(format_selected_memories_lines(&records, max_chars))
}

pub fn format_memories_for_prompt(
    conn: &Connection,
    raw_scope_kind: &str,
    raw_scope_id: &str,
    max_chars: usize,
) -> AppResult<String> {
    let (formatted, used_ids) =
        select_memories_for_prompt(conn, raw_scope_kind, raw_scope_id, max_chars)?;
    if !used_ids.is_empty() {
        let _ = touch_memory_access_counts(conn, &used_ids);
    }
    Ok(formatted)
}

fn format_selected_memories_lines(
    records: &[AgentMemoryRecord],
    max_chars: usize,
) -> (String, Vec<String>) {
    let mut lines = Vec::new();
    let mut used_ids = Vec::new();
    let mut total_chars = 0usize;

    for rec in records {
        let pin_tag = if rec.pinned { " [PINNED]" } else { "" };
        let line = format!(
            "- [{}:{}{}] ({}) {}",
            rec.scope_kind.as_str(),
            rec.category.as_str(),
            pin_tag,
            rec.memory_key,
            rec.content.replace('\n', " ")
        );
        let line_chars = line.chars().count() + 1;
        if total_chars + line_chars > max_chars && !lines.is_empty() {
            break;
        }
        if total_chars + line_chars > max_chars {
            lines.push(clamp_chars(&line, max_chars));
            used_ids.push(rec.id.clone());
            break;
        }
        total_chars += line_chars;
        lines.push(line);
        used_ids.push(rec.id.clone());
    }

    (lines.join("\n"), used_ids)
}

fn embedding_text(record: &AgentMemoryRecord) -> String {
    format!(
        "[{}] {}: {}",
        record.category.as_str(),
        record.memory_key,
        record.content
    )
}

fn missing_memory_embeddings(
    conn: &Connection,
    scope: AgentMemoryScope,
    scope_id: &str,
) -> AppResult<Vec<AgentMemoryRecord>> {
    // Repair old and temporarily offline records in bounded batches without
    // blocking startup or sending another scope's notes to the embedding model.
    let mut stmt = conn.prepare(
        "SELECT id, scope_kind, scope_id, category, memory_key, content, source_agent_id,
                confidence, pinned, access_count, created_at, updated_at
         FROM agent_memories m
         WHERE ((scope_kind = ?1 AND scope_id = ?2) OR (scope_kind = 'global' AND scope_id = ''))
           AND NOT EXISTS (
               SELECT 1 FROM memory_vec v WHERE v.memory_id = m.id
                 AND v.scope_kind = m.scope_kind AND v.scope_id = m.scope_id
           )
         ORDER BY updated_at DESC, id LIMIT 8",
    )?;
    let rows = stmt.query_map(params![scope.as_str(), scope_id], map_memory_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn search_memory_vec_scope(
    conn: &Connection,
    query_emb: &[f32],
    scope: AgentMemoryScope,
    scope_id: &str,
    k: usize,
) -> AppResult<Vec<(String, f64)>> {
    if k == 0 {
        return Ok(Vec::new());
    }
    let emb_bytes = f32_slice_to_le_bytes(query_emb);
    let mut stmt = conn.prepare(
        "SELECT memory_id, distance
         FROM memory_vec
         WHERE embedding MATCH ?1
           AND k = ?2
           AND scope_kind = ?3
           AND scope_id = ?4
         ORDER BY distance ASC",
    )?;
    let rows = stmt.query_map(
        params![&emb_bytes, k as i64, scope.as_str(), scope_id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
    )?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn hydrate_memories_by_ids(
    conn: &Connection,
    ids: &[String],
    scope: AgentMemoryScope,
    scope_id: &str,
) -> AppResult<HashMap<String, AgentMemoryRecord>> {
    let mut map = HashMap::new();
    if ids.is_empty() {
        return Ok(map);
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let sql = format!(
        "SELECT id, scope_kind, scope_id, category, memory_key, content, source_agent_id,
                confidence, pinned, access_count, created_at, updated_at
         FROM agent_memories
         WHERE id IN ({placeholders})
           AND ((scope_kind = ? AND scope_id = ?) OR (scope_kind = 'global' AND scope_id = ''))"
    );
    let mut binds: Vec<SqlValue> = ids.iter().cloned().map(SqlValue::Text).collect();
    binds.push(SqlValue::Text(scope.as_str().to_string()));
    binds.push(SqlValue::Text(scope_id.to_string()));
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(binds), map_memory_row)?;
    for row in rows {
        let rec = row?;
        map.insert(rec.id.clone(), rec);
    }
    Ok(map)
}

/// Recalls the highest-signal memories for an agent turn by combining:
/// 1. Pinned memories (scope-specific prioritized before global)
/// 2. Semantic cosine-similarity hits from `memory_vec` for `query_text` (when sidecar embed is ready)
/// 3. Recent fallback memories for the scope + global
///
/// Applies near-duplicate key/content conflict deduplication before formatting.
pub async fn recall_relevant_memories(
    state: &Arc<AppState>,
    raw_scope_kind: &str,
    raw_scope_id: &str,
    query_text: &str,
    max_chars: usize,
) -> AppResult<String> {
    if max_chars == 0 {
        return Ok(String::new());
    }

    let (resolved_scope, resolved_id, pinned_records, recent_records, missing) = {
        let conn = state.db_read()?;
        let (scope, sid) = resolve_memory_scope_for_context(&conn, raw_scope_kind, raw_scope_id);
        let scope_id_opt = if scope == AgentMemoryScope::Global {
            None
        } else {
            Some(sid.clone())
        };
        let pinned = list_agent_memories(
            &conn,
            Some(AgentMemoryListFilter {
                scope_kind: Some(scope.as_str().to_string()),
                scope_id: scope_id_opt.clone(),
                include_global: Some(true),
                pinned_only: Some(true),
                limit: Some(24),
                ..Default::default()
            }),
        )?;
        let recent = list_agent_memories(
            &conn,
            Some(AgentMemoryListFilter {
                scope_kind: Some(scope.as_str().to_string()),
                scope_id: scope_id_opt,
                include_global: Some(true),
                limit: Some(32),
                ..Default::default()
            }),
        )?;
        let missing = missing_memory_embeddings(&conn, scope, &sid).unwrap_or_default();
        (scope, sid, pinned, recent, missing)
    };

    if pinned_records.is_empty() && recent_records.is_empty() {
        return Ok(String::new());
    }

    let mut semantic_records: Vec<AgentMemoryRecord> = Vec::new();
    let trimmed_query = query_text.trim();
    if !trimmed_query.is_empty() {
        let mut texts = vec![clamp_chars(trimmed_query, 512)];
        texts.extend(missing.iter().map(embedding_text));
        if let Ok(resp) = state
            .sidecar
            .embed(EmbedParams {
                batch_size: Some(texts.len()),
                texts,
            })
            .await
            && let Some(query_emb) = resp
                .embeddings
                .first()
                .filter(|v| v.len() == EMBEDDING_DIM)
        {
            if !missing.is_empty()
                && resp.embeddings.len() == missing.len() + 1
                && let Ok(conn) = state.db_write()
            {
                for (record, vector) in missing.iter().zip(&resp.embeddings[1..]) {
                    let _ = upsert_memory_embedding(&conn, record, vector);
                }
            }
            let conn = state.db_read()?;
            let mut scored_hits: Vec<(String, f64)> = Vec::new();
            if let Ok(scoped_hits) =
                search_memory_vec_scope(&conn, query_emb, resolved_scope, &resolved_id, 16)
            {
                for (mid, dist) in scoped_hits {
                    if dist <= MEMORY_SEMANTIC_MAX_COSINE_DISTANCE {
                        // Slight preference for scope-specific memory over global on near ties
                        let adjusted = if resolved_scope == AgentMemoryScope::Global {
                            dist
                        } else {
                            (dist - 0.02).max(0.0)
                        };
                        scored_hits.push((mid, adjusted));
                    }
                }
            }
            if resolved_scope != AgentMemoryScope::Global
                && let Ok(global_hits) =
                    search_memory_vec_scope(&conn, query_emb, AgentMemoryScope::Global, "", 8)
            {
                for (mid, dist) in global_hits {
                    if dist <= MEMORY_SEMANTIC_MAX_COSINE_DISTANCE {
                        scored_hits.push((mid, dist));
                    }
                }
            }
            scored_hits.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            let ids: Vec<String> = scored_hits.iter().map(|(id, _)| id.clone()).collect();
            if let Ok(mut hydrated) = hydrate_memories_by_ids(&conn, &ids, resolved_scope, &resolved_id) {
                for (mid, _) in scored_hits {
                    if let Some(rec) = hydrated.remove(&mid) {
                        semantic_records.push(rec);
                    }
                }
            }
        }
    }

    // Prioritize scope-specific before global within pinned & recent buckets
    let sort_scope_first = |items: &mut Vec<AgentMemoryRecord>| {
        items.sort_by(|a, b| {
            let a_is_scoped = a.scope_kind != AgentMemoryScope::Global;
            let b_is_scoped = b.scope_kind != AgentMemoryScope::Global;
            b_is_scoped
                .cmp(&a_is_scoped)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| b.id.cmp(&a.id))
        });
    };
    let mut pinned_sorted = pinned_records;
    let mut recent_sorted = recent_records;
    sort_scope_first(&mut pinned_sorted);
    sort_scope_first(&mut recent_sorted);

    // Combine: Pinned -> Semantic Hits -> Recent Fallback with conflict/near-duplicate dedup
    let mut selected: Vec<AgentMemoryRecord> = Vec::with_capacity(24);
    for rec in pinned_sorted
        .into_iter()
        .chain(semantic_records)
        .chain(recent_sorted)
    {
        if selected.len() >= 24 {
            break;
        }
        if selected
            .iter()
            .any(|existing| is_near_duplicate_memory(existing, &rec))
        {
            continue;
        }
        selected.push(rec);
    }

    if selected.is_empty() {
        return Ok(String::new());
    }

    let (formatted, used_ids) = format_selected_memories_lines(&selected, max_chars);
    if !used_ids.is_empty()
        && let Ok(conn) = state.db_write()
    {
        let _ = touch_memory_access_counts(&conn, &used_ids);
    }
    Ok(formatted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;

    #[test]
    fn moving_or_rewriting_memory_invalidates_vectors_and_rejects_late_results() {
        let conn = open_memory().unwrap();
        let input = |id, scope: &str, text: &str| AgentMemoryUpsertInput {
            id,
            scope_kind: "research_project".into(),
            scope_id: Some(scope.into()),
            category: None,
            memory_key: Some("active_result".into()),
            content: text.into(),
            source_agent_id: None,
            confidence: None,
            pinned: None,
        };
        let record = upsert_agent_memory(&conn, input(None, "a", "old")).unwrap();
        let vec = vec![1.0; EMBEDDING_DIM];
        let scope = AgentMemoryScope::ResearchProject;
        let missing = |sid| missing_memory_embeddings(&conn, scope, sid).unwrap();
        assert_eq!(missing("a").len(), 1);
        upsert_memory_embedding(&conn, &record, &vec).unwrap();
        assert!(missing("a").is_empty());
        let moved = upsert_agent_memory(&conn, input(Some(record.id.clone()), "b", "new")).unwrap();
        let ids = [record.id.clone()];
        assert!(search_memory_vec_scope(&conn, &vec, scope, "a", 1).unwrap().is_empty());
        // A stale hit from an old database must not load another project's current content.
        assert!(hydrate_memories_by_ids(&conn, &ids, scope, "a").unwrap().is_empty());
        assert_eq!(hydrate_memories_by_ids(&conn, &ids, scope, "b").unwrap().len(), 1);
        assert_eq!(missing("b").len(), 1);
        upsert_memory_embedding(&conn, &moved, &vec).unwrap();
        assert!(upsert_memory_embedding(&conn, &record, &vec).is_err());
        assert!(missing("b").is_empty());
        let rewritten = upsert_agent_memory(&conn, input(None, "b", "rewritten")).unwrap();
        assert_eq!(missing("b").len(), 1);
        assert!(upsert_memory_embedding(&conn, &moved, &vec).is_err());
        delete_agent_memory(&conn, &record.id).unwrap();
        assert!(upsert_memory_embedding(&conn, &rewritten, &vec).is_err());
    }

    #[test]
    fn agent_memories_crud_scope_normalization_pruning_and_prompt_formatting() {
        let conn = open_memory().unwrap();

        // Global scope normalizes non-empty scope_id to ""
        let g1 = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "global".to_string(),
                scope_id: Some("ignored".to_string()),
                category: Some("preference".to_string()),
                memory_key: Some("math_notation".to_string()),
                content: "Prefer tensor Einstein summation notation.".to_string(),
                source_agent_id: Some("socratic-coach".to_string()),
                confidence: Some(0.95),
                pinned: Some(true),
            },
        )
        .unwrap();
        assert_eq!(g1.scope_kind, AgentMemoryScope::Global);
        assert_eq!(g1.scope_id, "");
        assert!(g1.pinned);

        // Project memory upsert + conflict update on (scope_kind, scope_id, memory_key)
        let p1 = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "research_project".to_string(),
                scope_id: Some("rp-1".to_string()),
                category: Some("hypothesis".to_string()),
                memory_key: Some("h1_sparse_kv".to_string()),
                content: "Block-sparse KV retention preserves >99% long-context recall.".to_string(),
                source_agent_id: Some("research-design-advisor".to_string()),
                confidence: Some(0.8),
                pinned: Some(false),
            },
        )
        .unwrap();

        let p1_updated = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "research_project".to_string(),
                scope_id: Some("rp-1".to_string()),
                category: Some("hypothesis".to_string()),
                memory_key: Some("h1_sparse_kv".to_string()),
                content: "Refined H1: Block-sparse KV retention at 25% budget.".to_string(),
                source_agent_id: None,
                confidence: Some(0.9),
                pinned: None,
            },
        )
        .unwrap();
        assert_eq!(p1.id, p1_updated.id);
        assert!(p1_updated.content.contains("Refined H1"));
        assert_eq!(
            p1_updated.source_agent_id.as_deref(),
            Some("research-design-advisor")
        );

        // Prompt formatter includes global + scoped and increments access_count
        let prompt_block =
            format_memories_for_prompt(&conn, "research_project", "rp-1", 4000).unwrap();
        assert!(prompt_block.contains("math_notation"));
        assert!(prompt_block.contains("h1_sparse_kv"));

        let listed = list_agent_memories(
            &conn,
            Some(AgentMemoryListFilter {
                scope_kind: Some("research_project".to_string()),
                scope_id: Some("rp-1".to_string()),
                include_global: Some(true),
                ..Default::default()
            }),
        )
        .unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|m| m.access_count == 1));

        // Clear unpinned keeps pinned; delete removes by id
        let cleared = clear_agent_memories(&conn, "research_project", Some("rp-1"), true).unwrap();
        assert_eq!(cleared, 1);
        let cleared_global = clear_agent_memories(&conn, "global", None, true).unwrap();
        assert_eq!(cleared_global, 0);
        assert!(delete_agent_memory(&conn, &g1.id).unwrap());
    }

    #[test]
    fn resolve_memory_scope_maps_paper_plan_artifact_and_filters_soft_deleted_entities() {
        let conn = open_memory().unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO course (id, title, created_at, updated_at, deleted_at)
             VALUES ('c_active', 'Linear Algebra', ?1, ?1, NULL),
                    ('c_deleted', 'Archived Course', ?1, ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at, deleted_at)
             VALUES ('m_active', 'c_active', 'pdf', 'LA.pdf', 'la.pdf', 'sha1', 'ready', ?1, ?1, NULL),
                    ('m_in_del_course', 'c_deleted', 'pdf', 'Old.pdf', 'old.pdf', 'sha2', 'ready', ?1, ?1, NULL)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO study_plan (id, title, course_id, created_at, updated_at, deleted_at)
             VALUES ('plan_direct', 'Direct Plan', 'c_active', ?1, ?1, NULL),
                    ('plan_via_mat', 'Via Material Plan', NULL, ?1, ?1, NULL),
                    ('plan_del_course', 'Deleted Course Plan', 'c_deleted', ?1, ?1, NULL)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO plan_material (plan_id, material_id, ord)
             VALUES ('plan_via_mat', 'm_active', 0)",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at, deleted_at)
             VALUES ('rp_active', 'Active Project', 'active', ?1, ?1, NULL),
                    ('rp_deleted', 'Deleted Project', 'archived', ?1, ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO paper (id, title, authors_json, tags_json, read_status, created_at, updated_at, deleted_at)
             VALUES ('paper_1', 'Sparse Attention', '[]', '[]', 'unread', ?1, ?1, NULL)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
             VALUES ('rp_deleted', 'paper_1', 'core', ?1),
                    ('rp_active', 'paper_1', 'baseline', ?1)",
            params![now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, plan_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at, deleted_at)
             VALUES ('art_course', NULL, NULL, 'plan_via_mat', 'study-guide', 'review', 'guide', 'Guide', 'body', 'en-US', '{}', ?1, ?1, NULL),
                    ('art_research', NULL, NULL, NULL, 'lit-review', 'research', 'report', 'Lit', 'body', 'en-US', '{\"paperId\":\"paper_1\"}', ?1, ?1, NULL)",
            params![now],
        )
        .unwrap();

        assert_eq!(
            resolve_memory_scope_for_context(&conn, "course", "c_active"),
            (AgentMemoryScope::Course, "c_active".to_string())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "course", "c_deleted"),
            (AgentMemoryScope::Global, String::new())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "material", "m_in_del_course"),
            (AgentMemoryScope::Global, String::new())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "plan", "plan_direct"),
            (AgentMemoryScope::Course, "c_active".to_string())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "plan", "plan_via_mat"),
            (AgentMemoryScope::Course, "c_active".to_string())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "plan", "plan_del_course"),
            (AgentMemoryScope::Global, String::new())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "research_project", "rp_deleted"),
            (AgentMemoryScope::Global, String::new())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "paper", "paper_1"),
            (AgentMemoryScope::ResearchProject, "rp_active".to_string())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "artifact", "art_course"),
            (AgentMemoryScope::Course, "c_active".to_string())
        );
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "artifact", "art_research"),
            (AgentMemoryScope::ResearchProject, "rp_active".to_string())
        );

        // Sharing a paper never licenses picking the project with the highest role.
        conn.execute(
            "INSERT INTO research_project (id, title, status, created_at, updated_at)
             VALUES ('rp_second', 'Other Project', 'active', ?1, ?1)",
            [now],
        ).unwrap();
        conn.execute(
            "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
             VALUES ('rp_second', 'paper_1', 'core', ?1)",
            [now],
        ).unwrap();
        assert_eq!(
            resolve_memory_scope_for_context(&conn, "paper", "paper_1"),
            (AgentMemoryScope::Global, String::new())
        );
        for id in ["rp_active", "rp_second"] {
            assert_eq!(paper_project_id(&conn, "paper_1", Some(id)).as_deref(), Some(id));
        }
        assert_eq!(paper_project_id(&conn, "paper_1", Some("rp_deleted")), None);

        // Transactional id-rename conflict replacement in upsert_agent_memory
        let m1 = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "course".to_string(),
                scope_id: Some("c_active".to_string()),
                category: Some("finding".to_string()),
                memory_key: Some("k_target".to_string()),
                content: "Old conflicting entry".to_string(),
                source_agent_id: None,
                confidence: Some(0.6),
                pinned: Some(false),
            },
        )
        .unwrap();
        let m2 = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "course".to_string(),
                scope_id: Some("c_active".to_string()),
                category: Some("finding".to_string()),
                memory_key: Some("k_other".to_string()),
                content: "Entry to rename onto k_target".to_string(),
                source_agent_id: None,
                confidence: Some(0.9),
                pinned: Some(true),
            },
        )
        .unwrap();
        let merged = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: Some(m2.id.clone()),
                scope_kind: "course".to_string(),
                scope_id: Some("c_active".to_string()),
                category: Some("finding".to_string()),
                memory_key: Some("k_target".to_string()),
                content: "Merged onto k_target atomically".to_string(),
                source_agent_id: None,
                confidence: Some(0.95),
                pinned: None,
            },
        )
        .unwrap();
        assert_eq!(merged.id, m2.id);
        assert!(get_agent_memory_by_id(&conn, &m1.id).unwrap().is_none());
    }

    #[tokio::test]
    async fn semantic_memory_recall_combines_pinned_vec_hits_dedup_and_cleans_memory_vec() {
        use std::sync::Mutex;
        use futures_util::future::BoxFuture;
        use tempfile::tempdir;
        use tokio_util::sync::CancellationToken;

        use crate::llm::gateway::LlmGateway;
        use crate::secrets::MemoryStore;
        use crate::sidecar::{
            DocTree, EmbedResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
        };

        struct MemoryEmbedSidecar {
            fail: bool,
        }

        fn mem_vec(text: &str) -> Vec<f32> {
            let mut v = vec![0.0_f32; EMBEDDING_DIM];
            let lower = text.to_lowercase();
            if lower.contains("kalman") || lower.contains("state estimation") {
                v[0] = 1.0;
            } else if lower.contains("fourier") || lower.contains("fft") {
                v[1] = 1.0;
            } else {
                v[2] = 1.0;
            }
            v
        }

        impl SidecarClient for MemoryEmbedSidecar {
            fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
                Box::pin(async { Ok(SidecarInfo::default()) })
            }
            fn parse(
                &self,
                _params: ParseParams,
                _progress_tx: Option<tokio::sync::mpsc::UnboundedSender<SidecarProgress>>,
            ) -> BoxFuture<'_, AppResult<DocTree>> {
                unreachable!()
            }
            fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
                let fail = self.fail;
                Box::pin(async move {
                    if fail {
                        return Err(AppError::embed_failed("sidecar offline"));
                    }
                    Ok(EmbedResponse {
                        embeddings: params.texts.iter().map(|t| mem_vec(t)).collect(),
                        dim: EMBEDDING_DIM,
                    })
                })
            }
        }

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(MemoryEmbedSidecar { fail: false }),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });

        // 1. Pinned global preference
        let pinned = upsert_agent_memory_with_vec(
            &state,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "global".to_string(),
                scope_id: None,
                category: Some("preference".to_string()),
                memory_key: Some("notation_style".to_string()),
                content: "Always show matrix dimensions explicitly.".to_string(),
                source_agent_id: None,
                confidence: Some(0.95),
                pinned: Some(true),
            },
        )
        .await
        .unwrap();

        // 2. Older semantic target (Kalman filter)
        let kalman = upsert_agent_memory_with_vec(
            &state,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "course".to_string(),
                scope_id: Some("c_ctrl".to_string()),
                category: Some("finding".to_string()),
                memory_key: Some("kalman_gain".to_string()),
                content: "Kalman filter gain balances process covariance and measurement noise.".to_string(),
                source_agent_id: None,
                confidence: Some(0.9),
                pinned: Some(false),
            },
        )
        .await
        .unwrap();

        // 3. Near-duplicate key in global scope that conflicts with scoped kalman_gain
        let _global_dup = upsert_agent_memory_with_vec(
            &state,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "global".to_string(),
                scope_id: None,
                category: Some("finding".to_string()),
                memory_key: Some("Kalman-Gain".to_string()),
                content: "Older generic global note about Kalman filter gain.".to_string(),
                source_agent_id: None,
                confidence: Some(0.7),
                pinned: Some(false),
            },
        )
        .await
        .unwrap();

        // 4. Newer unrelated memory (Fourier) so recent-only ordering would put Fourier ahead of Kalman
        let fourier = upsert_agent_memory_with_vec(
            &state,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "course".to_string(),
                scope_id: Some("c_ctrl".to_string()),
                category: Some("finding".to_string()),
                memory_key: Some("fft_butterfly".to_string()),
                content: "Fast Fourier Transform splits DFT into even and odd terms.".to_string(),
                source_agent_id: None,
                confidence: Some(0.85),
                pinned: Some(false),
            },
        )
        .await
        .unwrap();
        {
            let conn = state.db_write().unwrap();
            conn.execute(
                "UPDATE agent_memories SET updated_at = updated_at + 10000 WHERE id = ?1",
                [&fourier.id],
            )
            .unwrap();
            let vec_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM memory_vec", [], |r| r.get(0))
                .unwrap();
            assert_eq!(vec_count, 4);
            // Legacy memories without an index are repaired in the same batch as the query.
            conn.execute("DELETE FROM memory_vec WHERE memory_id = ?1", [&kalman.id]).unwrap();
        }

        // Recall with query about Kalman state estimation -> pinned first, then Kalman semantic hit BEFORE newer Fourier,
        // and global conflicting duplicate key is deduplicated!
        let recalled = recall_relevant_memories(
            &state,
            "course",
            "c_ctrl",
            "How does state estimation with Kalman covariance work?",
            4000,
        )
        .await
        .unwrap();
        let idx_pinned = recalled.find("notation_style").expect("pinned memory missing");
        let idx_kalman = recalled.find("kalman_gain").expect("semantic kalman memory missing");
        let idx_fourier = recalled.find("fft_butterfly").expect("recent fallback missing");
        assert!(idx_pinned < idx_kalman, "pinned should precede semantic: {recalled}");
        assert!(idx_kalman < idx_fourier, "semantic hit should precede newer unrelated memory: {recalled}");
        assert!(!recalled.contains("Older generic global note"), "near-duplicate key must be deduplicated: {recalled}");

        // Delete & clear remove rows from memory_vec cleanly
        {
            let conn = state.db_write().unwrap();
            assert!(missing_memory_embeddings(&conn, AgentMemoryScope::Course, "c_ctrl").unwrap().is_empty());
            assert!(delete_agent_memory(&conn, &kalman.id).unwrap());
            let left_kalman: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_vec WHERE memory_id = ?1",
                    [&kalman.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left_kalman, 0);

            clear_agent_memories(&conn, "course", Some("c_ctrl"), true).unwrap();
            let left_fourier: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_vec WHERE memory_id = ?1",
                    [&fourier.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left_fourier, 0);

            // Pinned global memory vec remains intact
            let left_pinned: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM memory_vec WHERE memory_id = ?1",
                    [&pinned.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left_pinned, 1);
        }

        // Offline sidecar degrades gracefully without failing upsert or recall
        let conn_offline = open_memory().unwrap();
        let http2 = crate::http_client();
        let state_offline = Arc::new(AppState {
            db: Mutex::new(conn_offline),
            secrets: Arc::new(MemoryStore::new()),
            http: http2.clone(),
            llm: Arc::new(LlmGateway::new(http2)),
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(MemoryEmbedSidecar { fail: true }),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        let saved_offline = upsert_agent_memory_with_vec(
            &state_offline,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "global".to_string(),
                scope_id: None,
                category: Some("preference".to_string()),
                memory_key: Some("offline_pref".to_string()),
                content: "Concise bullet summaries.".to_string(),
                source_agent_id: None,
                confidence: Some(0.9),
                pinned: Some(false),
            },
        )
        .await
        .unwrap();
        assert_eq!(saved_offline.memory_key, "offline_pref");
        let recalled_offline = recall_relevant_memories(&state_offline, "global", "", "summaries", 1000)
            .await
            .unwrap();
        assert!(recalled_offline.contains("offline_pref"));
    }

    #[test]
    fn select_memories_for_prompt_runs_on_read_pool_and_delete_memory_vec_chunks_over_200() {
        use std::sync::Mutex;
        use tempfile::tempdir;

        use crate::db::open_db;
        use crate::llm::gateway::LlmGateway;
        use crate::secrets::MemoryStore;
        use crate::sidecar::SidecarManager;

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("mem_read_pool_230.db");
        let conn = open_db(&db_path).unwrap();

        let saved = upsert_agent_memory(
            &conn,
            AgentMemoryUpsertInput {
                id: None,
                scope_kind: "global".to_string(),
                scope_id: None,
                category: Some("preference".to_string()),
                memory_key: Some("read_only_key".to_string()),
                content: "Prefer matrix proofs.".to_string(),
                source_agent_id: None,
                confidence: Some(0.95),
                pinned: Some(true),
            },
        )
        .unwrap();

        let emb_bytes = f32_slice_to_le_bytes(&vec![0.25f32; EMBEDDING_DIM]);
        let mut vec_ids = Vec::with_capacity(230);
        for i in 0..230usize {
            let mid = format!("mem_bulk_vec_{i:03}");
            conn.execute(
                "INSERT INTO memory_vec (memory_id, embedding, scope_kind, scope_id)
                 VALUES (?1, ?2, 'global', '')",
                params![&mid, &emb_bytes],
            )
            .unwrap();
            vec_ids.push(mid);
        }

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
            app_version: "0.3.0".to_string(),
        });
        state.init_read_pool(&db_path).unwrap();

        // `select_memories_for_prompt` must succeed on a `PRAGMA query_only = ON` read-pool guard!
        let (formatted, used_ids) = {
            let rconn = state.db_read().unwrap();
            select_memories_for_prompt(&rconn, "global", "", 1200).unwrap()
        };
        assert!(formatted.contains("read_only_key"));
        assert_eq!(used_ids, vec![saved.id.clone()]);

        // Verify access_count was NOT mutated during pure read, then increments on db_write()
        {
            let rconn = state.db_read().unwrap();
            let before_cnt: i64 = rconn
                .query_row(
                    "SELECT access_count FROM agent_memories WHERE id = ?1",
                    [&saved.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(before_cnt, 0);
        }
        {
            let wconn = state.db_write().unwrap();
            touch_memory_access_counts(&wconn, &used_ids).unwrap();
            delete_memory_vec_ids(&wconn, &vec_ids);
            let after_cnt: i64 = wconn
                .query_row(
                    "SELECT access_count FROM agent_memories WHERE id = ?1",
                    [&saved.id],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(after_cnt, 1);

            let remaining_vecs: i64 = wconn
                .query_row(
                    "SELECT COUNT(*) FROM memory_vec WHERE memory_id LIKE 'mem_bulk_vec_%'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(remaining_vecs, 0);
        }
    }
}
