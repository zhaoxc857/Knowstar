use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::llm::repair::{complete_json_with_repair, extract_json_str};
use crate::llm::{
    ChatMessage, ChatRole, ImageUrlDetail, ModelCaps, MultimodalCompletionRequest,
    MultimodalContent, MultimodalMessage, TextCompletionRequest, Usage, VisionContentPart,
};
use crate::providers::{self, ProviderConfig};
use crate::rag::chunker::estimate_tokens;
use crate::rag::search::rag_search;
use crate::settings::{self, ModelRole};
use crate::skills::loader::SkillStepDef;
use crate::skills::template::{
    render_inline_template, render_named_template, split_system_user_messages,
};
use crate::state::AppState;
use crate::tasks::repo::extract_citation_chunk_ids;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSectionItem {
    pub id: String,
    pub material_id: String,
    pub material_title: String,
    pub course_id: String,
    pub material_ord: i64,
    pub ord: i64,
    pub title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub is_virtual: bool,
    pub section_ids: Vec<String>,
    pub est_tokens: usize,
}

#[derive(Debug, Clone)]
pub struct ScopeContext {
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub default_title: String,
    pub materials: Vec<(String, String, String, i32, i64)>, // (id, course_id, title, page_count, ord)
    pub sections: Vec<ScopeSectionItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievedChunk {
    pub id: String,
    pub material_id: String,
    pub material_title: String,
    pub section_id: String,
    pub section_title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub ord: i64,
    pub material_ord: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgePointPayloadItem {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_two")]
    pub difficulty: i32,
    #[serde(default = "default_two")]
    pub importance: i32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub section_id: Option<String>,
    #[serde(default)]
    pub chunk_ids: Vec<String>,
    #[serde(default)]
    pub prerequisites: Vec<String>,
}

fn default_two() -> i32 {
    2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnowledgePointsEnvelope {
    pub knowledge_points: Vec<KnowledgePointPayloadItem>,
}

fn default_basic_difficulty() -> String {
    "basic".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionPayloadItem {
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_ids")]
    pub kp_ids: Vec<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
    pub kind: String,
    #[serde(default = "default_basic_difficulty")]
    pub difficulty: String,
    pub stem: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default, alias = "answer_key")]
    pub answer_key: String,
    #[serde(default)]
    pub rubric: Option<String>,
    #[serde(default)]
    pub explanation: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "section_id")]
    pub section_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionsEnvelope {
    pub questions: Vec<QuestionPayloadItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeClassificationItem {
    #[serde(default, alias = "mistake_id")]
    pub mistake_id: Option<String>,
    #[serde(alias = "error_type")]
    pub error_type: String,
    #[serde(default, alias = "error_reason")]
    pub error_reason: Option<String>,
    #[serde(default)]
    pub diagnosis: Option<String>,
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeClassificationEnvelope {
    #[serde(default)]
    pub classifications: Vec<MistakeClassificationItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashcardPayloadItem {
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub hint: Option<String>,
    #[serde(default)]
    pub citations: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "kp_id")]
    pub kp_id: Option<String>,
    #[serde(default, alias = "kp_title")]
    pub kp_title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashcardsEnvelope {
    pub flashcards: Vec<FlashcardPayloadItem>,
}

pub fn normalize_question_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mcq" => Some("mcq"),
        "tf" | "true_false" | "truefalse" => Some("tf"),
        "single_choice" | "single" => Some("single_choice"),
        "multi_choice" | "multiple_choice" | "multi" => Some("multi_choice"),
        "fill_blank" | "fill_in_blank" | "blank" => Some("fill_blank"),
        "short_answer" | "essay" => Some("short_answer"),
        "calculation" | "calc" => Some("calculation"),
        "proof" => Some("proof"),
        _ => None,
    }
}

pub fn normalize_question_difficulty(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "basic" | "easy" | "brief" => Some("basic"),
        "intermediate" | "medium" | "standard" => Some("intermediate"),
        "challenge" | "hard" | "deep" | "advanced" => Some("challenge"),
        _ => None,
    }
}

pub fn resolve_scope_context(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
) -> AppResult<ScopeContext> {
    resolve_scope_context_with_options(conn, scope_kind, scope_id, requested_section_ids, false)
}

pub fn resolve_scope_context_with_options(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
    allow_empty_materials: bool,
) -> AppResult<ScopeContext> {
    let scope_id = scope_id.trim();
    if scope_id.is_empty() {
        return Err(AppError::invalid_input("scopeId cannot be empty"));
    }

    let course_id: Option<String>;
    let mut material_id: Option<String> = None;
    let mut plan_id: Option<String> = None;
    let default_title: String;
    let mut materials: Vec<(String, String, String, i32, i64)> = Vec::new();
    let mut explicit_sections = requested_section_ids
        .map(|s| {
            s.iter()
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    match scope_kind {
        "section" => {
            let row: Option<(String, String, String, String, i32)> = conn
                .query_row(
                    "SELECT s.material_id, m.course_id, m.title, s.title, m.page_count
                     FROM section s
                     JOIN material m ON m.id = s.material_id
                     JOIN course c ON c.id = m.course_id
                     WHERE s.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let (mid, cid, mtitle, stitle, page_count) =
                row.ok_or_else(|| AppError::invalid_input(format!("Section not found: {scope_id}")))?;
            course_id = Some(cid.clone());
            material_id = Some(mid.clone());
            default_title = stitle;
            materials.push((mid, cid, mtitle, page_count, 0));
            if explicit_sections.is_empty() {
                explicit_sections.push(scope_id.to_string());
            }
        }
        "material" => {
            let row: Option<(String, String, i32, String)> = conn
                .query_row(
                    "SELECT m.course_id, m.title, m.page_count, m.parse_status
                     FROM material m
                     JOIN course c ON c.id = m.course_id
                     WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (cid, mtitle, page_count, parse_status) =
                row.ok_or_else(|| AppError::material_not_found(scope_id))?;
            if parse_status != "ready" {
                return Err(AppError::invalid_input(format!(
                    "Material '{scope_id}' is not ready (status: {parse_status})"
                )));
            }
            course_id = Some(cid.clone());
            material_id = Some(scope_id.to_string());
            default_title = mtitle.clone();
            materials.push((scope_id.to_string(), cid, mtitle, page_count, 0));
        }
        "course" => {
            let title: Option<String> = conn
                .query_row(
                    "SELECT title FROM course WHERE id = ?1 AND deleted_at IS NULL",
                    [scope_id],
                    |r| r.get(0),
                )
                .optional()?;
            let ctitle = title.ok_or_else(|| AppError::course_not_found(scope_id))?;
            course_id = Some(scope_id.to_string());
            default_title = ctitle;
            let mut stmt = conn.prepare(
                "SELECT id, course_id, title, page_count
                 FROM material
                 WHERE course_id = ?1 AND deleted_at IS NULL AND parse_status = 'ready'
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([scope_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                ))
            })?;
            for (idx, row) in rows.enumerate() {
                let (mid, cid, mtitle, pc) = row?;
                materials.push((mid, cid, mtitle, pc, idx as i64));
            }
        }
        "plan" => {
            let row: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT title, course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (ptitle, pcourse) = row.ok_or_else(|| AppError::plan_not_found(scope_id))?;
            plan_id = Some(scope_id.to_string());
            course_id = pcourse;
            default_title = ptitle;
            let mut stmt = conn.prepare(
                "SELECT m.id, m.course_id, m.title, m.page_count, pm.ord
                 FROM plan_material pm
                 JOIN material m ON m.id = pm.material_id
                 JOIN course c ON c.id = m.course_id
                 WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
                 ORDER BY pm.ord ASC, m.created_at ASC, m.id ASC",
            )?;
            let rows = stmt.query_map([scope_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                materials.push(row?);
            }
        }
        "mistake" => {
            let row: Option<(String, String)> = conn
                .query_row(
                    "SELECT m.course_id, m.stem
                     FROM mistake m
                     JOIN course c ON c.id = m.course_id
                     LEFT JOIN knowledge_point kp ON kp.id = m.kp_id AND kp.deleted_at IS NULL
                     LEFT JOIN knowledge_point kp_raw ON kp_raw.id = m.kp_id
                     LEFT JOIN material km ON km.id = kp_raw.material_id
                     LEFT JOIN question q_raw ON q_raw.id = m.question_id
                     LEFT JOIN material qm ON qm.id = q_raw.material_id
                     WHERE m.id = ?1
                       AND m.deleted_at IS NULL
                       AND c.deleted_at IS NULL
                       AND (kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)
                       AND (q_raw.id IS NULL OR q_raw.material_id IS NULL OR qm.deleted_at IS NULL)
                       AND (kp.id IS NOT NULL OR q_raw.material_id IS NOT NULL OR m.question_id IS NULL OR NOT EXISTS (SELECT 1 FROM question_kp qk_all WHERE qk_all.question_id = m.question_id) OR EXISTS (SELECT 1 FROM question_kp qk_act JOIN knowledge_point kp_act ON kp_act.id = qk_act.kp_id AND kp_act.deleted_at IS NULL LEFT JOIN material km_act ON km_act.id = kp_act.material_id WHERE qk_act.question_id = m.question_id AND (kp_act.material_id IS NULL OR km_act.deleted_at IS NULL)))",
                    [scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (cid, stem) = row.ok_or_else(|| AppError::mistake_not_found(scope_id))?;
            course_id = Some(cid.clone());
            let truncated: String = stem.chars().take(40).collect();
            default_title = if truncated.trim().is_empty() {
                "Mistake Analysis".to_string()
            } else {
                format!("Mistake: {}", truncated.trim())
            };
            let mut stmt = conn.prepare(
                "SELECT id, course_id, title, page_count
                 FROM material
                 WHERE course_id = ?1 AND deleted_at IS NULL AND parse_status = 'ready'
                 ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([&cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i32>(3)?,
                ))
            })?;
            for (idx, row) in rows.enumerate() {
                let (mid, mcid, mtitle, pc) = row?;
                materials.push((mid, mcid, mtitle, pc, idx as i64));
            }
        }
        other => {
            return Err(AppError::invalid_input(format!(
                "Unsupported scopeKind: {other}"
            )));
        }
    }

    if materials.is_empty() {
        if allow_empty_materials || scope_kind == "mistake" {
            return Ok(ScopeContext {
                course_id,
                material_id,
                plan_id,
                default_title,
                materials,
                sections: Vec::new(),
            });
        }
        return Err(AppError::invalid_input(
            "No ready materials found in target scope",
        ));
    }

    let mut sections = Vec::new();
    let explicit_set: HashSet<String> = explicit_sections.iter().cloned().collect();

    struct RawSectionRow {
        id: String,
        parent_id: Option<String>,
        ord: i64,
        level: i32,
        title: String,
        page_start: i32,
        page_end: i32,
    }

    for (mid, cid, mtitle, page_count, mat_ord) in &materials {
        let mut stmt = conn.prepare(
            "SELECT id, parent_id, ord, level, title, page_start, page_end
             FROM section
             WHERE material_id = ?1
             ORDER BY ord ASC, id ASC",
        )?;
        let raw_secs: Vec<RawSectionRow> = stmt
            .query_map([mid], |r| {
                Ok(RawSectionRow {
                    id: r.get(0)?,
                    parent_id: r.get(1)?,
                    ord: r.get(2)?,
                    level: r.get(3)?,
                    title: r.get(4)?,
                    page_start: r.get(5)?,
                    page_end: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        if raw_secs.is_empty() {
            if explicit_set.is_empty() {
                let est = estimate_material_tokens(conn, mid)?;
                sections.push(ScopeSectionItem {
                    id: format!("__all__:{mid}"),
                    material_id: mid.clone(),
                    material_title: mtitle.clone(),
                    course_id: cid.clone(),
                    material_ord: *mat_ord,
                    ord: 0,
                    title: mtitle.clone(),
                    page_start: 1,
                    page_end: (*page_count).max(1),
                    is_virtual: true,
                    section_ids: Vec::new(),
                    est_tokens: est,
                });
            }
            continue;
        }

        let parent_map: HashMap<String, Option<String>> = raw_secs
            .iter()
            .map(|s| (s.id.clone(), s.parent_id.clone()))
            .collect();

        if explicit_set.is_empty() {
            let min_level = raw_secs.iter().map(|s| s.level).min().unwrap_or(1);
            for sec in &raw_secs {
                let is_root = sec.parent_id.is_none() || sec.level == min_level;
                if is_root {
                    let est = estimate_section_subtree_tokens(
                        conn,
                        mid,
                        &sec.id,
                        sec.page_start,
                        sec.page_end,
                    )?;
                    sections.push(ScopeSectionItem {
                        id: sec.id.clone(),
                        material_id: mid.clone(),
                        material_title: mtitle.clone(),
                        course_id: cid.clone(),
                        material_ord: *mat_ord,
                        ord: sec.ord,
                        title: sec.title.clone(),
                        page_start: sec.page_start,
                        page_end: sec.page_end,
                        is_virtual: false,
                        section_ids: vec![sec.id.clone()],
                        est_tokens: est,
                    });
                }
            }
        } else {
            for sec in &raw_secs {
                if !explicit_set.contains(&sec.id) {
                    continue;
                }
                // Skip if an ancestor is also explicitly selected (since parent covers its subtree).
                let mut cur = parent_map.get(&sec.id).and_then(|p| p.as_ref());
                let mut covered_by_ancestor = false;
                while let Some(pid) = cur {
                    if explicit_set.contains(pid) {
                        covered_by_ancestor = true;
                        break;
                    }
                    cur = parent_map.get(pid).and_then(|p| p.as_ref());
                }
                if covered_by_ancestor {
                    continue;
                }
                let est = estimate_section_subtree_tokens(
                    conn,
                    mid,
                    &sec.id,
                    sec.page_start,
                    sec.page_end,
                )?;
                sections.push(ScopeSectionItem {
                    id: sec.id.clone(),
                    material_id: mid.clone(),
                    material_title: mtitle.clone(),
                    course_id: cid.clone(),
                    material_ord: *mat_ord,
                    ord: sec.ord,
                    title: sec.title.clone(),
                    page_start: sec.page_start,
                    page_end: sec.page_end,
                    is_virtual: false,
                    section_ids: vec![sec.id.clone()],
                    est_tokens: est,
                });
            }
        }
    }

    if sections.is_empty() {
        if allow_empty_materials || scope_kind == "mistake" {
            return Ok(ScopeContext {
                course_id,
                material_id,
                plan_id,
                default_title,
                materials,
                sections,
            });
        }
        return Err(AppError::invalid_input(
            "No matching sections found in target scope",
        ));
    }

    sections.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(ScopeContext {
        course_id,
        material_id,
        plan_id,
        default_title,
        materials,
        sections,
    })
}

fn estimate_material_tokens(conn: &Connection, material_id: &str) -> AppResult<usize> {
    let mut stmt = conn.prepare("SELECT token_count, text FROM chunk WHERE material_id = ?1")?;
    let rows = stmt.query_map([material_id], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut total = 0usize;
    for r in rows {
        let (tc, text) = r?;
        total += if tc > 0 {
            tc as usize
        } else {
            estimate_tokens(&text)
        };
    }
    Ok(total.max(64))
}

pub fn expand_section_subtree(conn: &Connection, root_ids: &[String]) -> AppResult<Vec<String>> {
    let real_ids: Vec<&str> = root_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !id.starts_with("__all__:"))
        .collect();
    if real_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; real_ids.len()].join(", ");
    let sql = format!(
        "WITH RECURSIVE subtree(id) AS (
            SELECT id FROM section WHERE id IN ({placeholders})
            UNION ALL
            SELECT s.id FROM section s JOIN subtree st ON s.parent_id = st.id
         )
         SELECT DISTINCT id FROM subtree"
    );
    let bind: Vec<SqlValue> = real_ids
        .into_iter()
        .map(|s| SqlValue::Text(s.to_string()))
        .collect();
    let mut stmt = conn.prepare(&sql)?;
    let out = stmt
        .query_map(params_from_iter(bind), |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(out)
}

fn estimate_section_subtree_tokens(
    conn: &Connection,
    material_id: &str,
    section_id: &str,
    page_start: i32,
    page_end: i32,
) -> AppResult<usize> {
    let sub_ids = expand_section_subtree(conn, &[section_id.to_string()])?;
    if !sub_ids.is_empty() {
        let placeholders = vec!["?"; sub_ids.len()].join(", ");
        let sql = format!(
            "SELECT token_count, text FROM chunk WHERE section_id IN ({placeholders})"
        );
        let bind: Vec<SqlValue> = sub_ids.into_iter().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut total = 0usize;
        let mut count = 0usize;
        for r in rows {
            let (tc, text) = r?;
            count += 1;
            total += if tc > 0 {
                tc as usize
            } else {
                estimate_tokens(&text)
            };
        }
        if count > 0 {
            return Ok(total.max(32));
        }
    }

    let mut stmt = conn.prepare(
        "SELECT token_count, text FROM chunk WHERE material_id = ?1 AND page_end >= ?2 AND page_start <= ?3",
    )?;
    let rows = stmt.query_map(params![material_id, page_start, page_end], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut total = 0usize;
    for r in rows {
        let (tc, text) = r?;
        total += if tc > 0 {
            tc as usize
        } else {
            estimate_tokens(&text)
        };
    }
    Ok(total.max(32))
}

pub fn plan_section_batches(
    sections: &[ScopeSectionItem],
    max_batch_tokens: usize,
) -> Vec<ScopeSectionItem> {
    let budget = max_batch_tokens.max(1_000);
    let mut batches: Vec<ScopeSectionItem> = Vec::new();
    let mut current: Option<ScopeSectionItem> = None;

    for sec in sections {
        match current.take() {
            None => {
                let mut item = sec.clone();
                if item.section_ids.is_empty() && !item.is_virtual {
                    item.section_ids = vec![item.id.clone()];
                }
                current = Some(item);
            }
            Some(mut cur) => {
                if cur.material_id == sec.material_id
                    && cur.est_tokens + sec.est_tokens <= budget
                    && !cur.is_virtual
                    && !sec.is_virtual
                {
                    cur.page_end = cur.page_end.max(sec.page_end);
                    cur.est_tokens += sec.est_tokens;
                    cur.title = format!("{} + {}", cur.title, sec.title);
                    cur.section_ids.push(sec.id.clone());
                    current = Some(cur);
                } else {
                    batches.push(cur);
                    let mut item = sec.clone();
                    if item.section_ids.is_empty() && !item.is_virtual {
                        item.section_ids = vec![item.id.clone()];
                    }
                    current = Some(item);
                }
            }
        }
    }

    if let Some(cur) = current {
        batches.push(cur);
    }

    for (idx, b) in batches.iter_mut().enumerate() {
        b.id = format!("batch-{idx}");
    }
    batches
}

pub fn retrieve_chunks_sync(
    conn: &Connection,
    scope: &ScopeContext,
    item: Option<&ScopeSectionItem>,
    top_k: usize,
    include_neighbors: bool,
) -> AppResult<Vec<RetrievedChunk>> {
    let mat_ord_map: HashMap<String, i64> = scope
        .materials
        .iter()
        .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
        .collect();

    let mut chunks: Vec<RetrievedChunk> = Vec::new();

    if let Some(sec_item) = item {
        if !sec_item.is_virtual && !sec_item.section_ids.is_empty() {
            let sub_ids = expand_section_subtree(conn, &sec_item.section_ids)?;
            if !sub_ids.is_empty() {
                let placeholders = vec!["?"; sub_ids.len()].join(", ");
                let sql = format!(
                    "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                            c.page_start, c.page_end, c.ord, c.text
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     JOIN material m ON m.id = c.material_id
                     WHERE c.section_id IN ({placeholders})
                       AND m.deleted_at IS NULL
                     ORDER BY c.ord ASC"
                );
                let bind: Vec<SqlValue> = sub_ids.into_iter().map(SqlValue::Text).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(bind), |r| {
                    let mid: String = r.get(1)?;
                    Ok(RetrievedChunk {
                        id: r.get(0)?,
                        material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
                        material_id: mid,
                        material_title: r.get(2)?,
                        section_id: r.get(3)?,
                        section_title: r.get(4)?,
                        page_start: r.get(5)?,
                        page_end: r.get(6)?,
                        ord: r.get(7)?,
                        text: r.get(8)?,
                    })
                })?;
                for r in rows {
                    chunks.push(r?);
                }
            }
        }

        if chunks.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.material_id = ?1
                   AND m.deleted_at IS NULL
                   AND c.page_end >= ?2
                   AND c.page_start <= ?3
                 ORDER BY c.ord ASC",
            )?;
            let rows = stmt.query_map(
                params![sec_item.material_id, sec_item.page_start, sec_item.page_end],
                |r| {
                    let mid: String = r.get(1)?;
                    Ok(RetrievedChunk {
                        id: r.get(0)?,
                        material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
                        material_id: mid,
                        material_title: r.get(2)?,
                        section_id: r.get(3)?,
                        section_title: r.get(4)?,
                        page_start: r.get(5)?,
                        page_end: r.get(6)?,
                        ord: r.get(7)?,
                        text: r.get(8)?,
                    })
                },
            )?;
            for r in rows {
                chunks.push(r?);
            }
        }
    } else {
        if scope.materials.is_empty() {
            return Ok(Vec::new());
        }
        let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
        let placeholders = vec!["?"; mat_ids.len()].join(", ");
        let sql = format!(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.ord, c.text
             FROM chunk c
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             WHERE c.material_id IN ({placeholders})
               AND m.deleted_at IS NULL
             ORDER BY c.ord ASC"
        );
        let bind: Vec<SqlValue> = mat_ids.into_iter().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let mid: String = r.get(1)?;
            Ok(RetrievedChunk {
                id: r.get(0)?,
                material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
                material_id: mid,
                material_title: r.get(2)?,
                section_id: r.get(3)?,
                section_title: r.get(4)?,
                page_start: r.get(5)?,
                page_end: r.get(6)?,
                ord: r.get(7)?,
                text: r.get(8)?,
            })
        })?;
        for r in rows {
            chunks.push(r?);
        }
    }

    if include_neighbors && !chunks.is_empty() {
        let mut seen: HashSet<String> = chunks.iter().map(|c| c.id.clone()).collect();
        let mut neighbor_stmt = conn.prepare(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.ord, c.text
             FROM chunk c
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             WHERE c.material_id = ?1 AND c.ord IN (?2, ?3) AND m.deleted_at IS NULL",
        )?;
        let base_coords: Vec<(String, i64)> = chunks
            .iter()
            .map(|c| (c.material_id.clone(), c.ord))
            .collect();
        for (mid, ord) in base_coords {
            let prev = ord.saturating_sub(1);
            let next = ord.saturating_add(1);
            let rows = neighbor_stmt.query_map(params![mid, prev, next], |r| {
                let m_id: String = r.get(1)?;
                Ok(RetrievedChunk {
                    id: r.get(0)?,
                    material_ord: *mat_ord_map.get(&m_id).unwrap_or(&0),
                    material_id: m_id,
                    material_title: r.get(2)?,
                    section_id: r.get(3)?,
                    section_title: r.get(4)?,
                    page_start: r.get(5)?,
                    page_end: r.get(6)?,
                    ord: r.get(7)?,
                    text: r.get(8)?,
                })
            })?;
            for r in rows {
                let nc = r?;
                if seen.insert(nc.id.clone()) {
                    chunks.push(nc);
                }
            }
        }
    }

    chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });
    if top_k > 0 && chunks.len() > top_k {
        chunks.truncate(top_k);
    }
    Ok(chunks)
}

pub async fn execute_retrieve_step(
    state: &Arc<AppState>,
    scope: &ScopeContext,
    step: &SkillStepDef,
    item: Option<&ScopeSectionItem>,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let top_k = step
        .with
        .get("top_k")
        .and_then(|v| v.as_u64())
        .unwrap_or(24) as usize;
    let include_neighbors = step
        .with
        .get("include_neighbors")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let query_opt = match step.with.get("query").and_then(|v| v.as_str()) {
        Some(raw) => {
            let rendered = render_inline_template(env, raw, ctx_val)?;
            let trimmed = rendered.trim().to_string();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        None => None,
    };

    let mut chunks = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        retrieve_chunks_sync(&conn, scope, item, top_k, include_neighbors)?
    };

    if let Some(query) = query_opt {
        let mat_filter = item
            .map(|i| i.material_id.clone())
            .or_else(|| scope.material_id.clone());
        let course_filter = if mat_filter.is_none() {
            scope.course_id.clone()
        } else {
            None
        };
        let plan_filter = if mat_filter.is_none() && course_filter.is_none() {
            scope.plan_id.clone()
        } else {
            None
        };

        if let Ok(hits) = rag_search(
            state,
            query,
            course_filter,
            mat_filter,
            plan_filter,
            Some((top_k as u32).clamp(1, 50)),
        )
        .await
            && !hits.is_empty()
        {
            let mut seen: HashSet<String> = chunks.iter().map(|c| c.id.clone()).collect();
            let hit_ids: Vec<String> = hits
                .into_iter()
                .map(|h| h.chunk_id)
                .filter(|id| seen.insert(id.clone()))
                .collect();
            if !hit_ids.is_empty() {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                let mat_ord_map: HashMap<String, i64> = scope
                    .materials
                    .iter()
                    .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
                    .collect();
                let placeholders = vec!["?"; hit_ids.len()].join(", ");
                let sql = format!(
                    "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                            c.page_start, c.page_end, c.ord, c.text
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     JOIN material m ON m.id = c.material_id
                     WHERE c.id IN ({placeholders}) AND m.deleted_at IS NULL"
                );
                let bind: Vec<SqlValue> = hit_ids.into_iter().map(SqlValue::Text).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(bind), |r| {
                    let mid: String = r.get(1)?;
                    Ok(RetrievedChunk {
                        id: r.get(0)?,
                        material_ord: *mat_ord_map.get(&mid).unwrap_or(&0),
                        material_id: mid,
                        material_title: r.get(2)?,
                        section_id: r.get(3)?,
                        section_title: r.get(4)?,
                        page_start: r.get(5)?,
                        page_end: r.get(6)?,
                        ord: r.get(7)?,
                        text: r.get(8)?,
                    })
                })?;
                for r in rows {
                    chunks.push(r?);
                }
                chunks.sort_by(|a, b| {
                    a.material_ord
                        .cmp(&b.material_ord)
                        .then_with(|| a.ord.cmp(&b.ord))
                        .then_with(|| a.id.cmp(&b.id))
                });
                if top_k > 0 && chunks.len() > top_k {
                    chunks.truncate(top_k);
                }
            }
        }
    }

    let formatted_context = chunks
        .iter()
        .map(|c| format!("[chunk:{}|p.{}] {}", c.id, c.page_start, c.text.trim()))
        .collect::<Vec<_>>()
        .join("\n\n");

    let section_ids: Vec<String> = {
        let mut seen = HashSet::new();
        chunks
            .iter()
            .filter_map(|c| {
                if seen.insert(c.section_id.clone()) {
                    Some(c.section_id.clone())
                } else {
                    None
                }
            })
            .collect()
    };

    Ok(serde_json::json!({
        "chunks": chunks,
        "formattedContext": formatted_context,
        "sectionIds": section_ids,
    }))
}

pub struct ResolvedRoleTarget {
    pub role: ModelRole,
    pub config: ProviderConfig,
    pub model_caps: HashMap<String, ModelCaps>,
    pub model: String,
}

pub fn resolve_role_target(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    requested_role: ModelRole,
) -> AppResult<ResolvedRoleTarget> {
    let app_settings = settings::get_settings(conn)?;
    let candidates: Vec<ModelRole> = match requested_role {
        ModelRole::Main => vec![ModelRole::Main],
        ModelRole::Reasoner => vec![ModelRole::Reasoner, ModelRole::Main],
        ModelRole::Vision => vec![ModelRole::Vision, ModelRole::Main],
    };

    for role in candidates {
        if let Some(model_ref) = app_settings.roles.get(&role) {
            if requested_role == ModelRole::Vision && role == ModelRole::Main {
                let has_vision = match providers::get_model_caps(
                    conn,
                    &model_ref.provider_id,
                    &model_ref.model,
                ) {
                    Ok(Some(c)) => c.vision,
                    Ok(None) => providers::guess_model_caps(&model_ref.model).vision,
                    Err(_) => false,
                };
                if !has_vision {
                    continue;
                }
            }
            let config =
                providers::get_provider_config(conn, secrets, &model_ref.provider_id)?;
            let model_caps = providers::load_model_caps_map(conn, &model_ref.provider_id)?;
            return Ok(ResolvedRoleTarget {
                role,
                config,
                model_caps,
                model: model_ref.model.clone(),
            });
        }
    }

    Err(AppError::role_not_configured(requested_role.as_str()))
}

pub fn parse_model_role(raw: Option<&str>) -> AppResult<ModelRole> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("main") => Ok(ModelRole::Main),
        Some("reasoner") => Ok(ModelRole::Reasoner),
        Some("vision") => Ok(ModelRole::Vision),
        Some(other) => Err(AppError::skill_invalid(format!(
            "Unsupported model role: {other}"
        ))),
    }
}

pub fn validate_json_against_schema(
    schema_name: Option<&str>,
    raw: &str,
) -> Result<serde_json::Value, String> {
    let candidate = extract_json_str(raw);
    let val: serde_json::Value =
        serde_json::from_str(candidate).map_err(|e| format!("Invalid JSON: {e}"))?;

    match schema_name {
        Some("knowledge_points_v1") => {
            let parsed: KnowledgePointsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'knowledge_points_v1' mismatch: {e}"))?;
            if parsed.knowledge_points.is_empty() {
                return Err("knowledgePoints array cannot be empty".to_string());
            }
            for (i, kp) in parsed.knowledge_points.iter().enumerate() {
                if kp.title.trim().is_empty() {
                    return Err(format!("knowledgePoints[{i}].title cannot be empty"));
                }
                if !(1..=5).contains(&kp.difficulty) {
                    return Err(format!(
                        "knowledgePoints[{i}].difficulty must be between 1 and 5"
                    ));
                }
                if !(1..=5).contains(&kp.importance) {
                    return Err(format!(
                        "knowledgePoints[{i}].importance must be between 1 and 5"
                    ));
                }
            }
            Ok(val)
        }
        Some("questions_v1") => {
            let parsed: QuestionsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'questions_v1' mismatch: {e}"))?;
            if parsed.questions.is_empty() {
                return Err("questions array cannot be empty".to_string());
            }
            for (i, q) in parsed.questions.iter().enumerate() {
                if q.stem.trim().is_empty() {
                    return Err(format!("questions[{i}].stem cannot be empty"));
                }
                if normalize_question_kind(&q.kind).is_none() {
                    return Err(format!("questions[{i}].kind '{}' is invalid", q.kind));
                }
                if normalize_question_difficulty(&q.difficulty).is_none() {
                    return Err(format!(
                        "questions[{i}].difficulty '{}' is invalid",
                        q.difficulty
                    ));
                }
            }
            Ok(val)
        }
        Some("prereq_check_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'prereq_check_v1' expects a JSON object".to_string())?;
            let has_array = ["prerequisites", "items", "gaps"]
                .iter()
                .any(|k| obj.get(*k).is_some_and(|v| v.is_array()));
            if !has_array {
                return Err(
                    "Schema 'prereq_check_v1' requires a 'prerequisites' (or 'items'/'gaps') array"
                        .to_string(),
                );
            }
            Ok(val)
        }
        Some("grade_result_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'grade_result_v1' expects a JSON object".to_string())?;
            let has_correct = obj
                .get("is_correct")
                .or_else(|| obj.get("isCorrect"))
                .is_some_and(|v| v.is_boolean());
            if !has_correct {
                return Err("Schema 'grade_result_v1' requires boolean 'is_correct'".to_string());
            }
            let score = obj
                .get("score")
                .and_then(|v| v.as_f64())
                .ok_or_else(|| "Schema 'grade_result_v1' requires numeric 'score'".to_string())?;
            if !(0.0..=1.0).contains(&score) {
                return Err("Schema 'grade_result_v1' requires score between 0.0 and 1.0".to_string());
            }
            let has_feedback = obj
                .get("feedback")
                .is_some_and(|v| v.as_str().is_some());
            if !has_feedback {
                return Err("Schema 'grade_result_v1' requires string 'feedback'".to_string());
            }
            Ok(val)
        }
        Some("mistake_classification_v1") => {
            let obj = val
                .as_object()
                .ok_or_else(|| "Schema 'mistake_classification_v1' expects a JSON object".to_string())?;
            if let Some(arr) = obj.get("classifications").and_then(|v| v.as_array()) {
                if arr.is_empty() {
                    return Err("classifications array cannot be empty".to_string());
                }
                for (i, item) in arr.iter().enumerate() {
                    let et = item
                        .get("error_type")
                        .or_else(|| item.get("errorType"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| format!("classifications[{i}].error_type is required"))?;
                    if crate::learning::mistakes::normalize_error_type(et).is_none() {
                        return Err(format!("classifications[{i}].error_type '{et}' is invalid"));
                    }
                }
                return Ok(val);
            }
            let et = obj
                .get("error_type")
                .or_else(|| obj.get("errorType"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| "Schema 'mistake_classification_v1' requires 'error_type'".to_string())?;
            if crate::learning::mistakes::normalize_error_type(et).is_none() {
                return Err(format!("Schema 'mistake_classification_v1' invalid error_type: {et}"));
            }
            Ok(val)
        }
        Some("flashcards_v1") => {
            let parsed: FlashcardsEnvelope = serde_json::from_value(val.clone())
                .map_err(|e| format!("Schema 'flashcards_v1' mismatch: {e}"))?;
            if parsed.flashcards.is_empty() {
                return Err("flashcards array cannot be empty".to_string());
            }
            for (i, card) in parsed.flashcards.iter().enumerate() {
                if card.front.trim().is_empty() {
                    return Err(format!("flashcards[{i}].front cannot be empty"));
                }
                if card.back.trim().is_empty() {
                    return Err(format!("flashcards[{i}].back cannot be empty"));
                }
            }
            Ok(val)
        }
        Some(other) => {
            if !val.is_object() && !val.is_array() {
                return Err(format!(
                    "Expected JSON object or array for schema '{other}'"
                ));
            }
            Ok(val)
        }
        None => Ok(val),
    }
}

pub async fn execute_llm_step(
    state: &Arc<AppState>,
    task_id: &str,
    step_id: &str,
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let role_req = parse_model_role(step.role.as_deref())?;
    let prompt_tmpl_raw = step
        .prompt
        .as_deref()
        .ok_or_else(|| AppError::skill_invalid(format!("Step '{}' missing prompt", step.id)))?;
    let template_name = render_inline_template(env, prompt_tmpl_raw, ctx_val)?;
    let rendered = render_named_template(env, &template_name, ctx_val)?;
    let messages: Vec<ChatMessage> = split_system_user_messages(&rendered);

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), role_req)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
    let caps = provider.capabilities(&target.model);

    let out_fmt = step
        .output
        .as_ref()
        .map(|o| o.format.as_str())
        .unwrap_or("text");
    let schema = step.output.as_ref().and_then(|o| o.schema.as_deref());

    let (output_val, usage) = if out_fmt == "json" {
        let schema_owned = schema.map(ToOwned::to_owned);
        let (parsed_val, u) = complete_json_with_repair(
            provider.as_ref(),
            &target.model,
            &messages,
            caps.json,
            cancel,
            move |raw| validate_json_against_schema(schema_owned.as_deref(), raw),
        )
        .await?;
        (parsed_val, u)
    } else {
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: target.model.clone(),
                    messages,
                    json_mode: false,
                    temperature: Some(0.3),
                    max_tokens: None,
                },
                cancel.clone(),
            )
            .await?;
        let u = resp.usage.unwrap_or_default();
        (serde_json::json!({ "text": resp.content }), u)
    };

    let now = now_millis();
    let cost_cny = providers::estimate_usage_cost_cny(
        Some(target.config.kind.as_str()),
        &target.model,
        usage.prompt_tokens,
        usage.completion_tokens,
        now,
    );

    if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::record_usage_for_task(
            &conn,
            &target.config.id,
            &target.model,
            target.role,
            &usage,
            Some(task_id),
            Some(step_id),
        )?;
    }

    Ok((output_val, usage, cost_cny))
}

pub fn execute_validate_step(
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let from_expr = step
        .with
        .get("from")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::skill_invalid(format!("Validate step '{}' missing 'from'", step.id)))?;
    let schema = step.with.get("schema").and_then(|v| v.as_str());

    // Resolve value directly from context if `from` references `{{ step.output }}`
    let resolved_val = resolve_ctx_ref(from_expr, ctx_val);
    let raw_str = match resolved_val {
        Some(serde_json::Value::String(s)) => s,
        Some(other) => serde_json::to_string(&other)?,
        None => render_inline_template(env, from_expr, ctx_val)?,
    };

    validate_json_against_schema(schema, &raw_str).map_err(AppError::json_invalid)
}

pub fn execute_render_step(
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<serde_json::Value> {
    let rendered = if let Some(tmpl_src) = step.with.get("template").and_then(|v| v.as_str()) {
        render_inline_template(env, tmpl_src, ctx_val)?
    } else if let Some(prompt_raw) = step.prompt.as_deref() {
        let name = render_inline_template(env, prompt_raw, ctx_val)?;
        render_named_template(env, &name, ctx_val)?
    } else {
        return Err(AppError::skill_invalid(format!(
            "Render step '{}' must define 'with.template' or 'prompt'",
            step.id
        )));
    };
    Ok(serde_json::json!({ "text": rendered }))
}

fn mime_for_image_path(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "image/png",
    }
}

pub async fn execute_vision_step(
    state: &Arc<AppState>,
    task_id: &str,
    step_id: &str,
    step: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let mut image_paths: Vec<String> = Vec::new();
    if let Some(p) = step.with.get("image_path").and_then(|v| v.as_str()) {
        let rendered = render_inline_template(env, p, ctx_val)?;
        if !rendered.trim().is_empty() {
            image_paths.push(rendered.trim().to_string());
        }
    }
    if let Some(arr) = step.with.get("image_paths").and_then(|v| v.as_array()) {
        for v in arr {
            if let Some(s) = v.as_str() {
                let rendered = render_inline_template(env, s, ctx_val)?;
                if !rendered.trim().is_empty() {
                    image_paths.push(rendered.trim().to_string());
                }
            }
        }
    }
    if image_paths.is_empty() {
        return Err(AppError::invalid_input(format!(
            "Vision step '{}' has no image_path(s)",
            step.id
        )));
    }

    let instruction = if let Some(prompt_raw) = step.prompt.as_deref() {
        let name = render_inline_template(env, prompt_raw, ctx_val)?;
        render_named_template(env, &name, ctx_val)?
    } else if let Some(instr) = step.with.get("instruction").and_then(|v| v.as_str()) {
        render_inline_template(env, instr, ctx_val)?
    } else {
        "Analyze the attached image(s) carefully and extract all text, formulas, and concepts."
            .to_string()
    };

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Vision)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());

    let mut parts = vec![VisionContentPart::Text { text: instruction }];
    for img_path in image_paths {
        let bytes = tokio::fs::read(&img_path).await.map_err(|e| {
            AppError::file_not_found(&format!("{img_path} ({e})"))
        })?;
        let mime = mime_for_image_path(&img_path);
        let url = format!("data:{mime};base64,{}", STANDARD.encode(&bytes));
        parts.push(VisionContentPart::ImageUrl {
            image_url: ImageUrlDetail { url },
        });
    }

    let messages = vec![MultimodalMessage {
        role: ChatRole::User,
        content: MultimodalContent::Parts(parts),
    }];

    let resp = provider
        .complete_multimodal(
            MultimodalCompletionRequest {
                model: target.model.clone(),
                messages,
                temperature: Some(0.2),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await?;

    let usage = resp.usage.unwrap_or_default();
    let now = now_millis();
    let cost_cny = providers::estimate_usage_cost_cny(
        Some(target.config.kind.as_str()),
        &target.model,
        usage.prompt_tokens,
        usage.completion_tokens,
        now,
    );

    if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        providers::record_usage_for_task(
            &conn,
            &target.config.id,
            &target.model,
            target.role,
            &usage,
            Some(task_id),
            Some(step_id),
        )?;
    }

    Ok((serde_json::json!({ "text": resp.content }), usage, cost_cny))
}

fn consolidate_kp_items(items: Vec<KnowledgePointPayloadItem>) -> KnowledgePointsEnvelope {
    let mut merged: Vec<KnowledgePointPayloadItem> = Vec::new();
    let mut index_by_norm: HashMap<String, usize> = HashMap::new();

    for kp in items {
        let norm = kp.title.trim().to_lowercase();
        if norm.is_empty() {
            continue;
        }
        if let Some(&idx) = index_by_norm.get(&norm) {
            let existing = &mut merged[idx];
            if existing.summary.trim().is_empty() && !kp.summary.trim().is_empty() {
                existing.summary = kp.summary;
            }
            existing.difficulty = existing.difficulty.max(kp.difficulty).clamp(1, 5);
            existing.importance = existing.importance.max(kp.importance).clamp(1, 5);
            for t in kp.tags {
                if !existing.tags.contains(&t) {
                    existing.tags.push(t);
                }
            }
            for cid in kp.chunk_ids {
                if !existing.chunk_ids.contains(&cid) {
                    existing.chunk_ids.push(cid);
                }
            }
            for p in kp.prerequisites {
                if !existing.prerequisites.contains(&p) {
                    existing.prerequisites.push(p);
                }
            }
        } else {
            index_by_norm.insert(norm, merged.len());
            let mut clean = kp;
            clean.difficulty = clean.difficulty.clamp(1, 5);
            clean.importance = clean.importance.clamp(1, 5);
            merged.push(clean);
        }
    }

    KnowledgePointsEnvelope {
        knowledge_points: merged,
    }
}

pub struct ReduceInputs<'a> {
    pub task_id: &'a str,
    pub step_id: &'a str,
    pub step: &'a SkillStepDef,
    pub map_outputs: &'a [serde_json::Value],
    pub env: &'a minijinja::Environment<'a>,
    pub base_ctx: &'a serde_json::Value,
}

pub async fn execute_reduce_step(
    state: &Arc<AppState>,
    input: ReduceInputs<'_>,
    cancel: &CancellationToken,
) -> AppResult<(serde_json::Value, Usage, f64)> {
    let ReduceInputs {
        task_id,
        step_id,
        step,
        map_outputs,
        env,
        base_ctx,
    } = input;
    let mode = step
        .with
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("concat");

    if mode == "knowledge_points" {
        let mut all_kps: Vec<KnowledgePointPayloadItem> = Vec::new();
        for item_out in map_outputs {
            let candidate = item_out.get("output").unwrap_or(item_out);
            if let Ok(env_kps) = serde_json::from_value::<KnowledgePointsEnvelope>(candidate.clone()) {
                all_kps.extend(env_kps.knowledge_points);
            }
        }

        if map_outputs.len() <= 1 {
            let consolidated = consolidate_kp_items(all_kps);
            return Ok((
                serde_json::to_value(consolidated)?,
                Usage::default(),
                0.0,
            ));
        }

        if let Some(prompt_raw) = step
            .prompt
            .as_deref()
            .or_else(|| step.with.get("prompt").and_then(|v| v.as_str()))
        {
            let mut reduce_ctx = base_ctx.clone();
            if let Some(obj) = reduce_ctx.as_object_mut() {
                obj.insert(
                    "batches_json".to_string(),
                    serde_json::Value::String(serde_json::to_string_pretty(&all_kps)?),
                );
            }
            let template_name = render_inline_template(env, prompt_raw, &reduce_ctx)?;
            let rendered = render_named_template(env, &template_name, &reduce_ctx)?;
            let messages = split_system_user_messages(&rendered);

            let target = {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?
            };
            let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
            let caps = provider.capabilities(&target.model);
            let schema = step.with.get("schema").and_then(|v| v.as_str()).map(ToOwned::to_owned);

            let (parsed_val, usage) = complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                cancel,
                move |raw| validate_json_against_schema(schema.as_deref(), raw),
            )
            .await?;

            let now = now_millis();
            let cost_cny = providers::estimate_usage_cost_cny(
                Some(target.config.kind.as_str()),
                &target.model,
                usage.prompt_tokens,
                usage.completion_tokens,
                now,
            );
            if usage.prompt_tokens > 0 || usage.completion_tokens > 0 {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                providers::record_usage_for_task(
                    &conn,
                    &target.config.id,
                    &target.model,
                    target.role,
                    &usage,
                    Some(task_id),
                    Some(step_id),
                )?;
            }

            return Ok((parsed_val, usage, cost_cny));
        }

        let consolidated = consolidate_kp_items(all_kps);
        return Ok((
            serde_json::to_value(consolidated)?,
            Usage::default(),
            0.0,
        ));
    }

    let separator = step
        .with
        .get("separator")
        .and_then(|v| v.as_str())
        .unwrap_or("\n\n---\n\n");

    let mut sections_md: Vec<String> = Vec::new();
    for item_out in map_outputs {
        let text_opt = item_out
            .get("output")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(txt) = text_opt {
            sections_md.push(txt);
        }
    }

    let merged = sections_md.join(separator);
    Ok((
        serde_json::json!({ "text": merged }),
        Usage::default(),
        0.0,
    ))
}

pub fn resolve_ctx_ref(expr: &str, ctx: &serde_json::Value) -> Option<serde_json::Value> {
    let trimmed = expr.trim();
    let inner = trimmed
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
        .map(str::trim)
        .unwrap_or(trimmed);

    for candidate in inner.split(" or ").map(str::trim) {
        let mut cur = ctx;
        let mut ok = true;
        for part in candidate.split('.') {
            if let Some(next) = cur.get(part) {
                cur = next;
            } else {
                ok = false;
                break;
            }
        }
        if ok && !cur.is_null() {
            if let Some(s) = cur.as_str()
                && s.trim().is_empty()
            {
                continue;
            }
            return Some(cur.clone());
        }
    }
    None
}

pub fn persist_knowledge_points(
    conn: &mut Connection,
    task_id: &str,
    scope: &ScopeContext,
    payload: &KnowledgePointsEnvelope,
) -> AppResult<usize> {
    let now = now_millis();
    let tx = conn.transaction()?;

    let mut title_to_id: HashMap<String, String> = HashMap::new();
    if let Some(ref cid) = scope.course_id {
        let mut existing_stmt = tx.prepare(
            "SELECT kp.id, kp.title
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        let rows = existing_stmt.query_map([cid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            let (id, title) = r?;
            title_to_id.insert(title.trim().to_lowercase(), id);
        }
    }

    let mut persisted_kps: Vec<(String, Vec<String>)> = Vec::new();
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for knowledge points"))?;

    for item in &payload.knowledge_points {
        let clean_title = item.title.trim();
        if clean_title.is_empty() {
            continue;
        }

        // Resolve valid chunk IDs and infer material_id / section_id / course_id.
        let mut valid_chunk_ids: Vec<String> = Vec::new();
        let mut inferred_material_id = scope.material_id.clone();
        let mut inferred_section_id: Option<String> = None;
        let mut inferred_course_id = default_course_id.clone();

        for raw_cid in &item.chunk_ids {
            let cid = raw_cid.trim();
            if cid.is_empty() {
                continue;
            }
            let row: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT c.material_id, c.section_id, m.course_id
                     FROM chunk c
                     JOIN material m ON m.id = c.material_id
                     WHERE c.id = ?1 AND m.deleted_at IS NULL",
                    [cid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((mid, sid, course)) = row {
                if !valid_chunk_ids.contains(&cid.to_string()) {
                    valid_chunk_ids.push(cid.to_string());
                }
                if inferred_material_id.is_none() {
                    inferred_material_id = Some(mid);
                }
                if inferred_section_id.is_none() {
                    inferred_section_id = Some(sid);
                }
                inferred_course_id = course;
            }
        }

        if let Some(ref explicit_sec) = item.section_id {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM section WHERE id = ?1)",
                [explicit_sec.trim()],
                |r| r.get(0),
            )?;
            if exists {
                inferred_section_id = Some(explicit_sec.trim().to_string());
            }
        }

        let difficulty = item.difficulty.clamp(1, 5);
        let importance = item.importance.clamp(1, 5);
        let tags_json = serde_json::to_string(&item.tags)?;
        let norm_title = clean_title.to_lowercase();

        let existing_id: Option<String> = tx
            .query_row(
                "SELECT id FROM knowledge_point
                 WHERE course_id = ?1
                   AND COALESCE(material_id, '') = COALESCE(?2, '')
                   AND lower(trim(title)) = ?3
                   AND deleted_at IS NULL
                 LIMIT 1",
                params![&inferred_course_id, &inferred_material_id, &norm_title],
                |r| r.get(0),
            )
            .optional()?;

        let kp_id = match existing_id {
            Some(id) => {
                tx.execute(
                    "UPDATE knowledge_point
                     SET title = ?1, summary = ?2, difficulty = ?3, importance = ?4,
                         tags_json = ?5, section_id = COALESCE(?6, section_id),
                         source_task_id = ?7, updated_at = ?8
                     WHERE id = ?9",
                    params![
                        clean_title,
                        item.summary.trim(),
                        difficulty,
                        importance,
                        tags_json,
                        inferred_section_id,
                        task_id,
                        now,
                        &id
                    ],
                )?;
                id
            }
            None => {
                let id = Uuid::now_v7().to_string();
                tx.execute(
                    "INSERT INTO knowledge_point (
                        id, course_id, material_id, section_id, title, summary,
                        difficulty, importance, tags_json, source_task_id,
                        created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
                    params![
                        &id,
                        &inferred_course_id,
                        &inferred_material_id,
                        &inferred_section_id,
                        clean_title,
                        item.summary.trim(),
                        difficulty,
                        importance,
                        tags_json,
                        task_id,
                        now
                    ],
                )?;
                id
            }
        };

        for chunk_id in valid_chunk_ids {
            tx.execute(
                "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance)
                 VALUES (?1, ?2, 1.0)
                 ON CONFLICT(kp_id, chunk_id) DO NOTHING",
                params![&kp_id, &chunk_id],
            )?;
        }

        title_to_id.insert(norm_title, kp_id.clone());
        persisted_kps.push((kp_id, item.prerequisites.clone()));
    }

    for (kp_id, prereqs) in persisted_kps {
        for prereq_title in prereqs {
            let norm = prereq_title.trim().to_lowercase();
            if let Some(prereq_id) = title_to_id.get(&norm)
                && prereq_id != &kp_id
            {
                tx.execute(
                    "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength)
                     VALUES (?1, ?2, 1.0)
                     ON CONFLICT(kp_id, prereq_kp_id) DO NOTHING",
                    params![&kp_id, prereq_id],
                )?;
            }
        }
    }

    let count = title_to_id.len();
    tx.commit()?;
    Ok(count)
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    stage: &str,
    output_type: &str,
    title: &str,
    content_md: &str,
    out_lang: &str,
    detail_tier: Option<&str>,
    scope: &ScopeContext,
) -> AppResult<String> {
    let now = now_millis();
    let artifact_id = Uuid::now_v7().to_string();
    let normalized_md = crate::export::preprocess::normalize_knowstar_markdown(content_md);
    let cited_ids = extract_citation_chunk_ids(&normalized_md);
    let metadata_json = serde_json::to_string(&serde_json::json!({
        "citedChunkIds": cited_ids,
        "citationCount": cited_ids.len(),
    }))?;

    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            &artifact_id,
            &scope.course_id,
            &scope.material_id,
            &scope.plan_id,
            task_id,
            skill_id,
            stage,
            output_type,
            title,
            &normalized_md,
            out_lang,
            detail_tier,
            metadata_json,
            now
        ],
    )?;

    let mut ord = 0i64;
    let mut seen_secs = HashSet::new();
    for sec in &scope.sections {
        for sid in &sec.section_ids {
            if sid.starts_with("__all__:") || !seen_secs.insert(sid.clone()) {
                continue;
            }
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM section WHERE id = ?1)",
                [sid],
                |r| r.get(0),
            )?;
            if exists {
                tx.execute(
                    "INSERT INTO artifact_section (artifact_id, section_id, ord)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(artifact_id, section_id) DO NOTHING",
                    params![&artifact_id, sid, ord],
                )?;
                ord += 1;
            }
        }
    }

    tx.commit()?;
    Ok(artifact_id)
}

pub fn persist_questions_from_skill(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    scope: &ScopeContext,
    payload: &QuestionsEnvelope,
) -> AppResult<usize> {
    let ids = persist_questions_from_skill_returning_ids(conn, task_id, skill_id, scope, payload)?;
    Ok(ids.len())
}

pub fn persist_questions_from_skill_returning_ids(
    conn: &mut Connection,
    task_id: &str,
    skill_id: &str,
    scope: &ScopeContext,
    payload: &QuestionsEnvelope,
) -> AppResult<Vec<String>> {
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for questions"))?;

    let default_material_id = scope.material_id.clone().or_else(|| {
        if scope.materials.len() == 1 {
            Some(scope.materials[0].0.clone())
        } else {
            None
        }
    });
    let default_section_id = if scope.sections.len() == 1 && !scope.sections[0].is_virtual {
        Some(scope.sections[0].id.clone())
    } else {
        None
    };

    let source = match skill_id {
        "ks.preview.diagnostic-quiz" => "diagnostic",
        "ks.practice.parse-exam" => "exam_import",
        "ks.mistakes.variant" => "variant",
        _ => "ai",
    };

    let now = now_millis();
    let tx = conn.transaction()?;

    let mut material_to_course: HashMap<String, String> = HashMap::new();
    for (mid, cid, _, _, _) in &scope.materials {
        material_to_course.insert(mid.clone(), cid.clone());
    }

    let mut scope_course_ids: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_course_ids.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_course_ids.push(cid.clone());
        }
    }
    if seen_courses.insert(default_course_id.clone()) {
        scope_course_ids.push(default_course_id.clone());
    }

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut kp_to_material: HashMap<String, Option<String>> = HashMap::new();
    let mut kp_to_course: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title, kp.material_id, kp.course_id
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_course_ids {
            let rows = stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for r in rows {
                let (id, title, mat_id, kp_course_id) = r?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert_with(|| id.clone());
                kp_to_material.insert(id.clone(), mat_id);
                kp_to_course.insert(id, kp_course_id);
            }
        }
    }

    let mut inserted_ids = Vec::new();
    for item in &payload.questions {
        let stem = crate::export::preprocess::normalize_knowstar_markdown(item.stem.trim());
        if stem.trim().is_empty() {
            continue;
        }
        let kind = normalize_question_kind(&item.kind).unwrap_or("short_answer");
        let difficulty = normalize_question_difficulty(&item.difficulty).unwrap_or("basic");
        let normalized_options: Vec<String> = item
            .options
            .iter()
            .map(|o| crate::export::preprocess::normalize_knowstar_markdown(o.trim()))
            .collect();
        let options_json = serde_json::to_string(&normalized_options)?;
        let tags_json = serde_json::to_string(&item.tags)?;
        let normalized_answer =
            crate::export::preprocess::normalize_knowstar_markdown(item.answer_key.trim());
        let normalized_rubric = item
            .rubric
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);
        let normalized_explanation = item
            .explanation
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);

        let (resolved_sec_id, sec_material_id) =
            match item.section_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(sid) => {
                    let mat_id: Option<String> = tx
                        .query_row(
                            "SELECT material_id FROM section WHERE id = ?1",
                            [sid],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(mid) = mat_id {
                        (Some(sid.to_string()), Some(mid))
                    } else {
                        (default_section_id.clone(), None)
                    }
                }
                None => (default_section_id.clone(), None),
            };

        let mut linked_kps: Vec<String> = Vec::new();
        if let Some(ref single_kp) = item.kp_id {
            let trimmed = single_kp.trim().to_string();
            if valid_kp_ids.contains(&trimmed) && !linked_kps.contains(&trimmed) {
                linked_kps.push(trimmed);
            }
        }
        for kp in &item.kp_ids {
            let trimmed = kp.trim().to_string();
            if valid_kp_ids.contains(&trimmed) && !linked_kps.contains(&trimmed) {
                linked_kps.push(trimmed);
            }
        }
        if linked_kps.is_empty()
            && let Some(ref ktitle) = item.kp_title
            && let Some(matched) = title_to_kp.get(&ktitle.trim().to_lowercase())
        {
            linked_kps.push(matched.clone());
        }

        let resolved_material_id = default_material_id
            .clone()
            .or(sec_material_id)
            .or_else(|| {
                resolved_sec_id.as_ref().and_then(|sid| {
                    scope
                        .sections
                        .iter()
                        .find(|s| &s.id == sid)
                        .map(|s| s.material_id.clone())
                })
            })
            .or_else(|| {
                linked_kps
                    .iter()
                    .find_map(|kid| kp_to_material.get(kid).and_then(|m| m.clone()))
            });

        let resolved_course_id = scope
            .course_id
            .clone()
            .or_else(|| {
                resolved_material_id
                    .as_ref()
                    .and_then(|mid| material_to_course.get(mid).cloned())
            })
            .or_else(|| {
                linked_kps
                    .iter()
                    .find_map(|kid| kp_to_course.get(kid).cloned())
            })
            .unwrap_or_else(|| default_course_id.clone());

        let q_id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO question (
                id, course_id, material_id, section_id, source, kind, difficulty,
                stem, options_json, answer_key, rubric, explanation, tags_json,
                source_task_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
            params![
                &q_id,
                &resolved_course_id,
                &resolved_material_id,
                &resolved_sec_id,
                source,
                kind,
                difficulty,
                stem.trim(),
                options_json,
                normalized_answer.trim(),
                normalized_rubric.as_deref(),
                normalized_explanation.as_deref(),
                tags_json,
                task_id,
                now,
            ],
        )?;

        for kp_id in linked_kps {
            tx.execute(
                "INSERT INTO question_kp (question_id, kp_id, weight)
                 VALUES (?1, ?2, 1.0)
                 ON CONFLICT(question_id, kp_id) DO NOTHING",
                params![&q_id, &kp_id],
            )?;
        }

        inserted_ids.push(q_id);
    }

    tx.commit()?;
    Ok(inserted_ids)
}

pub fn persist_mistake_classification(
    conn: &mut Connection,
    scope: &ScopeContext,
    mistake_id_hint: Option<&str>,
    val: &serde_json::Value,
) -> AppResult<usize> {
    let items: Vec<MistakeClassificationItem> = if val.get("classifications").is_some() {
        let env: MistakeClassificationEnvelope = serde_json::from_value(val.clone())?;
        env.classifications
    } else {
        let single: MistakeClassificationItem = serde_json::from_value(val.clone())?;
        vec![single]
    };

    let now = now_millis();
    let tx = conn.transaction()?;

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut scope_courses: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_courses.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_courses.push(cid.clone());
        }
    }
    if let Some(ref pid) = scope.plan_id {
        let mut p_stmt = tx.prepare(
            "SELECT DISTINCT m.course_id
             FROM plan_material pm
             JOIN material m ON m.id = pm.material_id
             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL",
        )?;
        for row in p_stmt.query_map([pid], |r| r.get::<_, String>(0))? {
            let cid = row?;
            if seen_courses.insert(cid.clone()) {
                scope_courses.push(cid);
            }
        }
    }
    if !scope_courses.is_empty() {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_courses {
            for row in
                stmt.query_map([cid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            {
                let (id, title) = row?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert(id);
            }
        }
    }

    let mut updated = 0usize;
    for item in items {
        let target_id = item
            .mistake_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| mistake_id_hint.map(str::trim).filter(|s| !s.is_empty()));
        let Some(mid) = target_id else {
            continue;
        };

        let norm_type = crate::learning::mistakes::normalize_error_type(&item.error_type)
            .unwrap_or("knowledge_gap");
        let reason = item
            .error_reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);
        let diag = item
            .diagnosis
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::export::preprocess::normalize_knowstar_markdown);

        let resolved_kp = item
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty() && valid_kp_ids.contains(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                item.kp_title
                    .as_deref()
                    .and_then(|t| title_to_kp.get(&t.trim().to_lowercase()).cloned())
            });

        let changed = tx.execute(
            "UPDATE mistake
             SET error_type = ?1,
                 error_reason = COALESCE(?2, error_reason),
                 diagnosis = COALESCE(?3, diagnosis),
                 kp_id = COALESCE(?4, kp_id),
                 status = CASE WHEN status = 'open' THEN 'reviewed' ELSE status END,
                 updated_at = ?5
             WHERE id = ?6 AND deleted_at IS NULL",
            params![norm_type, reason, diag, resolved_kp, now, mid],
        )?;
        if changed > 0 {
            updated += 1;
        }
    }

    tx.commit()?;
    Ok(updated)
}

pub fn persist_flashcards_from_skill(
    conn: &mut Connection,
    task_id: &str,
    scope: &ScopeContext,
    out_lang: &str,
    payload: &FlashcardsEnvelope,
) -> AppResult<usize> {
    let default_course_id = scope
        .course_id
        .clone()
        .or_else(|| scope.materials.first().map(|m| m.1.clone()))
        .ok_or_else(|| AppError::invalid_input("Cannot resolve courseId for flashcards"))?;

    let now = now_millis();
    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let tx = conn.transaction()?;

    let mut title_to_kp: HashMap<String, String> = HashMap::new();
    let mut valid_kp_ids: HashSet<String> = HashSet::new();
    let mut kp_to_course: HashMap<String, String> = HashMap::new();

    let mut scope_courses: Vec<String> = Vec::new();
    let mut seen_courses: HashSet<String> = HashSet::new();
    if let Some(ref cid) = scope.course_id
        && seen_courses.insert(cid.clone())
    {
        scope_courses.push(cid.clone());
    }
    for (_, cid, _, _, _) in &scope.materials {
        if seen_courses.insert(cid.clone()) {
            scope_courses.push(cid.clone());
        }
    }
    if seen_courses.insert(default_course_id.clone()) {
        scope_courses.push(default_course_id.clone());
    }

    {
        let mut stmt = tx.prepare(
            "SELECT kp.id, kp.title, kp.course_id
             FROM knowledge_point kp
             LEFT JOIN material km ON km.id = kp.material_id
             WHERE kp.course_id = ?1
               AND kp.deleted_at IS NULL
               AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
        )?;
        for cid in &scope_courses {
            for row in stmt.query_map([cid], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (id, title, kcid) = row?;
                valid_kp_ids.insert(id.clone());
                title_to_kp
                    .entry(title.trim().to_lowercase())
                    .or_insert_with(|| id.clone());
                kp_to_course.insert(id, kcid);
            }
        }
    }

    let mut inserted = 0usize;
    for item in &payload.flashcards {
        let front = crate::export::preprocess::normalize_knowstar_markdown(item.front.trim());
        let back_base = crate::export::preprocess::normalize_knowstar_markdown(item.back.trim());
        if front.trim().is_empty() || back_base.trim().is_empty() {
            continue;
        }

        let mut back = back_base;
        if let Some(ref hint) = item.hint
            && !hint.trim().is_empty()
        {
            let norm_hint = crate::export::preprocess::normalize_knowstar_markdown(hint.trim());
            back.push_str(&format!(
                "\n\n> **{}**: {}",
                if is_zh { "提示" } else { "Hint" },
                norm_hint.trim()
            ));
        }

        let mut cite_tokens = Vec::new();
        for raw_cid in &item.citations {
            let cid = raw_cid.trim();
            if cid.is_empty() {
                continue;
            }
            if let Ok(Some(page)) = tx
                .query_row(
                    "SELECT page_start FROM chunk WHERE id = ?1",
                    [cid],
                    |r| r.get::<_, i32>(0),
                )
                .optional()
            {
                cite_tokens.push(format!("[[cite:{cid}|p.{}]]", page.max(1)));
            }
        }
        if !cite_tokens.is_empty() {
            back.push_str(&format!(
                "\n\n{}: {}",
                if is_zh { "依据" } else { "Sources" },
                cite_tokens.join(" ")
            ));
        }

        let resolved_kp_id = item
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty() && valid_kp_ids.contains(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                item.kp_title
                    .as_deref()
                    .and_then(|t| title_to_kp.get(&t.trim().to_lowercase()).cloned())
            });

        let resolved_course_id = resolved_kp_id
            .as_ref()
            .and_then(|kid| kp_to_course.get(kid).cloned())
            .unwrap_or_else(|| default_course_id.clone());

        let mut tags: Vec<String> = item
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if tags.is_empty() {
            tags.push("review".to_string());
        }
        let tags_json = serde_json::to_string(&tags)?;

        let fc_id = Uuid::now_v7().to_string();
        let rc_id = Uuid::now_v7().to_string();

        tx.execute(
            "INSERT INTO flashcard (
                id, course_id, kp_id, front, back, tags_json, source_task_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                &fc_id,
                &resolved_course_id,
                &resolved_kp_id,
                front,
                &back,
                &tags_json,
                task_id,
                now,
            ],
        )?;

        tx.execute(
            "INSERT INTO review_card (
                id, course_id, flashcard_id, kp_id, front, back,
                state, reps, lapses, stability, difficulty, due_at, last_review_at,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'new', 0, 0, 0.0, 0.0, ?7, NULL, ?7, ?7)",
            params![
                &rc_id,
                &resolved_course_id,
                &fc_id,
                &resolved_kp_id,
                front,
                &back,
                now,
            ],
        )?;

        inserted += 1;
    }

    tx.commit()?;
    Ok(inserted)
}
