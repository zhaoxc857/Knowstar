use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::research::RESEARCH_LIBRARY_COURSE_ID;

const MAX_MEMORY_CONTENT_CHARS: usize = 2_000;
const MAX_MEMORY_KEY_CHARS: usize = 160;
const MAX_UNPINNED_MEMORIES_PER_SCOPE: usize = 200;
const MAX_LIST_LIMIT: usize = 100;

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
            (AgentMemoryScope::ResearchProject, sid.to_string())
        }
        "course" => {
            if sid == RESEARCH_LIBRARY_COURSE_ID {
                (AgentMemoryScope::Global, String::new())
            } else {
                (AgentMemoryScope::Course, sid.to_string())
            }
        }
        "material" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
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
        "kp" | "knowledge_point" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL",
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
                    "SELECT course_id FROM mistake WHERE id = ?1",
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

fn prune_excess_unpinned_memories(
    conn: &Connection,
    scope_kind: AgentMemoryScope,
    scope_id: &str,
) -> AppResult<()> {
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

    let memory_key = match input
        .memory_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(k) => clamp_chars(k, MAX_MEMORY_KEY_CHARS),
        None => derive_memory_key(category, &content),
    };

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

    if let Some(existing_id) = input.id.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && let Some(existing) = get_agent_memory_by_id(conn, existing_id)?
    {
        let pinned_val = i64::from(input.pinned.unwrap_or(existing.pinned));
        let eff_source = source_agent_id.or(existing.source_agent_id);
        // Remove any conflicting row with the same (scope_kind, scope_id, memory_key) if id differs
        conn.execute(
            "DELETE FROM agent_memories
             WHERE scope_kind = ?1 AND scope_id = ?2 AND memory_key = ?3 AND id != ?4",
            params![scope_kind.as_str(), &scope_id, &memory_key, existing_id],
        )?;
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
    let eff_source = source_agent_id.or_else(|| {
        existing_pinned_and_source
            .and_then(|(_, src)| src)
    });

    let new_id = Uuid::now_v7().to_string();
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
}

pub fn delete_agent_memory(conn: &Connection, id: &str) -> AppResult<bool> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Memory id cannot be empty"));
    }
    let deleted = conn.execute("DELETE FROM agent_memories WHERE id = ?1", [trimmed])?;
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

    let deleted = if scope != AgentMemoryScope::Global && scope_id.is_empty() {
        if keep_pinned {
            conn.execute(
                "DELETE FROM agent_memories WHERE scope_kind = ?1 AND pinned = 0",
                [scope.as_str()],
            )?
        } else {
            conn.execute(
                "DELETE FROM agent_memories WHERE scope_kind = ?1",
                [scope.as_str()],
            )?
        }
    } else if keep_pinned {
        conn.execute(
            "DELETE FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2 AND pinned = 0",
            params![scope.as_str(), &scope_id],
        )?
    } else {
        conn.execute(
            "DELETE FROM agent_memories WHERE scope_kind = ?1 AND scope_id = ?2",
            params![scope.as_str(), &scope_id],
        )?
    };
    Ok(deleted)
}

pub fn touch_memory_access_counts(conn: &Connection, ids: &[String]) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["?"; ids.len()].join(", ");
    let sql = format!(
        "UPDATE agent_memories SET access_count = access_count + 1 WHERE id IN ({placeholders})"
    );
    let binds: Vec<SqlValue> = ids.iter().cloned().map(SqlValue::Text).collect();
    conn.execute(&sql, params_from_iter(binds))?;
    Ok(())
}

pub fn format_memories_for_prompt(
    conn: &Connection,
    raw_scope_kind: &str,
    raw_scope_id: &str,
    max_chars: usize,
) -> AppResult<String> {
    if max_chars == 0 {
        return Ok(String::new());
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
        return Ok(String::new());
    }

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
            used_ids.push(rec.id);
            break;
        }
        total_chars += line_chars;
        lines.push(line);
        used_ids.push(rec.id);
    }

    let _ = touch_memory_access_counts(conn, &used_ids);
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;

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
}
