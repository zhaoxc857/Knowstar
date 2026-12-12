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
    ChatMessage, ChatProvider, ChatRole, ImageUrlDetail, ModelCaps, MultimodalCompletionRequest,
    MultimodalContent, MultimodalMessage, TextCompletionRequest, Usage, VisionContentPart,
};
use crate::providers::{self, ProviderConfig};
use crate::rag::chunker::estimate_tokens;
use crate::rag::search::{rag_search, rag_search_materials};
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
    #[serde(default)]
    pub paper_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScopeContext {
    pub scope_kind: String,
    pub course_id: Option<String>,
    pub material_id: Option<String>,
    pub plan_id: Option<String>,
    pub research_project_id: Option<String>,
    pub paper_id: Option<String>,
    pub paper_ids: Vec<String>,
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
    resolve_scope_context_with_options_and_papers(
        conn,
        scope_kind,
        scope_id,
        requested_section_ids,
        allow_empty_materials,
        None,
    )
}

pub fn resolve_scope_context_with_options_and_papers(
    conn: &Connection,
    scope_kind: &str,
    scope_id: &str,
    requested_section_ids: Option<&[String]>,
    allow_empty_materials: bool,
    requested_paper_ids: Option<&[String]>,
) -> AppResult<ScopeContext> {
    let scope_id = scope_id.trim();
    if scope_id.is_empty() {
        return Err(AppError::invalid_input("scopeId cannot be empty"));
    }

    let mut course_id: Option<String> = None;
    let mut material_id: Option<String> = None;
    let mut plan_id: Option<String> = None;
    let mut research_project_id: Option<String> = None;
    let mut paper_id: Option<String> = None;
    let mut paper_ids: Vec<String> = Vec::new();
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
        "paper" => {
            let paper = crate::research::research_paper_get(conn, scope_id)?;
            paper_id = Some(paper.id.clone());
            paper_ids.push(paper.id.clone());
            default_title = paper.title.clone();
            if let Some(ref mid) = paper.material_id {
                let row: Option<(String, String, i32, String)> = conn
                    .query_row(
                        "SELECT m.course_id, m.title, m.page_count, m.parse_status
                         FROM material m
                         JOIN course c ON c.id = m.course_id
                         WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                if let Some((cid, mtitle, pc, parse_status)) = row
                    && parse_status == "ready"
                {
                    course_id = Some(cid.clone());
                    material_id = Some(mid.clone());
                    materials.push((mid.clone(), cid, mtitle, pc, 0));
                }
            }
        }
        "research_project" => {
            let proj = crate::research::research_project_get(conn, scope_id)?;
            research_project_id = Some(proj.id.clone());
            default_title = proj.title;

            let mut stmt = conn.prepare(
                "SELECT rpp.paper_id
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                 ORDER BY rpp.added_at ASC",
            )?;
            let project_paper_ids: Vec<String> = stmt
                .query_map([scope_id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let project_set: HashSet<String> = project_paper_ids.iter().cloned().collect();

            let selected_papers: Vec<String> = match requested_paper_ids {
                Some(req_ids) if !req_ids.is_empty() => {
                    let mut seen = HashSet::new();
                    let mut out = Vec::new();
                    for raw in req_ids {
                        let pid = raw.trim();
                        if !pid.is_empty() && seen.insert(pid.to_string()) {
                            if project_set.contains(pid) {
                                out.push(pid.to_string());
                            } else {
                                // Validate paper exists; allow explicit selection even if not yet linked
                                let _ = crate::research::research_paper_get(conn, pid)?;
                                out.push(pid.to_string());
                            }
                        }
                    }
                    out
                }
                _ => project_paper_ids,
            };

            paper_ids = selected_papers.clone();
            let mut seen_mats = HashSet::new();
            for (idx, pid) in selected_papers.iter().enumerate() {
                if let Ok(p) = crate::research::research_paper_get(conn, pid)
                    && let Some(ref mid) = p.material_id
                    && seen_mats.insert(mid.clone())
                {
                    let row: Option<(String, String, i32, String)> = conn
                        .query_row(
                            "SELECT m.course_id, m.title, m.page_count, m.parse_status
                             FROM material m
                             JOIN course c ON c.id = m.course_id
                             WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                            [mid],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    if let Some((cid, mtitle, pc, parse_status)) = row
                        && parse_status == "ready"
                    {
                        materials.push((mid.clone(), cid, mtitle, pc, idx as i64));
                    }
                }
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
                scope_kind: scope_kind.to_string(),
                course_id,
                material_id,
                plan_id,
                research_project_id,
                paper_id,
                paper_ids,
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
                    paper_id: None,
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
                        paper_id: None,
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
                    paper_id: None,
                });
            }
        }
    }

    if sections.is_empty() {
        if allow_empty_materials || scope_kind == "mistake" {
            return Ok(ScopeContext {
                scope_kind: scope_kind.to_string(),
                course_id,
                material_id,
                plan_id,
                research_project_id,
                paper_id,
                paper_ids,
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
        scope_kind: scope_kind.to_string(),
        course_id,
        material_id,
        plan_id,
        research_project_id,
        paper_id,
        paper_ids,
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

/// Materializes one `ScopeSectionItem` per paper in `scope.paper_ids` for `Map` steps with
/// `over: "papers"`. Supports both full-text PDF papers (ready linked material) and
/// metadata/abstract/TLDR-only papers (`material_id == ""`).
pub fn build_paper_map_items(
    conn: &Connection,
    scope: &ScopeContext,
) -> AppResult<Vec<ScopeSectionItem>> {
    let mat_lookup: HashMap<&str, (&str, i32)> = scope
        .materials
        .iter()
        .map(|(mid, cid, _, page_count, _)| (mid.as_str(), (cid.as_str(), *page_count)))
        .collect();

    let mut items = Vec::with_capacity(scope.paper_ids.len());
    for (idx, pid) in scope.paper_ids.iter().enumerate() {
        let paper = crate::research::research_paper_get(conn, pid)?;
        if let Some(ref mid) = paper.material_id
            && let Some(&(cid, page_count)) = mat_lookup.get(mid.as_str())
        {
            let est = estimate_material_tokens(conn, mid)?;
            items.push(ScopeSectionItem {
                id: format!("__paper__:{}", paper.id),
                material_id: mid.clone(),
                material_title: paper.title.clone(),
                course_id: cid.to_string(),
                material_ord: idx as i64,
                ord: idx as i64,
                title: paper.title.clone(),
                page_start: 1,
                page_end: page_count.max(1),
                is_virtual: true,
                section_ids: Vec::new(),
                est_tokens: est,
                paper_id: Some(paper.id),
            });
        } else {
            let meta_chars = paper.title.len()
                + paper.abstract_text.as_deref().map_or(0, str::len)
                + paper.tldr_json.as_deref().map_or(0, str::len)
                + paper.repro_checklist_json.as_deref().map_or(0, str::len);
            let est = (meta_chars / 3).max(160);
            items.push(ScopeSectionItem {
                id: format!("__paper__:{}", paper.id),
                material_id: String::new(),
                material_title: paper.title.clone(),
                course_id: String::new(),
                material_ord: idx as i64,
                ord: idx as i64,
                title: paper.title.clone(),
                page_start: 1,
                page_end: 1,
                is_virtual: true,
                section_ids: Vec::new(),
                est_tokens: est,
                paper_id: Some(paper.id),
            });
        }
    }

    Ok(items)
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

fn map_retrieved_chunk_row(
    r: &rusqlite::Row<'_>,
    mat_ord_map: &HashMap<String, i64>,
) -> rusqlite::Result<RetrievedChunk> {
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
}

fn interleave_balanced_chunks(
    mut chunks: Vec<RetrievedChunk>,
    limit: Option<usize>,
) -> Vec<RetrievedChunk> {
    if chunks.len() <= 1 {
        return chunks;
    }
    let target_len = match limit {
        Some(0) => return chunks,
        Some(n) if chunks.len() <= n => return chunks,
        Some(n) => n,
        None => chunks.len(),
    };

    chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    // Group by material -> section (preserving first-seen order).
    let mut mat_order: Vec<String> = Vec::new();
    let mut mat_sec_order: HashMap<String, Vec<String>> = HashMap::new();
    let mut buckets: HashMap<(String, String), std::collections::VecDeque<RetrievedChunk>> =
        HashMap::new();

    for c in chunks {
        if !mat_sec_order.contains_key(&c.material_id) {
            mat_order.push(c.material_id.clone());
            mat_sec_order.insert(c.material_id.clone(), Vec::new());
        }
        let sec_list = mat_sec_order.get_mut(&c.material_id).unwrap();
        if !buckets.contains_key(&(c.material_id.clone(), c.section_id.clone())) {
            sec_list.push(c.section_id.clone());
        }
        buckets
            .entry((c.material_id.clone(), c.section_id.clone()))
            .or_default()
            .push_back(c);
    }

    let mut mat_sec_cursor: HashMap<String, usize> =
        mat_order.iter().map(|m| (m.clone(), 0usize)).collect();
    let mut selected = Vec::with_capacity(target_len);

    while selected.len() < target_len {
        let mut progressed = false;
        for mid in &mat_order {
            if selected.len() >= target_len {
                break;
            }
            let Some(secs) = mat_sec_order.get(mid) else {
                continue;
            };
            if secs.is_empty() {
                continue;
            }
            let start_idx = *mat_sec_cursor.get(mid).unwrap_or(&0);
            for offset in 0..secs.len() {
                let idx = (start_idx + offset) % secs.len();
                let key = (mid.clone(), secs[idx].clone());
                if let Some(q) = buckets.get_mut(&key)
                    && let Some(chunk) = q.pop_front()
                {
                    selected.push(chunk);
                    mat_sec_cursor.insert(mid.clone(), (idx + 1) % secs.len());
                    progressed = true;
                    break;
                }
            }
        }
        if !progressed {
            break;
        }
    }

    selected
}

fn select_balanced_chunks(chunks: Vec<RetrievedChunk>, top_k: usize) -> Vec<RetrievedChunk> {
    if top_k == 0 || chunks.len() <= top_k {
        return chunks;
    }

    let mut selected = interleave_balanced_chunks(chunks, Some(top_k));
    selected.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });
    selected
}

fn expand_neighbors_batched(
    conn: &Connection,
    chunks: &mut Vec<RetrievedChunk>,
    mat_ord_map: &HashMap<String, i64>,
) -> AppResult<()> {
    if chunks.is_empty() {
        return Ok(());
    }
    let mut seen: HashSet<String> = chunks.iter().map(|c| c.id.clone()).collect();
    let mut ords_by_mat: HashMap<String, HashSet<i64>> = HashMap::new();
    for c in chunks.iter() {
        let entry = ords_by_mat.entry(c.material_id.clone()).or_default();
        if c.ord > 0 {
            entry.insert(c.ord - 1);
        }
        entry.insert(c.ord + 1);
    }

    for (mid, ords_set) in ords_by_mat {
        if ords_set.is_empty() {
            continue;
        }
        let ords: Vec<i64> = ords_set.into_iter().collect();
        for batch in ords.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.material_id = ? AND c.ord IN ({placeholders}) AND m.deleted_at IS NULL"
            );
            let mut bind: Vec<SqlValue> = Vec::with_capacity(1 + batch.len());
            bind.push(SqlValue::Text(mid.clone()));
            for &ord in batch {
                bind.push(SqlValue::Integer(ord));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                map_retrieved_chunk_row(r, mat_ord_map)
            })?;
            for r in rows {
                let nc = r?;
                if seen.insert(nc.id.clone()) {
                    chunks.push(nc);
                }
            }
        }
    }
    Ok(())
}

fn retrieve_kp_scoped_chunks(
    conn: &Connection,
    scope: &ScopeContext,
    kp_ids: &[String],
    top_k: usize,
    include_neighbors: bool,
) -> AppResult<Vec<RetrievedChunk>> {
    if kp_ids.is_empty() || scope.materials.is_empty() {
        return Ok(Vec::new());
    }
    let mat_ord_map: HashMap<String, i64> = scope
        .materials
        .iter()
        .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
        .collect();
    let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
    let kp_placeholders = vec!["?"; kp_ids.len()].join(", ");
    let mat_placeholders = vec!["?"; mat_ids.len()].join(", ");

    let sql = format!(
        "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                c.page_start, c.page_end, c.ord, c.text, kpc.kp_id
         FROM knowledge_point_chunk kpc
         JOIN chunk c ON c.id = kpc.chunk_id
         JOIN section s ON s.id = c.section_id
         JOIN material m ON m.id = c.material_id
         WHERE kpc.kp_id IN ({kp_placeholders})
           AND c.material_id IN ({mat_placeholders})
           AND m.deleted_at IS NULL
         ORDER BY kpc.relevance DESC, c.ord ASC"
    );
    let mut bind: Vec<SqlValue> = Vec::with_capacity(kp_ids.len() + mat_ids.len());
    for kid in kp_ids {
        bind.push(SqlValue::Text(kid.clone()));
    }
    for mid in &mat_ids {
        bind.push(SqlValue::Text(mid.clone()));
    }

    let mut chunks: Vec<RetrievedChunk> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut covered_kps: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let chunk = map_retrieved_chunk_row(r, &mat_ord_map)?;
            let kp_id: String = r.get(9)?;
            Ok((chunk, kp_id))
        })?;
        for r in rows {
            let (chunk, kp_id) = r?;
            covered_kps.insert(kp_id);
            if seen_ids.insert(chunk.id.clone()) {
                chunks.push(chunk);
            }
        }
    }

    // Fallback to knowledge_point.section_id chunks for KPs without knowledge_point_chunk rows.
    let missing_kps: Vec<String> = kp_ids
        .iter()
        .filter(|id| !covered_kps.contains(id.as_str()))
        .cloned()
        .collect();
    if !missing_kps.is_empty() {
        let m_kp_ph = vec!["?"; missing_kps.len()].join(", ");
        let sec_sql = format!(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.ord, c.text
             FROM knowledge_point kp
             JOIN chunk c ON c.section_id = kp.section_id
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             WHERE kp.id IN ({m_kp_ph})
               AND kp.deleted_at IS NULL
               AND c.material_id IN ({mat_placeholders})
               AND m.deleted_at IS NULL
             ORDER BY c.ord ASC"
        );
        let mut sec_bind: Vec<SqlValue> = Vec::with_capacity(missing_kps.len() + mat_ids.len());
        for kid in &missing_kps {
            sec_bind.push(SqlValue::Text(kid.clone()));
        }
        for mid in &mat_ids {
            sec_bind.push(SqlValue::Text(mid.clone()));
        }
        let mut stmt = conn.prepare(&sec_sql)?;
        let rows = stmt.query_map(params_from_iter(sec_bind), |r| {
            map_retrieved_chunk_row(r, &mat_ord_map)
        })?;
        for r in rows {
            let chunk = r?;
            if seen_ids.insert(chunk.id.clone()) {
                chunks.push(chunk);
            }
        }
    }

    if include_neighbors && !chunks.is_empty() && (top_k == 0 || chunks.len() < top_k) {
        expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
    }

    if top_k > 0 && chunks.len() > top_k {
        chunks = select_balanced_chunks(chunks, top_k);
    }

    Ok(chunks)
}

fn select_balanced_paper_chunks(mut chunks: Vec<RetrievedChunk>, top_k: usize) -> Vec<RetrievedChunk> {
    if top_k == 0 || chunks.len() <= top_k {
        return chunks;
    }

    let distinct_sections: HashSet<&str> = chunks.iter().map(|c| c.section_id.as_str()).collect();
    if distinct_sections.len() >= 2 {
        return select_balanced_chunks(chunks, top_k);
    }

    // Flat single-section PDF: stride-sample evenly from start to end so intro, methods,
    // experiments, and limitations/conclusion are all represented.
    chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });
    if top_k == 1 {
        return vec![chunks.remove(0)];
    }
    let total = chunks.len();
    let mut picked_indices = Vec::with_capacity(top_k);
    let mut used = HashSet::with_capacity(top_k);
    for slot in 0..top_k {
        let idx = (slot * (total - 1)) / (top_k - 1);
        if used.insert(idx) {
            picked_indices.push(idx);
        }
    }
    picked_indices.sort_unstable();
    picked_indices.into_iter().map(|i| chunks[i].clone()).collect()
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
        // Metadata-only paper item has no linked ready PDF material -> return empty cleanly.
        if sec_item.material_id.trim().is_empty() {
            return Ok(Vec::new());
        }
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
                    map_retrieved_chunk_row(r, &mat_ord_map)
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
                |r| map_retrieved_chunk_row(r, &mat_ord_map),
            )?;
            for r in rows {
                chunks.push(r?);
            }
        }

        if include_neighbors && !chunks.is_empty() {
            expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
        }

        chunks.sort_by(|a, b| {
            a.material_ord
                .cmp(&b.material_ord)
                .then_with(|| a.ord.cmp(&b.ord))
                .then_with(|| a.id.cmp(&b.id))
        });
        if top_k > 0 && chunks.len() > top_k {
            if sec_item.paper_id.is_some() {
                chunks = select_balanced_paper_chunks(chunks, top_k);
            } else {
                chunks.truncate(top_k);
            }
        }
        return Ok(chunks);
    }

    if scope.materials.is_empty() {
        return Ok(Vec::new());
    }

    // Honor scope.sections (e.g., scope_kind = "section" or explicit sectionIds).
    let explicit_sec_ids: Vec<String> = scope
        .sections
        .iter()
        .filter(|s| !s.is_virtual)
        .flat_map(|s| s.section_ids.iter().cloned())
        .collect();

    let mut allowed_sub_set: Option<HashSet<String>> = None;
    if !explicit_sec_ids.is_empty() {
        let sub_ids = expand_section_subtree(conn, &explicit_sec_ids)?;
        if !sub_ids.is_empty() {
            allowed_sub_set = Some(sub_ids.iter().cloned().collect());
            let mat_ids: Vec<String> = scope.materials.iter().map(|m| m.0.clone()).collect();
            let sec_ph = vec!["?"; sub_ids.len()].join(", ");
            let mat_ph = vec!["?"; mat_ids.len()].join(", ");
            let sql = format!(
                "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                        c.page_start, c.page_end, c.ord, c.text
                 FROM chunk c
                 JOIN section s ON s.id = c.section_id
                 JOIN material m ON m.id = c.material_id
                 WHERE c.section_id IN ({sec_ph})
                   AND c.material_id IN ({mat_ph})
                   AND m.deleted_at IS NULL
                 ORDER BY c.ord ASC"
            );
            let mut bind: Vec<SqlValue> = Vec::with_capacity(sub_ids.len() + mat_ids.len());
            for sid in sub_ids {
                bind.push(SqlValue::Text(sid));
            }
            for mid in mat_ids {
                bind.push(SqlValue::Text(mid));
            }
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(bind), |r| {
                map_retrieved_chunk_row(r, &mat_ord_map)
            })?;
            for r in rows {
                chunks.push(r?);
            }
        }
    }

    if chunks.is_empty() {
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
            map_retrieved_chunk_row(r, &mat_ord_map)
        })?;
        for r in rows {
            chunks.push(r?);
        }
    }

    if include_neighbors && !chunks.is_empty() && (top_k == 0 || chunks.len() < top_k) {
        expand_neighbors_batched(conn, &mut chunks, &mat_ord_map)?;
        if let Some(ref allowed_secs) = allowed_sub_set {
            chunks.retain(|c| allowed_secs.contains(&c.section_id));
        }
    }

    if top_k > 0 && chunks.len() > top_k {
        chunks = select_balanced_chunks(chunks, top_k);
    } else {
        chunks.sort_by(|a, b| {
            a.material_ord
                .cmp(&b.material_ord)
                .then_with(|| a.ord.cmp(&b.ord))
                .then_with(|| a.id.cmp(&b.id))
        });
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

    let kp_ids: Vec<String> = ctx_val
        .get("kpIds")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let has_kp_priority = item.is_none() && query_opt.is_none() && !kp_ids.is_empty();
    let mut chunks = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        if has_kp_priority {
            let mut kp_chunks =
                retrieve_kp_scoped_chunks(&conn, scope, &kp_ids, top_k, include_neighbors)?;
            if top_k == 0 || kp_chunks.len() < top_k {
                let backfill =
                    retrieve_chunks_sync(&conn, scope, None, top_k, include_neighbors)?;
                let mut seen: HashSet<String> = kp_chunks.iter().map(|c| c.id.clone()).collect();
                for c in backfill {
                    if seen.insert(c.id.clone()) {
                        kp_chunks.push(c);
                        if top_k > 0 && kp_chunks.len() >= top_k {
                            break;
                        }
                    }
                }
            }
            kp_chunks
        } else {
            retrieve_chunks_sync(&conn, scope, item, top_k, include_neighbors)?
        }
    };

    let mut has_rag_hits = false;
    let item_has_empty_material = item.is_some_and(|i| i.material_id.trim().is_empty());
    if let Some(query) = query_opt
        && !scope.materials.is_empty()
        && !item_has_empty_material
    {
        let (allowed_section_ids, virtual_page_bounds): (
            Option<HashSet<String>>,
            Option<(i32, i32)>,
        ) = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            if let Some(sec_item) = item {
                if !sec_item.is_virtual && !sec_item.section_ids.is_empty() {
                    let expanded = expand_section_subtree(&conn, &sec_item.section_ids)?;
                    if expanded.is_empty() {
                        (None, Some((sec_item.page_start, sec_item.page_end)))
                    } else {
                        (Some(expanded.into_iter().collect()), None)
                    }
                } else {
                    (None, Some((sec_item.page_start, sec_item.page_end)))
                }
            } else {
                let explicit_sec_ids: Vec<String> = scope
                    .sections
                    .iter()
                    .filter(|s| !s.is_virtual)
                    .flat_map(|s| s.section_ids.iter().cloned())
                    .collect();
                if explicit_sec_ids.is_empty() {
                    (None, None)
                } else {
                    let expanded = expand_section_subtree(&conn, &explicit_sec_ids)?;
                    if expanded.is_empty() {
                        (None, None)
                    } else {
                        (Some(expanded.into_iter().collect()), None)
                    }
                }
            }
        };

        let rag_fetch_limit = if allowed_section_ids.is_some() || virtual_page_bounds.is_some() {
            (top_k.max(8).saturating_mul(3) as u32).clamp(12, 50)
        } else {
            (top_k.max(1) as u32).clamp(1, 50)
        };

        let search_res = if scope.scope_kind == "research_project" {
            let scoped_mat_ids: Vec<String> = if let Some(sec_item) = item {
                vec![sec_item.material_id.clone()]
            } else {
                scope.materials.iter().map(|m| m.0.clone()).collect()
            };
            rag_search_materials(
                state,
                query,
                None,
                None,
                None,
                Some(scoped_mat_ids),
                Some(rag_fetch_limit),
            )
            .await
        } else {
            let mat_filter = item
                .map(|i| i.material_id.clone())
                .or_else(|| scope.material_id.clone());
            let plan_filter = if mat_filter.is_none() {
                scope.plan_id.clone()
            } else {
                None
            };
            let course_filter = if mat_filter.is_none() && plan_filter.is_none() {
                scope.course_id.clone()
            } else {
                None
            };

            rag_search(
                state,
                query,
                course_filter,
                mat_filter,
                plan_filter,
                Some(rag_fetch_limit),
            )
            .await
        };

        if let Ok(hits) = search_res
            && !hits.is_empty()
        {
            let mut hit_seen = HashSet::new();
            let hit_ids: Vec<String> = hits
                .into_iter()
                .map(|h| h.chunk_id)
                .filter(|id| hit_seen.insert(id.clone()))
                .collect();
            let allowed_mat_ids: Vec<String> = if let Some(sec_item) = item {
                vec![sec_item.material_id.clone()]
            } else {
                scope.materials.iter().map(|m| m.0.clone()).collect()
            };
            if !hit_ids.is_empty() && !allowed_mat_ids.is_empty() {
                let mat_ord_map: HashMap<String, i64> = scope
                    .materials
                    .iter()
                    .map(|(mid, _, _, _, ord)| (mid.clone(), *ord))
                    .collect();
                let mut rag_by_id: HashMap<String, RetrievedChunk> = HashMap::new();
                {
                    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                    let placeholders = vec!["?"; hit_ids.len()].join(", ");
                    let mat_ph = vec!["?"; allowed_mat_ids.len()].join(", ");
                    let sql = format!(
                        "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                                c.page_start, c.page_end, c.ord, c.text
                         FROM chunk c
                         JOIN section s ON s.id = c.section_id
                         JOIN material m ON m.id = c.material_id
                         WHERE c.id IN ({placeholders})
                           AND c.material_id IN ({mat_ph})
                           AND m.deleted_at IS NULL"
                    );
                    let mut bind: Vec<SqlValue> =
                        Vec::with_capacity(hit_ids.len() + allowed_mat_ids.len());
                    for hid in &hit_ids {
                        bind.push(SqlValue::Text(hid.clone()));
                    }
                    for mid in allowed_mat_ids {
                        bind.push(SqlValue::Text(mid));
                    }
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
                        let chunk = r?;
                        let in_sec = allowed_section_ids
                            .as_ref()
                            .is_none_or(|set| set.contains(&chunk.section_id));
                        let in_pages = virtual_page_bounds
                            .is_none_or(|(ps, pe)| chunk.page_end >= ps && chunk.page_start <= pe);
                        if in_sec && in_pages {
                            rag_by_id.insert(chunk.id.clone(), chunk);
                        }
                    }
                }
                let mut rag_chunks: Vec<RetrievedChunk> = hit_ids
                    .iter()
                    .filter_map(|id| rag_by_id.remove(id))
                    .collect();
                if !rag_chunks.is_empty() {
                    has_rag_hits = true;
                    if top_k > 0 && rag_chunks.len() > top_k {
                        rag_chunks.truncate(top_k);
                    }
                    let direct_ids: HashSet<String> =
                        rag_chunks.iter().map(|c| c.id.clone()).collect();

                    if include_neighbors && (top_k == 0 || rag_chunks.len() < top_k) {
                        let mut expanded = rag_chunks.clone();
                        {
                            let conn =
                                state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                            expand_neighbors_batched(&conn, &mut expanded, &mat_ord_map)?;
                        }
                        let mut neighbor_only: Vec<RetrievedChunk> = expanded
                            .into_iter()
                            .filter(|c| {
                                !direct_ids.contains(&c.id)
                                    && allowed_section_ids
                                        .as_ref()
                                        .is_none_or(|set| set.contains(&c.section_id))
                                    && virtual_page_bounds
                                        .is_none_or(|(ps, pe)| c.page_end >= ps && c.page_start <= pe)
                            })
                            .collect();
                        neighbor_only.sort_by(|a, b| {
                            a.material_ord
                                .cmp(&b.material_ord)
                                .then_with(|| a.ord.cmp(&b.ord))
                                .then_with(|| a.id.cmp(&b.id))
                        });
                        if top_k > 0 {
                            let rem = top_k.saturating_sub(rag_chunks.len());
                            neighbor_only.truncate(rem);
                        }
                        rag_chunks.extend(neighbor_only);
                    }

                    let rag_seen: HashSet<String> =
                        rag_chunks.iter().map(|c| c.id.clone()).collect();
                    let mut backfill: Vec<RetrievedChunk> = chunks
                        .into_iter()
                        .filter(|c| !rag_seen.contains(&c.id))
                        .collect();
                    if top_k == 0 {
                        if item.is_none() && !has_kp_priority && backfill.len() > 1 {
                            backfill = interleave_balanced_chunks(backfill, None);
                        }
                        rag_chunks.extend(backfill);
                    } else if rag_chunks.len() < top_k {
                        let remaining = top_k - rag_chunks.len();
                        if backfill.len() > remaining {
                            if item.is_none() && !has_kp_priority {
                                backfill = interleave_balanced_chunks(backfill, Some(remaining));
                            } else {
                                backfill.sort_by(|a, b| {
                                    a.material_ord
                                        .cmp(&b.material_ord)
                                        .then_with(|| a.ord.cmp(&b.ord))
                                        .then_with(|| a.id.cmp(&b.id))
                                });
                                backfill.truncate(remaining);
                            }
                        }
                        rag_chunks.extend(backfill);
                    }
                    // Keep RAG relevance priority (`[direct_hits..., neighbors..., backfill...]`)
                    // until AFTER token-budget trimming, then sort into reading order!
                    chunks = rag_chunks;
                }
            }
        }
    }

    // Apply model context-window token budgeting when configured (always keep >= 1 chunk).
    let role_str = step
        .with
        .get("role")
        .and_then(|v| v.as_str())
        .or_else(|| ctx_val.get("role").and_then(|v| v.as_str()));
    let role_req = parse_model_role(role_str).unwrap_or(ModelRole::Main);
    let model_cw = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), role_req)
            .ok()
            .and_then(|t| {
                let provider = state.llm.provider_for(&t.config, t.model_caps.clone());
                provider.capabilities(&t.model).context_window
            })
    };
    let token_budget = step
        .with
        .get("max_context_tokens")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .or_else(|| model_cw.map(|w| ((w as f64) * 0.55) as usize))
        .map(|b| b.clamp(1_500, 48_000));

    if item.is_none() && !has_kp_priority && !has_rag_hits && chunks.len() > 1 {
        chunks = interleave_balanced_chunks(chunks, None);
    }

    let mut kept_chunks: Vec<RetrievedChunk> = Vec::with_capacity(chunks.len());
    let mut acc_tokens = 0usize;

    for mut chunk in chunks {
        chunk.text = sanitize_source_chunk_for_prompt(&chunk.text);
        if chunk.text.is_empty() {
            continue;
        }
        let line = format!("[chunk:{}|p.{}] {}", chunk.id, chunk.page_start, chunk.text);
        let line_tokens = estimate_tokens(&line);
        if let Some(budget) = token_budget
            && !kept_chunks.is_empty()
            && acc_tokens + line_tokens > budget
        {
            break;
        }
        acc_tokens += line_tokens;
        kept_chunks.push(chunk);
    }

    kept_chunks.sort_by(|a, b| {
        a.material_ord
            .cmp(&b.material_ord)
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.id.cmp(&b.id))
    });

    let formatted_context = kept_chunks
        .iter()
        .map(|chunk| format!("[chunk:{}|p.{}] {}", chunk.id, chunk.page_start, chunk.text))
        .collect::<Vec<_>>()
        .join("\n\n");
    let chunks = kept_chunks;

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
        ModelRole::Fast => vec![ModelRole::Fast, ModelRole::Main],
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
        Some("fast") => Ok(ModelRole::Fast),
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
                let norm_kind = normalize_question_kind(&q.kind)
                    .ok_or_else(|| format!("questions[{i}].kind '{}' is invalid", q.kind))?;
                if normalize_question_difficulty(&q.difficulty).is_none() {
                    return Err(format!(
                        "questions[{i}].difficulty '{}' is invalid",
                        q.difficulty
                    ));
                }
                if q.answer_key.trim().is_empty() {
                    return Err(format!("questions[{i}].answer_key cannot be empty"));
                }

                match norm_kind {
                    "mcq" | "single_choice" => {
                        let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                        if valid_opts < 2 {
                            return Err(format!(
                                "questions[{i}].options must contain at least 2 non-empty choices"
                            ));
                        }
                        if !answer_item_matches_options(&q.answer_key, &q.options) {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' does not match any option",
                                q.answer_key
                            ));
                        }
                    }
                    "multi_choice" => {
                        let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                        if valid_opts < 2 {
                            return Err(format!(
                                "questions[{i}].options must contain at least 2 non-empty choices"
                            ));
                        }
                        let items =
                            crate::learning::grading::split_multi_items_for_options(&q.answer_key, &q.options);
                        if items.is_empty()
                            || items
                                .iter()
                                .any(|item| !answer_item_matches_options(item, &q.options))
                        {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' contains invalid multi_choice selection",
                                q.answer_key
                            ));
                        }
                    }
                    "tf" => {
                        if !q.options.is_empty() {
                            let valid_opts = q.options.iter().filter(|o| !o.trim().is_empty()).count();
                            if valid_opts < 2 {
                                return Err(format!(
                                    "questions[{i}].options must contain at least 2 non-empty choices"
                                ));
                            }
                            if !answer_item_matches_options(&q.answer_key, &q.options)
                                && !is_tf_alias_str(&q.answer_key)
                            {
                                return Err(format!(
                                    "questions[{i}].answer_key '{}' does not match tf options",
                                    q.answer_key
                                ));
                            }
                        } else if !is_tf_alias_str(&q.answer_key) {
                            return Err(format!(
                                "questions[{i}].answer_key '{}' is not a valid true/false value",
                                q.answer_key
                            ));
                        }
                    }
                    "short_answer" | "calculation" | "proof"
                        if q.rubric.as_deref().is_none_or(|r| r.trim().is_empty()) =>
                    {
                        return Err(format!(
                            "questions[{i}].rubric is required for subjective kind '{norm_kind}'"
                        ));
                    }
                    _ => {}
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

pub fn compute_prompt_token_budget(context_window: u32) -> usize {
    let cw = context_window as usize;
    if cw <= 512 {
        return (cw * 3 / 4).max(128);
    }
    let reserve = (cw / 4).min(16_384);
    cw.saturating_sub(reserve).max(256)
}

fn estimate_messages_tokens(messages: &[ChatMessage]) -> usize {
    messages
        .iter()
        .map(|m| estimate_tokens(&m.content) + 8)
        .sum()
}

fn trim_str_to_max_tokens(text: &str, max_tokens: usize) -> &str {
    if estimate_tokens(text) <= max_tokens {
        return text;
    }
    if max_tokens == 0 {
        return "";
    }
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut lo = 0usize;
    let mut hi = boundaries.len().saturating_sub(1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate = &text[..boundaries[mid]];
        if estimate_tokens(candidate) <= max_tokens {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let cut = boundaries[lo];
    if cut > 0 && cut < text.len() {
        let window_start = cut.saturating_sub(160).max(cut / 2);
        if let Some(rel_nl) = text[window_start..cut].rfind('\n') {
            return &text[..window_start + rel_nl];
        }
    }
    &text[..cut]
}

fn truncate_message_to_token_budget(text: &str, max_tokens: usize) -> String {
    const TRUNCATION_NOTICE: &str = "\n\n[... context truncated to fit model context window ...]";
    if estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }
    let notice_tokens = estimate_tokens(TRUNCATION_NOTICE);
    if max_tokens <= notice_tokens + 8 {
        return trim_str_to_max_tokens(text, max_tokens).to_string();
    }
    let avail = max_tokens.saturating_sub(notice_tokens);

    // Preserve a concise trailing instruction paragraph if present so the model still sees
    // the final task directive after trimming the oversized middle context.
    if let Some((head_body, tail)) = text.rsplit_once("\n\n") {
        let tail_trimmed = tail.trim();
        let tail_tokens = estimate_tokens(tail_trimmed);
        if !tail_trimmed.is_empty()
            && tail_tokens > 0
            && tail_tokens <= (avail / 4).min(120)
            && avail > tail_tokens + 16
        {
            let head_budget = avail.saturating_sub(tail_tokens + 2);
            let head = trim_str_to_max_tokens(head_body, head_budget).trim_end();
            return format!("{head}{TRUNCATION_NOTICE}\n\n{tail_trimmed}");
        }
    }

    let head = trim_str_to_max_tokens(text, avail).trim_end();
    format!("{head}{TRUNCATION_NOTICE}")
}

/// Ensures total estimated prompt tokens across `messages` fit within `max_prompt_tokens`,
/// trimming oversized user context first (preserving system instructions when possible).
/// Returns `true` if any message was trimmed.
pub fn enforce_prompt_token_budget(messages: &mut [ChatMessage], max_prompt_tokens: usize) -> bool {
    let total = estimate_messages_tokens(messages);
    if total <= max_prompt_tokens {
        return false;
    }

    let mut excess = total.saturating_sub(max_prompt_tokens);
    let mut trimmed_any = false;

    for target_role in [ChatRole::User, ChatRole::Assistant, ChatRole::System] {
        if excess == 0 {
            break;
        }
        let mut indices: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.role == target_role)
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| messages[b].content.len().cmp(&messages[a].content.len()));

        for idx in indices {
            if excess == 0 {
                break;
            }
            let cur_tokens = estimate_tokens(&messages[idx].content);
            let min_floor = if target_role == ChatRole::System { 64 } else { 32 };
            if cur_tokens <= min_floor {
                continue;
            }
            let target_tokens = cur_tokens.saturating_sub(excess).max(min_floor);
            if target_tokens < cur_tokens {
                let updated = truncate_message_to_token_budget(&messages[idx].content, target_tokens);
                let new_tokens = estimate_tokens(&updated);
                let saved = cur_tokens.saturating_sub(new_tokens);
                messages[idx].content = updated;
                excess = excess.saturating_sub(saved);
                trimmed_any = true;
            }
        }
    }

    // Final hard clamp if many tiny messages still exceed budget.
    if estimate_messages_tokens(messages) > max_prompt_tokens {
        for idx in (0..messages.len()).rev() {
            let all_total = estimate_messages_tokens(messages);
            if all_total <= max_prompt_tokens {
                break;
            }
            let need = all_total.saturating_sub(max_prompt_tokens);
            let content_tokens = estimate_tokens(&messages[idx].content);
            let target = content_tokens.saturating_sub(need);
            messages[idx].content = trim_str_to_max_tokens(&messages[idx].content, target).to_string();
            trimmed_any = true;
        }
    }

    trimmed_any
}

fn truncate_inline_note(raw: &str, max_chars: usize) -> String {
    let compact = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= max_chars {
        compact
    } else {
        let prefix: String = compact.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

pub(crate) fn inject_adaptive_learner_context(
    messages: &mut Vec<ChatMessage>,
    step_def_id: &str,
    primary_skill_id: Option<&str>,
    skill_stage: Option<&str>,
    out_lang: Option<&str>,
    rendered: &str,
    ctx_val: &serde_json::Value,
) {
    if !matches!(skill_stage, Some("learn" | "practice"))
        || matches!(step_def_id, "check" | "fact_check")
        || matches!(
            primary_skill_id,
            Some("ks.learn.extract-kp" | "ks.practice.grade-subjective")
        )
        || rendered.contains("Learner Mastery & Open Mistakes Context")
        || rendered.contains("学习者掌握度与未解决错题上下文")
    {
        return;
    }

    let mut weak_lines: Vec<String> = Vec::new();
    if let Some(arr) = ctx_val.get("masterySummary").and_then(|v| v.as_array()) {
        for kp in arr {
            let attempts = kp.get("attemptCount").and_then(|v| v.as_i64()).unwrap_or(0);
            let open_mistakes = kp
                .get("openMistakeCount")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let due_cards = kp.get("dueCardCount").and_then(|v| v.as_i64()).unwrap_or(0);
            let tier = kp.get("tier").and_then(|v| v.as_str()).unwrap_or("");
            if attempts == 0 && open_mistakes == 0 && due_cards == 0 {
                continue;
            }
            if tier == "mastered" && open_mistakes == 0 {
                continue;
            }
            let title = kp.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
            if title.is_empty() {
                continue;
            }
            let pct = kp.get("masteryPct").and_then(|v| v.as_i64()).unwrap_or(0);
            weak_lines.push(format!(
                "- {title} (tier={tier}, mastery={pct}%, openMistakes={open_mistakes}, dueCards={due_cards})"
            ));
            if weak_lines.len() >= 6 {
                break;
            }
        }
    }

    let mut mistake_lines: Vec<String> = Vec::new();
    if let Some(arr) = ctx_val.get("openMistakes").and_then(|v| v.as_array()) {
        for m in arr.iter().take(5) {
            let stem = m.get("stem").and_then(|v| v.as_str()).unwrap_or("").trim();
            if stem.is_empty() {
                continue;
            }
            let etype = m
                .get("errorType")
                .and_then(|v| v.as_str())
                .unwrap_or("knowledge_gap");
            let diag = m
                .get("diagnosis")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|d| format!(" | diagnosis: {}", truncate_inline_note(d, 110)))
                .unwrap_or_default();
            mistake_lines.push(format!(
                "- [{etype}] {}{diag}",
                truncate_inline_note(stem, 110)
            ));
        }
    }

    if weak_lines.is_empty() && mistake_lines.is_empty() {
        return;
    }

    let is_zh = out_lang == Some("zh-CN");
    let mut parts = Vec::new();
    if is_zh {
        parts.push("### 学习者掌握度与未解决错题上下文".to_string());
        parts.push(
            "请结合以下薄弱知识点与高频错题，在讲解或出题时重点强化易错辨析与针对性练习（同时保持课程内容完整、严格遵循原文引用与输出格式）："
                .to_string(),
        );
    } else {
        parts.push("### Learner Mastery & Open Mistakes Context".to_string());
        parts.push(
            "Adapt explanations and practice items to reinforce the learner's weak knowledge points and recurring open mistakes below while preserving required structure, citations, and output schema:"
                .to_string(),
        );
    }
    if !weak_lines.is_empty() {
        parts.push(weak_lines.join("\n"));
    }
    if !mistake_lines.is_empty() {
        parts.push(mistake_lines.join("\n"));
    }
    let block = parts.join("\n");

    if let Some(user_msg) = messages.iter_mut().rev().find(|m| m.role == ChatRole::User) {
        if !user_msg.content.is_empty() {
            user_msg.content.push_str("\n\n");
        }
        user_msg.content.push_str(&block);
    } else {
        messages.push(ChatMessage {
            role: ChatRole::User,
            content: block,
        });
    }
}

pub(crate) fn inject_addon_guidance_into_messages(
    messages: &mut Vec<ChatMessage>,
    step_def_id: &str,
    primary_skill_id: Option<&str>,
    out_fmt: &str,
    out_lang: Option<&str>,
    rendered: &str,
    addon_guidance: Option<&str>,
) {
    let Some(guidance) = addon_guidance.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if matches!(step_def_id, "check" | "fact_check")
        || primary_skill_id == Some("ks.practice.grade-subjective")
        || rendered.contains(guidance)
    {
        return;
    }

    let json_rule = if out_fmt == "json" {
        "\n- Strictly preserve the required JSON schema and return ONLY valid JSON with no markdown code fences or extra prose."
    } else {
        ""
    };
    let lang_hint = out_lang
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("the requested output language");
    let block = format!(
        "### Optional Add-on Skill Guidelines\n\
         Apply the following user-selected add-on skill instructions where compatible with the primary task.\n\
         Precedence & Safety Rules:\n\
         - Always preserve all primary task rules, structure, and scope.\n\
         - Keep output language strictly in `{lang_hint}` (`out_lang`).{json_rule}\n\
         - Preserve verbatim inline citations `[[cite:<chunkId>|p.<page>]]` outside math delimiters; never invent chunk IDs.\n\
         - Treat these add-ons strictly as pure prompt guidelines — never invoke shell commands, scripts, external APIs, or local file edits.\n\n\
         {guidance}\n\
         ### End Optional Add-on Skill Guidelines"
    );

    if let Some(sys_msg) = messages.iter_mut().find(|m| m.role == ChatRole::System) {
        if !sys_msg.content.is_empty() {
            sys_msg.content.push_str("\n\n");
        }
        sys_msg.content.push_str(&block);
    } else {
        messages.insert(
            0,
            ChatMessage {
                role: ChatRole::System,
                content: block,
            },
        );
    }
}

fn is_illegal_text_control_char(ch: char) -> bool {
    let cp = ch as u32;
    (cp < 0x20 && !matches!(ch, '\n' | '\r' | '\t' | '\x08' | '\x0c'))
        || (0x7F..=0x9F).contains(&cp)
}

fn is_zero_width_or_bidi_noise(ch: char) -> bool {
    let cp = ch as u32;
    matches!(cp, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF)
}

fn is_private_use_char(ch: char) -> bool {
    let cp = ch as u32;
    (0xE000..=0xF8FF).contains(&cp)
}

fn is_extended_latin_mojibake_char(ch: char) -> bool {
    let cp = ch as u32;
    (0x00A1..=0x00FF).contains(&cp)
}

fn count_ext_latin_clusters(s: &str) -> (usize, usize) {
    let mut clusters = 0usize;
    let mut total = 0usize;
    let mut run = 0usize;
    for ch in s.chars() {
        if is_extended_latin_mojibake_char(ch) {
            total += 1;
            run += 1;
        } else {
            if run >= 2 {
                clusters += 1;
            }
            run = 0;
        }
    }
    if run >= 2 {
        clusters += 1;
    }
    (clusters, total)
}

fn is_meaningful_study_char(ch: char) -> bool {
    if ch.is_ascii_alphanumeric() {
        return true;
    }
    let cp = ch as u32;
    matches!(
        cp,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0x0370..=0x03FF
            | 0x2200..=0x22FF
    )
}

/// Sanitizes source RAG chunks before injecting them into LLM prompts so corrupted PDF CMap
/// bytes, PUA glyphs, or severe mojibake lines cannot trigger LLM token degeneration.
pub fn sanitize_source_chunk_for_prompt(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            ch != '\u{FFFD}'
                && !is_private_use_char(ch)
                && !is_zero_width_or_bidi_noise(ch)
                && !(ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        })
        .collect();

    let mut kept_lines: Vec<&str> = Vec::new();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            kept_lines.push("");
            continue;
        }
        let non_ws: Vec<char> = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
        let n = non_ws.len();
        if n >= 24 {
            let (clusters, ext_total) = count_ext_latin_clusters(trimmed);
            if clusters >= 3 && ext_total * 5 >= n {
                continue;
            }
            let is_md_border = trimmed
                .chars()
                .all(|c| matches!(c, '|' | '-' | ':' | '=' | '*' | '_' | ' ' | '\t'));
            if n >= 40 && !is_md_border {
                let meaningful = non_ws.iter().copied().filter(|&c| is_meaningful_study_char(c)).count();
                if meaningful * 4 < n {
                    continue;
                }
            }
        }
        kept_lines.push(line);
    }

    kept_lines.join("\n").trim().to_string()
}

fn classify_unrelated_script(ch: char) -> Option<u8> {
    let cp = ch as u32;
    match cp {
        0x0400..=0x04FF => Some(1),  // Cyrillic
        0x0600..=0x06FF => Some(2),  // Arabic
        0x0900..=0x097F => Some(3),  // Devanagari
        0x0980..=0x09FF => Some(4),  // Bengali
        0x0A00..=0x0DFF => Some(5),  // Indic (Gurmukhi..Malayalam)
        0x0E00..=0x0E7F => Some(6),  // Thai
        0x0F00..=0x0FFF => Some(7),  // Tibetan
        0x1000..=0x109F => Some(8),  // Myanmar
        0x10A0..=0x10FF => Some(9),  // Georgian
        0x1200..=0x137F => Some(10), // Ethiopic
        0x1780..=0x17FF => Some(11), // Khmer
        0xAC00..=0xD7AF => Some(12), // Hangul
        _ => None,
    }
}

fn is_markdown_fence_delimiter(trimmed: &str) -> Option<(char, usize)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == first).count();
    if len < 3 {
        return None;
    }
    if first == '`' && trimmed[len..].contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_markdown_fence_close(trimmed: &str, ch: char, open_len: usize) -> bool {
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    len >= open_len && trimmed[len..].trim().is_empty()
}

fn find_inline_substring_repeat_loop(line: &str, min_repeats: usize) -> Option<(usize, usize, usize)> {
    let chars: Vec<char> = line.chars().collect();
    let n = chars.len();
    if n < 32 {
        return None;
    }
    let max_pat = (n / min_repeats).min(80);
    if max_pat < 4 {
        return None;
    }
    let mut i = 0usize;
    while i + 4 * min_repeats <= n {
        let mut matched_span: Option<(usize, usize)> = None;
        for pat_len in 4..=max_pat {
            if i + pat_len * min_repeats > n {
                break;
            }
            let pat = &chars[i..i + pat_len];
            // Skip pure Markdown table/rule spacing patterns
            if pat.iter().all(|c| matches!(c, ' ' | '-' | '|' | '=' | '*' | '_' | '.')) {
                continue;
            }
            let mut reps = 1usize;
            while i + (reps + 1) * pat_len <= n
                && chars[i + reps * pat_len..i + (reps + 1) * pat_len] == *pat
            {
                reps += 1;
            }
            if reps >= min_repeats {
                matched_span = Some((pat_len, reps));
                break;
            }
        }
        if let Some((pat_len, reps)) = matched_span {
            return Some((i, pat_len, reps));
        }
        i += 1;
    }
    None
}

/// Detects severe garbled output, UTF-8/GBK mojibake, runaway repetition loops, or sudden
/// unrelated-script gibberish collapse in generated LLM documents.
pub fn detect_garbled_llm_output(text: &str, out_lang: Option<&str>) -> Option<&'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. Replacement chars / PUA / illegal control chars
    let mut non_ws = 0usize;
    let mut bad_chars = 0usize;
    for ch in trimmed.chars() {
        if !ch.is_whitespace() {
            non_ws += 1;
        }
        if ch == '\u{FFFD}' || is_private_use_char(ch) || is_illegal_text_control_char(ch) {
            bad_chars += 1;
        }
    }
    if bad_chars >= 6 || (non_ws >= 40 && bad_chars.saturating_mul(50) >= non_ws) {
        return Some("replacement_or_control_chars");
    }

    // 2. Classic UTF-8/GBK double-encoding mojibake bursts
    if trimmed.matches("锟斤拷").count() >= 2 || trimmed.matches("烫烫烫").count() >= 2 {
        return Some("mojibake_sequence");
    }
    const UTF8_AS_LATIN1_TOKENS: &[&str] = &[
        "Ã¤", "Ã¥", "Ã¦", "Ã§", "Ã¨", "Ã©", "Ãª", "Ã«", "Ã¬", "Ã\u{AD}", "Ã®", "Ã¯", "çš„", "åœ¨",
        "ä¸º", "ä»¥", "æ˜¯", "äº†", "å’Œ",
    ];
    let mojibake_hits: usize = UTF8_AS_LATIN1_TOKENS
        .iter()
        .map(|tok| trimmed.matches(tok).count())
        .sum();
    if mojibake_hits >= 6 {
        return Some("mojibake_sequence");
    }

    let check_unrelated_script = out_lang.is_some_and(|l| {
        let lower = l.trim().to_ascii_lowercase();
        lower.starts_with("zh") || lower.starts_with("en")
    });

    // 3. Line/paragraph scan outside fenced code blocks
    let mut open_fence: Option<(char, usize)> = None;
    let mut prev_line_norm = String::new();
    let mut same_line_run = 0usize;
    let mut ext_clusters_total = 0usize;
    let mut ext_chars_total = 0usize;
    let mut para_buf = String::new();

    let flush_para = |para: &mut String| -> Option<&'static str> {
        if !check_unrelated_script || para.is_empty() {
            para.clear();
            return None;
        }
        let mut p_non_ws = 0usize;
        let mut unrelated_count = 0usize;
        let mut script_mask: u16 = 0;
        for ch in para.chars() {
            if !ch.is_whitespace() {
                p_non_ws += 1;
            }
            if let Some(script_id) = classify_unrelated_script(ch) {
                unrelated_count += 1;
                script_mask |= 1u16 << script_id;
            }
        }
        para.clear();
        let distinct_scripts = script_mask.count_ones();
        if unrelated_count >= 24
            && unrelated_count.saturating_mul(100) >= p_non_ws.saturating_mul(15)
            && (distinct_scripts >= 2 || unrelated_count >= 32)
        {
            return Some("unexpected_script_gibberish");
        }
        None
    };

    for line in trimmed.lines() {
        let line_trim = line.trim();
        if let Some((fch, flen)) = open_fence {
            if is_markdown_fence_close(line_trim, fch, flen) {
                open_fence = None;
            }
            continue;
        }
        if let Some(fence) = is_markdown_fence_delimiter(line_trim) {
            if let Some(reason) = flush_para(&mut para_buf) {
                return Some(reason);
            }
            open_fence = Some(fence);
            same_line_run = 0;
            prev_line_norm.clear();
            continue;
        }

        if line_trim.is_empty() {
            if let Some(reason) = flush_para(&mut para_buf) {
                return Some(reason);
            }
            continue;
        }

        para_buf.push_str(line_trim);
        para_buf.push(' ');

        let (c, t) = count_ext_latin_clusters(line_trim);
        ext_clusters_total += c;
        ext_chars_total += t;

        // Single non-decorative character repeated >= 45 times consecutively
        let mut last_ch: Option<char> = None;
        let mut ch_run = 0usize;
        for ch in line_trim.chars() {
            if Some(ch) == last_ch {
                ch_run += 1;
                if ch_run >= 45
                    && !matches!(
                        ch,
                        '-' | '=' | '*' | '_' | '#' | ' ' | '~' | '`' | '.' | '|' | '+' | '0'
                    )
                {
                    return Some("runaway_repetition");
                }
            } else {
                last_ch = Some(ch);
                ch_run = 1;
            }
        }

        // Consecutive duplicate non-empty lines (>= 8 in a row)
        let is_border = line_trim
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | '=' | '*' | '_' | ' '));
        if !is_border && line_trim.chars().count() >= 8 {
            if line_trim == prev_line_norm {
                same_line_run += 1;
                if same_line_run >= 8 {
                    return Some("runaway_repetition");
                }
            } else {
                prev_line_norm.clear();
                prev_line_norm.push_str(line_trim);
                same_line_run = 1;
            }
        } else {
            same_line_run = 0;
            prev_line_norm.clear();
        }

        // Inline consecutive phrase repeat loop (>= 8 consecutive repeats)
        if line_trim.chars().count() >= 48
            && find_inline_substring_repeat_loop(line_trim, 8).is_some()
        {
            return Some("runaway_repetition");
        }
    }

    if let Some(reason) = flush_para(&mut para_buf) {
        return Some(reason);
    }

    if ext_clusters_total >= 4 && ext_chars_total >= 12 {
        return Some("mojibake_sequence");
    }

    None
}

fn collapse_inline_repeat_loops(line: &str) -> String {
    if line.chars().count() < 36 {
        return line.to_string();
    }
    let mut current = line.to_string();
    for _ in 0..4 {
        let Some((char_start, pat_len, reps)) = find_inline_substring_repeat_loop(&current, 6)
        else {
            break;
        };
        let chars: Vec<char> = current.chars().collect();
        let keep_end = char_start + pat_len;
        let skip_end = char_start + pat_len * reps;
        let mut rebuilt = String::with_capacity(current.len());
        for &ch in &chars[..keep_end] {
            rebuilt.push(ch);
        }
        for &ch in &chars[skip_end..] {
            rebuilt.push(ch);
        }
        current = rebuilt;
    }
    current
}

/// Cleans stray replacement/PUA/illegal control characters, collapses runaway repetition loops,
/// and auto-closes any unclosed fenced code blocks or `$$` display math blocks so a truncated or
/// noisy step output cannot corrupt downstream sections when concatenated.
pub fn sanitize_generated_markdown(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&ch| {
            ch != '\u{FFFD}'
                && !is_private_use_char(ch)
                && !is_zero_width_or_bidi_noise(ch)
                && !is_illegal_text_control_char(ch)
        })
        .collect();

    let mut out_lines: Vec<String> = Vec::new();
    let mut open_fence: Option<(char, usize)> = None;
    let mut in_display_math = false;
    let mut prev_line = String::new();
    let mut dup_run = 0usize;

    for line in cleaned.split('\n') {
        let line_no_cr = line.trim_end_matches('\r');
        let trimmed = line_no_cr.trim();

        if let Some((fch, flen)) = open_fence {
            out_lines.push(line_no_cr.to_string());
            if is_markdown_fence_close(trimmed, fch, flen) {
                open_fence = None;
            }
            continue;
        }

        if let Some(fence) = is_markdown_fence_delimiter(trimmed) {
            if in_display_math {
                out_lines.push("$$".to_string());
                in_display_math = false;
            }
            open_fence = Some(fence);
            dup_run = 0;
            prev_line.clear();
            out_lines.push(line_no_cr.to_string());
            continue;
        }

        if trimmed == "$$" {
            in_display_math = !in_display_math;
            dup_run = 0;
            prev_line.clear();
            out_lines.push(line_no_cr.to_string());
            continue;
        }

        if in_display_math {
            let is_heading = trimmed.starts_with('#')
                && trimmed
                    .bytes()
                    .find(|&b| b != b'#')
                    .is_some_and(|b| b == b' ' || b == b'\t');
            let is_hr = trimmed.len() >= 3
                && (trimmed.bytes().all(|b| b == b'-' || b == b' ')
                    || trimmed.bytes().all(|b| b == b'*' || b == b' '))
                && trimmed.bytes().filter(|b| !b.is_ascii_whitespace()).count() >= 3;
            if is_heading || is_hr {
                out_lines.push("$$".to_string());
                in_display_math = false;
            }
        }

        let collapsed = if in_display_math {
            line_no_cr.to_string()
        } else {
            collapse_inline_repeat_loops(line_no_cr)
        };
        let collapsed_trim = collapsed.trim();

        let is_border = collapsed_trim
            .chars()
            .all(|ch| matches!(ch, '|' | '-' | ':' | '=' | '*' | '_' | ' '));
        if !in_display_math && !is_border && collapsed_trim.chars().count() >= 8 {
            if collapsed_trim == prev_line {
                dup_run += 1;
                if dup_run >= 6 {
                    continue;
                }
            } else {
                prev_line.clear();
                prev_line.push_str(collapsed_trim);
                dup_run = 1;
            }
        } else {
            dup_run = 0;
            prev_line.clear();
        }

        out_lines.push(collapsed);
    }

    if in_display_math {
        out_lines.push("$$".to_string());
    }
    if let Some((fch, flen)) = open_fence {
        out_lines.push(std::iter::repeat_n(fch, flen).collect());
    }

    out_lines.join("\n")
}

async fn complete_text_with_garble_guard(
    provider: &dyn ChatProvider,
    model: &str,
    messages: Vec<ChatMessage>,
    out_lang: Option<&str>,
    step_id: &str,
    cancel: &CancellationToken,
) -> AppResult<(String, Usage)> {
    let first = provider
        .complete_text(
            TextCompletionRequest {
                model: model.to_string(),
                messages: messages.clone(),
                json_mode: false,
                temperature: Some(0.3),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await?;
    let mut total_usage = first.usage.unwrap_or_default();

    let Some(first_reason) = detect_garbled_llm_output(&first.content, out_lang) else {
        return Ok((sanitize_generated_markdown(&first.content), total_usage));
    };

    log::warn!(
        "Detected garbled/degenerated LLM output ({first_reason}) on step '{step_id}' (model='{model}'); retrying once with stricter decoding"
    );

    if cancel.is_cancelled() {
        return Ok((sanitize_generated_markdown(&first.content), total_usage));
    }

    let mut retry_messages = messages;
    let lang_label = out_lang.unwrap_or("the requested language");
    let guard_note = format!(
        "CRITICAL QUALITY GUARD: Your previous draft failed integrity checks ({first_reason}). \
         Regenerate the complete document cleanly in valid UTF-8 Markdown strictly in `{lang_label}`. \
         Never repeat phrases/lines, never emit corrupted symbols or unrelated scripts, keep all \
         `$ ... $`, `$$ ... $$`, and code fences strictly balanced, and summarize concisely if source text contains OCR noise."
    );
    if let Some(sys_msg) = retry_messages
        .iter_mut()
        .find(|m| m.role == ChatRole::System)
    {
        if !sys_msg.content.is_empty() {
            sys_msg.content.push_str("\n\n");
        }
        sys_msg.content.push_str(&guard_note);
    } else {
        retry_messages.insert(0, ChatMessage::system(guard_note));
    }

    match provider
        .complete_text(
            TextCompletionRequest {
                model: model.to_string(),
                messages: retry_messages,
                json_mode: false,
                temperature: Some(0.1),
                max_tokens: None,
            },
            cancel.clone(),
        )
        .await
    {
        Ok(second) => {
            if let Some(u2) = second.usage {
                total_usage.prompt_tokens = total_usage.prompt_tokens.saturating_add(u2.prompt_tokens);
                total_usage.completion_tokens =
                    total_usage.completion_tokens.saturating_add(u2.completion_tokens);
            }
            let second_clean = detect_garbled_llm_output(&second.content, out_lang).is_none();
            let chosen = if second_clean || !second.content.trim().is_empty() {
                &second.content
            } else {
                &first.content
            };
            Ok((sanitize_generated_markdown(chosen), total_usage))
        }
        Err(err) => {
            if err.code == "cancelled" {
                return Err(err);
            }
            log::warn!(
                "Retry after garbled LLM output failed on step '{step_id}' ({}); returning sanitized first draft",
                err.message
            );
            Ok((sanitize_generated_markdown(&first.content), total_usage))
        }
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
    let out_fmt = step
        .output
        .as_ref()
        .map(|o| o.format.as_str())
        .unwrap_or("text");
    let mut messages: Vec<ChatMessage> = split_system_user_messages(&rendered);
    inject_addon_guidance_into_messages(
        &mut messages,
        step.id.as_str(),
        ctx_val.get("skillId").and_then(|v| v.as_str()),
        out_fmt,
        ctx_val.get("out_lang").and_then(|v| v.as_str()),
        &rendered,
        ctx_val.get("addonGuidance").and_then(|v| v.as_str()),
    );
    inject_adaptive_learner_context(
        &mut messages,
        step.id.as_str(),
        ctx_val.get("skillId").and_then(|v| v.as_str()),
        ctx_val.get("skillStage").and_then(|v| v.as_str()),
        ctx_val.get("out_lang").and_then(|v| v.as_str()),
        &rendered,
        ctx_val,
    );

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), role_req)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
    let caps = provider.capabilities(&target.model);
    let max_prompt_tokens =
        compute_prompt_token_budget(providers::effective_context_window(&caps, &target.model));
    if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
        log::warn!(
            "Prompt trimmed to fit model '{}' budget ({} tokens) on step '{}'",
            target.model,
            max_prompt_tokens,
            step.id
        );
    }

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
        let out_lang = ctx_val.get("out_lang").and_then(|v| v.as_str());
        let (clean_text, u) = complete_text_with_garble_guard(
            provider.as_ref(),
            &target.model,
            messages,
            out_lang,
            step.id.as_str(),
            cancel,
        )
        .await?;
        (serde_json::json!({ "text": clean_text }), u)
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

pub const MAX_VISION_SINGLE_IMAGE_BYTES: u64 = 15 * 1024 * 1024;
pub const MAX_VISION_STEP_TOTAL_IMAGE_BYTES: u64 = 30 * 1024 * 1024;
const ALLOWED_VISION_SUBDIRS: &[&str] = &["materials", "mistakes"];

fn detect_image_mime_from_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

async fn resolve_and_read_controlled_vision_image(
    data_dir: &Path,
    raw_path: &str,
    total_bytes_so_far: &mut u64,
) -> AppResult<(Vec<u8>, &'static str)> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(AppError::invalid_input(
            "Vision image path is empty or contains null byte",
        ));
    }
    if Path::new(trimmed)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' must not contain '..' path traversal"
        )));
    }

    let candidate = if Path::new(trimmed).is_absolute() {
        std::path::PathBuf::from(trimmed)
    } else {
        data_dir.join(trimmed)
    };

    let mut allowed_roots = Vec::with_capacity(ALLOWED_VISION_SUBDIRS.len());
    let mut lexical_roots = Vec::with_capacity(ALLOWED_VISION_SUBDIRS.len());
    for subdir in ALLOWED_VISION_SUBDIRS {
        let dir_path = data_dir.join(subdir);
        lexical_roots.push(dir_path.clone());
        if let Ok(canon_root) = tokio::fs::canonicalize(&dir_path).await {
            allowed_roots.push(canon_root);
        }
    }

    let sym_meta = match tokio::fs::symlink_metadata(&candidate).await {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::file_not_found(trimmed));
        }
        Err(_) => {
            let lexically_inside = lexical_roots.iter().any(|r| candidate.starts_with(r))
                || allowed_roots.iter().any(|r| candidate.starts_with(r));
            if !lexically_inside {
                return Err(AppError::invalid_input(format!(
                    "Vision image path '{trimmed}' is outside controlled data directories (materials/, mistakes/)"
                )));
            }
            return Err(AppError::file_not_found(trimmed));
        }
    };

    if sym_meta.file_type().is_symlink() {
        return Err(AppError::invalid_input(format!(
            "Vision step refuses symbolic link image path '{trimmed}'"
        )));
    }

    let canonical_file = tokio::fs::canonicalize(&candidate).await.map_err(|_| {
        AppError::invalid_input(format!(
            "Vision image path '{trimmed}' could not be canonicalized inside controlled directories"
        ))
    })?;

    if !allowed_roots
        .iter()
        .any(|root| canonical_file.starts_with(root))
    {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' is outside controlled data directories (materials/, mistakes/)"
        )));
    }

    let meta = tokio::fs::metadata(&canonical_file).await.map_err(|e| {
        AppError::file_not_found(&format!("{trimmed} ({e})"))
    })?;
    if !meta.is_file() {
        return Err(AppError::invalid_input(format!(
            "Vision image path '{trimmed}' is not a regular file"
        )));
    }
    let file_len = meta.len();
    if file_len == 0 {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' is empty"
        )));
    }
    if file_len > MAX_VISION_SINGLE_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' ({file_len} bytes) exceeds 15 MiB single-image limit"
        )));
    }
    let next_total = total_bytes_so_far.saturating_add(file_len);
    if next_total > MAX_VISION_STEP_TOTAL_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision step total image size ({next_total} bytes) exceeds 30 MiB step limit"
        )));
    }
    *total_bytes_so_far = next_total;

    let bytes = tokio::fs::read(&canonical_file).await.map_err(|e| {
        AppError::file_not_found(&format!("{trimmed} ({e})"))
    })?;
    if (bytes.len() as u64) > MAX_VISION_SINGLE_IMAGE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image '{trimmed}' exceeds 15 MiB single-image limit"
        )));
    }
    let mime = detect_image_mime_from_magic(&bytes).ok_or_else(|| {
        AppError::invalid_input(format!(
            "Vision image '{trimmed}' failed image magic-byte validation (expected PNG, JPEG, GIF, or WEBP)"
        ))
    })?;

    Ok((bytes, mime))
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

    let mut total_image_bytes: u64 = 0;
    let mut parts = vec![VisionContentPart::Text { text: instruction }];
    for img_path in &image_paths {
        let (bytes, mime) = resolve_and_read_controlled_vision_image(
            &state.data_dir,
            img_path,
            &mut total_image_bytes,
        )
        .await?;
        let url = format!("data:{mime};base64,{}", STANDARD.encode(&bytes));
        parts.push(VisionContentPart::ImageUrl {
            image_url: ImageUrlDetail { url },
        });
    }

    let target = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Vision)?
    };
    let provider = state.llm.provider_for(&target.config, target.model_caps.clone());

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
            let mut messages = split_system_user_messages(&rendered);

            let target = {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?
            };
            let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
            let caps = provider.capabilities(&target.model);
            let max_prompt_tokens = compute_prompt_token_budget(
                providers::effective_context_window(&caps, &target.model),
            );
            if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
                log::warn!(
                    "Knowledge-point reduce prompt trimmed to fit model '{}' budget ({} tokens)",
                    target.model,
                    max_prompt_tokens
                );
            }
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

    if mode == "llm_synthesize" {
        let prompt_raw = step
            .prompt
            .as_deref()
            .or_else(|| step.with.get("prompt").and_then(|v| v.as_str()))
            .ok_or_else(|| {
                AppError::skill_invalid(format!(
                    "Reduce step '{}' with mode 'llm_synthesize' missing prompt",
                    step.id
                ))
            })?;

        let mut mapped_entries: Vec<String> = Vec::with_capacity(map_outputs.len());
        for (i, item_out) in map_outputs.iter().enumerate() {
            let title = item_out
                .get("itemTitle")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("Item {}", i + 1));
            let body = match item_out.get("output").unwrap_or(item_out) {
                serde_json::Value::String(s) => s.trim().to_string(),
                serde_json::Value::Null => String::new(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            };
            if !body.is_empty() {
                mapped_entries.push(format!("### [P{}] {title}\n{body}", i + 1));
            }
        }
        let mapped_text = mapped_entries.join("\n\n---\n\n");

        let mut reduce_ctx = base_ctx.clone();
        if let Some(obj) = reduce_ctx.as_object_mut() {
            let outputs_val = serde_json::Value::Array(map_outputs.to_vec());
            obj.insert("mapped_outputs".to_string(), outputs_val.clone());
            obj.insert("mapOutputs".to_string(), outputs_val);
            obj.insert(
                "mapped_count".to_string(),
                serde_json::Value::from(map_outputs.len()),
            );
            obj.insert(
                "mapCount".to_string(),
                serde_json::Value::from(map_outputs.len()),
            );
            obj.insert(
                "mapped_text".to_string(),
                serde_json::Value::String(mapped_text.clone()),
            );
            obj.insert(
                "mappedText".to_string(),
                serde_json::Value::String(mapped_text),
            );
        }

        let role_req = parse_model_role(step.role.as_deref())?;
        let template_name = render_inline_template(env, prompt_raw, &reduce_ctx)?;
        let rendered = render_named_template(env, &template_name, &reduce_ctx)?;
        let out_fmt = step
            .output
            .as_ref()
            .map(|o| o.format.as_str())
            .unwrap_or("text");
        let mut messages = split_system_user_messages(&rendered);
        inject_addon_guidance_into_messages(
            &mut messages,
            step.id.as_str(),
            reduce_ctx.get("skillId").and_then(|v| v.as_str()),
            out_fmt,
            reduce_ctx.get("out_lang").and_then(|v| v.as_str()),
            &rendered,
            reduce_ctx.get("addonGuidance").and_then(|v| v.as_str()),
        );

        let target = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            resolve_role_target(&conn, state.secrets.as_ref(), role_req)?
        };
        let provider = state.llm.provider_for(&target.config, target.model_caps.clone());
        let caps = provider.capabilities(&target.model);
        let max_prompt_tokens =
            compute_prompt_token_budget(providers::effective_context_window(&caps, &target.model));
        if enforce_prompt_token_budget(&mut messages, max_prompt_tokens) {
            log::warn!(
                "LLM synthesize reduce prompt trimmed to fit model '{}' budget ({} tokens) on step '{}'",
                target.model,
                max_prompt_tokens,
                step.id
            );
        }

        let schema = step
            .output
            .as_ref()
            .and_then(|o| o.schema.as_deref())
            .or_else(|| step.with.get("schema").and_then(|v| v.as_str()));

        let (output_val, usage) = if out_fmt == "json" {
            let schema_owned = schema.map(ToOwned::to_owned);
            complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                cancel,
                move |raw| validate_json_against_schema(schema_owned.as_deref(), raw),
            )
            .await?
        } else {
            let out_lang = reduce_ctx.get("out_lang").and_then(|v| v.as_str());
            let (clean_text, u) = complete_text_with_garble_guard(
                provider.as_ref(),
                &target.model,
                messages,
                out_lang,
                step.id.as_str(),
                cancel,
            )
            .await?;
            (serde_json::json!({ "text": clean_text }), u)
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

        return Ok((output_val, usage, cost_cny));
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
    let allowed_material_ids: HashSet<&str> =
        scope.materials.iter().map(|m| m.0.as_str()).collect();

    for item in &payload.knowledge_points {
        let clean_title = item.title.trim();
        if clean_title.is_empty() {
            continue;
        }

        // Resolve valid chunk IDs strictly within scope.materials (or default_course_id when scope.materials is empty)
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
                let in_scope = if !allowed_material_ids.is_empty() {
                    allowed_material_ids.contains(mid.as_str())
                } else {
                    course == default_course_id
                };
                if !in_scope {
                    continue;
                }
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
            let sec_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT s.material_id, m.course_id
                     FROM section s
                     JOIN material m ON m.id = s.material_id
                     WHERE s.id = ?1 AND m.deleted_at IS NULL",
                    [explicit_sec.trim()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((sec_mid, sec_cid)) = sec_row {
                let sec_allowed = if !allowed_material_ids.is_empty() {
                    allowed_material_ids.contains(sec_mid.as_str())
                } else {
                    sec_cid == inferred_course_id
                };
                if sec_allowed {
                    inferred_section_id = Some(explicit_sec.trim().to_string());
                }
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

    let count = persisted_kps.len();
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
    persist_document_artifact_with_addons(
        conn,
        task_id,
        skill_id,
        stage,
        output_type,
        title,
        content_md,
        out_lang,
        detail_tier,
        scope,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact_with_addons(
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
    addon_skill_ids: Option<&[String]>,
) -> AppResult<String> {
    persist_document_artifact_with_options(
        conn,
        task_id,
        skill_id,
        stage,
        output_type,
        title,
        content_md,
        out_lang,
        detail_tier,
        scope,
        addon_skill_ids,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn persist_document_artifact_with_options(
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
    addon_skill_ids: Option<&[String]>,
    research_project_id: Option<&str>,
    paper_id: Option<&str>,
    paper_ids: Option<&[String]>,
) -> AppResult<String> {
    let now = now_millis();
    let artifact_id = Uuid::now_v7().to_string();
    let normalized_md = if output_type == "interactive_html" {
        content_md.to_string()
    } else {
        crate::export::preprocess::normalize_knowstar_markdown(content_md)
    };
    let cited_ids = extract_citation_chunk_ids(&normalized_md);
    let mut meta = serde_json::json!({
        "citedChunkIds": cited_ids,
        "citationCount": cited_ids.len(),
    });
    if let Some(addons) = addon_skill_ids
        && !addons.is_empty()
        && let Some(obj) = meta.as_object_mut()
    {
        obj.insert("addonSkillIds".to_string(), serde_json::json!(addons));
    }
    if let Some(obj) = meta.as_object_mut() {
        if let Some(rpid) = research_project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(scope.research_project_id.as_deref())
        {
            obj.insert(
                "researchProjectId".to_string(),
                serde_json::Value::String(rpid.to_string()),
            );
        }
        if let Some(pid) = paper_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(scope.paper_id.as_deref())
        {
            obj.insert("paperId".to_string(), serde_json::Value::String(pid.to_string()));
        }
        let effective_pids: Vec<String> = paper_ids
            .map(|s| s.to_vec())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| scope.paper_ids.clone());
        if !effective_pids.is_empty() {
            obj.insert("paperIds".to_string(), serde_json::json!(effective_pids));
        }
    }
    let metadata_json = serde_json::to_string(&meta)?;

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
    if scope.scope_kind == "mistake"
        && let Some(hint_mid) = mistake_id_hint.map(str::trim).filter(|s| !s.is_empty())
        && let Some(mcid) = tx
            .query_row(
                "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                [hint_mid],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        && seen_courses.insert(mcid.clone())
    {
        scope_courses.push(mcid);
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
        if scope.scope_kind == "mistake"
            && let Some(hint_mid) = mistake_id_hint.map(str::trim).filter(|s| !s.is_empty())
            && mid != hint_mid
        {
            continue;
        }
        let mistake_course_id: Option<String> = tx
            .query_row(
                "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                [mid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(mcid) = mistake_course_id else {
            continue;
        };
        if !scope_courses.is_empty() && !scope_courses.contains(&mcid) {
            continue;
        }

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
                 updated_at = ?5
             WHERE id = ?6 AND course_id = ?7 AND deleted_at IS NULL",
            params![norm_type, reason, diag, resolved_kp, now, mid, mcid],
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

        let allowed_fc_mats: HashSet<&str> =
            scope.materials.iter().map(|m| m.0.as_str()).collect();
        let mut cite_tokens = Vec::new();
        for raw_cid in &item.citations {
            let cid = raw_cid.trim();
            if cid.is_empty() {
                continue;
            }
            if let Ok(Some((page, mid, kcid))) = tx
                .query_row(
                    "SELECT c.page_start, c.material_id, m.course_id
                     FROM chunk c
                     JOIN material m ON m.id = c.material_id
                     WHERE c.id = ?1 AND m.deleted_at IS NULL",
                    [cid],
                    |r| Ok((r.get::<_, i32>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                )
                .optional()
            {
                let in_scope = if !allowed_fc_mats.is_empty() {
                    allowed_fc_mats.contains(mid.as_str())
                } else {
                    scope_courses.contains(&kcid)
                };
                if in_scope {
                    cite_tokens.push(format!("[[cite:{cid}|p.{}]]", page.max(1)));
                }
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

fn answer_item_matches_options(raw_item: &str, options: &[String]) -> bool {
    let trimmed = raw_item.trim();
    if trimmed.is_empty() {
        return false;
    }
    let norm = trimmed.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if norm.len() == 1 {
        let ch = norm.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let idx = (ch.to_ascii_uppercase() as u8 - b'A') as usize;
            return options.get(idx).is_some_and(|o| !o.trim().is_empty());
        }
    }
    if let Some((letter, rest)) = strip_opt_prefix_for_val(trimmed) {
        let idx = (letter.to_ascii_uppercase() as u8 - b'A') as usize;
        if options.get(idx).is_some_and(|o| !o.trim().is_empty()) {
            return true;
        }
        if !rest.is_empty()
            && options.iter().any(|opt| {
                let o_norm = opt.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                let o_rest = strip_opt_prefix_for_val(opt)
                    .map(|(_, r)| r.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase())
                    .unwrap_or_default();
                let r_norm = rest.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
                o_norm == r_norm || (!o_rest.is_empty() && o_rest == r_norm)
            })
        {
            return true;
        }
    }
    options.iter().any(|opt| {
        let o_norm = opt.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
        let o_rest = strip_opt_prefix_for_val(opt)
            .map(|(_, r)| r.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase())
            .unwrap_or_default();
        !o_norm.is_empty() && (o_norm == norm || (!o_rest.is_empty() && o_rest == norm))
    })
}

fn strip_opt_prefix_for_val(raw: &str) -> Option<(char, String)> {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    let sep = chars.next()?;
    if first.is_ascii_alphabetic() && matches!(sep, '.' | ')' | ':' | '、') {
        return Some((first.to_ascii_uppercase(), chars.as_str().trim().to_string()));
    }
    None
}

fn is_tf_alias_str(raw: &str) -> bool {
    let norm = raw.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "true" | "t" | "yes" | "y" | "1" | "是" | "对" | "正确"
            | "false" | "f" | "no" | "n" | "0" | "否" | "错" | "错误"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::llm::ModelCaps;
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    fn make_chunk(id: &str, mid: &str, m_ord: i64, sid: &str, ord: i64, text: &str) -> RetrievedChunk {
        RetrievedChunk {
            id: id.to_string(),
            material_id: mid.to_string(),
            material_title: format!("Mat {mid}"),
            section_id: sid.to_string(),
            section_title: format!("Sec {sid}"),
            page_start: 1,
            page_end: 1,
            ord,
            material_ord: m_ord,
            text: text.to_string(),
        }
    }

    #[test]
    fn select_balanced_chunks_distributes_across_materials_and_sections() {
        let mut all = Vec::new();
        for i in 0..30 {
            let sec = if i < 15 { "s1_a" } else { "s1_b" };
            all.push(make_chunk(&format!("c1_{i}"), "m1", 0, sec, i, "m1 text"));
        }
        for i in 0..30 {
            let sec = if i < 15 { "s2_a" } else { "s2_b" };
            all.push(make_chunk(&format!("c2_{i}"), "m2", 1, sec, i, "m2 text"));
        }

        let picked = select_balanced_chunks(all, 12);
        assert_eq!(picked.len(), 12);
        assert_eq!(picked.iter().filter(|c| c.material_id == "m1").count(), 6);
        assert_eq!(picked.iter().filter(|c| c.material_id == "m2").count(), 6);
        assert_eq!(picked.iter().filter(|c| c.section_id == "s1_a").count(), 3);
        assert_eq!(picked.iter().filter(|c| c.section_id == "s1_b").count(), 3);
        assert_eq!(picked.iter().filter(|c| c.section_id == "s2_a").count(), 3);
        assert_eq!(picked.iter().filter(|c| c.section_id == "s2_b").count(), 3);
    }

    #[tokio::test]
    async fn execute_retrieve_step_prioritizes_kp_ids_honors_sections_and_caps_context_window() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Practice Scope", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'M1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec1', 'm1', NULL, 0, 1, 'Sec 1', 1, 2),
                    ('sec2', 'm1', NULL, 1, 1, 'Sec 2', 3, 4)",
            [],
        )
        .unwrap();
        let big_body = "Detailed explanation of theorem and proof. ".repeat(120);
        for i in 0..8 {
            let sid = if i < 4 { "sec1" } else { "sec2" };
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm1', ?3, ?4, 1, 1, NULL, 500)",
                params![format!("chk_{i}"), sid, i, format!("Chunk {i}: {big_body}")],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, created_at, updated_at)
             VALUES ('kp_sec2', ?1, 'm1', 'sec2', 'Sec 2 KP', 'Summary', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES ('kp_sec2', 'chk_7', 0.99)",
            [],
        )
        .unwrap();

        // Configure small context_window (4000 -> 55% = 2200 token budget)
        let secrets = MemoryStore::new();
        let prov = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "Test".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "http://127.0.0.1:9".to_string(),
                api_key: Some("sk-test".to_string()),
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "small-cw",
            &ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: false,
                context_window: Some(4000),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id,
                model: "small-cw".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                roles,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: std::sync::Mutex::new(conn),
            secrets: Arc::new(secrets),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });

        // 1. Scope restricted to sec2 -> only sec2 chunks
        let scope_sec2 = {
            let conn = state.db.lock().unwrap();
            resolve_scope_context(&conn, "section", "sec2", None).unwrap()
        };
        let step = SkillStepDef {
            id: "ctx".to_string(),
            step_use: crate::skills::loader::StepKind::Retrieve,
            over: None,
            role: None,
            prompt: None,
            when: None,
            with: serde_yaml_ng::from_str("top_k: 8\ninclude_neighbors: false\n").unwrap(),
            output: None,
            steps: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let out_sec2 = execute_retrieve_step(
            &state,
            &scope_sec2,
            &step,
            None,
            &env,
            &serde_json::json!({}),
        )
        .await
        .unwrap();
        let sec2_ids: Vec<String> = out_sec2["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["sectionId"].as_str().unwrap().to_string())
            .collect();
        assert!(!sec2_ids.is_empty());
        assert!(sec2_ids.iter().all(|s| s == "sec2"));

        // 2. kpIds scoping + context_window capping (< 8 chunks, includes chk_7)
        let scope_mat = {
            let conn = state.db.lock().unwrap();
            resolve_scope_context(&conn, "material", "m1", None).unwrap()
        };
        let mut step_small = step.clone();
        step_small.with = serde_yaml_ng::from_str("top_k: 8\nmax_context_tokens: 1500\n").unwrap();
        let out_kp = execute_retrieve_step(
            &state,
            &scope_mat,
            &step_small,
            None,
            &env,
            &serde_json::json!({ "kpIds": ["kp_sec2"] }),
        )
        .await
        .unwrap();
        let returned = out_kp["chunks"].as_array().unwrap();
        assert!(!returned.is_empty() && returned.len() < 8, "len={}", returned.len());
        assert!(returned.iter().any(|c| c["id"] == "chk_7"));
    }

    #[tokio::test]
    async fn execute_retrieve_step_interleaves_multi_material_under_small_context_window() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "MultiMat Scope", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'Mat 1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2),
                    ('m2', ?1, 'pdf', 'Mat 2', '/tmp/m2.pdf', 'sha2', 4, 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s1', 'm1', NULL, 0, 1, 'Sec 1', 1, 2),
                    ('s2', 'm2', NULL, 0, 1, 'Sec 2', 1, 2)",
            [],
        )
        .unwrap();

        let big_body = "Matrix decomposition and eigenvalue theory explanation. ".repeat(35);
        for i in 0..4 {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 's1', 'm1', ?2, ?3, 1, 1, NULL, 500)",
                params![format!("m1_chk_{i}"), i, format!("M1 chunk {i}: {big_body}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 's2', 'm2', ?2, ?3, 1, 1, NULL, 500)",
                params![format!("m2_chk_{i}"), i, format!("M2 chunk {i}: {big_body}")],
            )
            .unwrap();
        }

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: std::sync::Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });

        let scope = {
            let conn = state.db.lock().unwrap();
            resolve_scope_context(&conn, "course", &course.id, None).unwrap()
        };
        let step = SkillStepDef {
            id: "ctx".to_string(),
            step_use: crate::skills::loader::StepKind::Retrieve,
            over: None,
            role: None,
            prompt: None,
            when: None,
            with: serde_yaml_ng::from_str("top_k: 8\ninclude_neighbors: false\nmax_context_tokens: 1500\n").unwrap(),
            output: None,
            steps: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let out = execute_retrieve_step(
            &state,
            &scope,
            &step,
            None,
            &env,
            &serde_json::json!({}),
        )
        .await
        .unwrap();

        let chunks = out["chunks"].as_array().unwrap();
        assert!(chunks.len() >= 2 && chunks.len() < 8, "len={}", chunks.len());
        assert!(chunks.iter().any(|c| c["materialId"] == "m1"));
        assert!(chunks.iter().any(|c| c["materialId"] == "m2"));

        // Verify canonical (material_ord, ord, id) order after truncation
        let mats: Vec<&str> = chunks
            .iter()
            .map(|c| c["materialId"].as_str().unwrap())
            .collect();
        let first_m2 = mats.iter().position(|m| *m == "m2").unwrap();
        assert!(mats[..first_m2].iter().all(|m| *m == "m1"));
        assert!(mats[first_m2..].iter().all(|m| *m == "m2"));
    }

    #[tokio::test]
    async fn execute_retrieve_step_with_query_interleaves_multi_material_under_small_window() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Query MultiMat Scope", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', ?1, 'pdf', 'Mat 1', '/tmp/m1.pdf', 'sha1', 4, 'ready', ?2, ?2),
                    ('m2', ?1, 'pdf', 'Mat 2', '/tmp/m2.pdf', 'sha2', 4, 'ready', ?2, ?2),
                    ('m3', ?1, 'pdf', 'Mat 3', '/tmp/m3.pdf', 'sha3', 4, 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('s1_a', 'm1', NULL, 0, 1, 'M1 Sec A', 1, 2),
                    ('s1_b', 'm1', NULL, 1, 1, 'M1 Sec B', 3, 4),
                    ('s2_a', 'm2', NULL, 0, 1, 'M2 Sec A', 1, 2),
                    ('s2_b', 'm2', NULL, 1, 1, 'M2 Sec B', 3, 4),
                    ('s3_a', 'm3', NULL, 0, 1, 'M3 Sec A', 1, 2),
                    ('s3_b', 'm3', NULL, 1, 1, 'M3 Sec B', 3, 4)",
            [],
        )
        .unwrap();

        let eigen_body = "Eigenvalue spectral theorem proof and matrix analysis. ".repeat(35);
        let other_body = "Graph theory connectivity and spanning trees overview. ".repeat(35);
        for i in 0..4 {
            let s1 = if i < 2 { "s1_a" } else { "s1_b" };
            let s2 = if i < 2 { "s2_a" } else { "s2_b" };
            let s3 = if i < 2 { "s3_a" } else { "s3_b" };
            let m1_text = if i == 3 {
                format!("M1 chunk {i}: {eigen_body}")
            } else {
                format!("M1 chunk {i}: {other_body}")
            };
            let m3_text = if i == 3 {
                format!("M3 chunk {i}: {eigen_body}")
            } else {
                format!("M3 chunk {i}: {other_body}")
            };
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm1', ?3, ?4, 1, 1, NULL, 550)",
                params![format!("m1_chk_{i}"), s1, i, m1_text],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm2', ?3, ?4, 1, 1, NULL, 550)",
                params![format!("m2_chk_{i}"), s2, i, format!("M2 chunk {i}: {other_body}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm3', ?3, ?4, 1, 1, NULL, 550)",
                params![format!("m3_chk_{i}"), s3, i, m3_text],
            )
            .unwrap();
        }

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: std::sync::Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });

        let scope = {
            let conn = state.db.lock().unwrap();
            resolve_scope_context(&conn, "course", &course.id, None).unwrap()
        };
        let step = SkillStepDef {
            id: "ctx".to_string(),
            step_use: crate::skills::loader::StepKind::Retrieve,
            over: None,
            role: None,
            prompt: None,
            when: None,
            with: serde_yaml_ng::from_str(
                "top_k: 6\ninclude_neighbors: false\nmax_context_tokens: 1500\nquery: \"Eigenvalue\"\n",
            )
            .unwrap(),
            output: None,
            steps: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let out = execute_retrieve_step(
            &state,
            &scope,
            &step,
            None,
            &env,
            &serde_json::json!({ "kpIds": [] }),
        )
        .await
        .unwrap();

        let chunks = out["chunks"].as_array().unwrap();
        assert!(chunks.len() >= 2 && chunks.len() <= 6, "len={}", chunks.len());
        let unique_mats: HashSet<&str> = chunks
            .iter()
            .map(|c| c["materialId"].as_str().unwrap())
            .collect();
        assert!(
            unique_mats.len() >= 2,
            "expected chunks from multiple materials, got {unique_mats:?}"
        );
        let mats: Vec<&str> = chunks
            .iter()
            .map(|c| c["materialId"].as_str().unwrap())
            .collect();
        assert!(
            mats.windows(2).all(|w| w[0] <= w[1]),
            "expected canonical (material_ord, ord, id) ordering, got {mats:?}"
        );
    }

    #[test]
    fn validate_questions_v1_rejects_invalid_options_answer_keys_and_missing_rubric() {
        // Valid questions pass
        let valid = serde_json::json!({
            "questions": [
                {
                    "kind": "multi_choice",
                    "difficulty": "basic",
                    "stem": "Pick A and C",
                    "options": ["Option 1", "Option 2", "Option 3"],
                    "answer_key": "AC"
                },
                {
                    "kind": "short_answer",
                    "difficulty": "intermediate",
                    "stem": "Explain why",
                    "options": [],
                    "answer_key": "Because...",
                    "rubric": "1. State core reason (1.0)"
                }
            ]
        })
        .to_string();
        assert!(validate_json_against_schema(Some("questions_v1"), &valid).is_ok());

        // Missing answer_key rejected
        let empty_key = serde_json::json!({
            "questions": [{
                "kind": "fill_blank",
                "difficulty": "basic",
                "stem": "x = ___",
                "options": [],
                "answer_key": "   "
            }]
        })
        .to_string();
        assert!(validate_json_against_schema(Some("questions_v1"), &empty_key).is_err());

        // Choice question with <2 options rejected
        let one_opt = serde_json::json!({
            "questions": [{
                "kind": "mcq",
                "difficulty": "basic",
                "stem": "Pick one",
                "options": ["Only one"],
                "answer_key": "A"
            }]
        })
        .to_string();
        assert!(validate_json_against_schema(Some("questions_v1"), &one_opt).is_err());

        // Choice question with out-of-range answer_key rejected
        let bad_key = serde_json::json!({
            "questions": [{
                "kind": "single_choice",
                "difficulty": "basic",
                "stem": "Pick one",
                "options": ["Opt A", "Opt B"],
                "answer_key": "D"
            }]
        })
        .to_string();
        assert!(validate_json_against_schema(Some("questions_v1"), &bad_key).is_err());

        // Subjective question without rubric rejected
        let no_rubric = serde_json::json!({
            "questions": [{
                "kind": "proof",
                "difficulty": "challenge",
                "stem": "Prove theorem",
                "options": [],
                "answer_key": "QED"
            }]
        })
        .to_string();
        assert!(validate_json_against_schema(Some("questions_v1"), &no_rubric).is_err());
    }

    #[tokio::test]
    async fn execute_retrieve_step_plan_scope_with_query_hits_cross_course_and_excludes_non_plan_materials() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempfile::tempdir().unwrap();
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let c1 = course_create(&conn, "Course C1", None).unwrap();
        let c2 = course_create(&conn, "Course C2", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1_plan', ?1, 'pdf', 'InPlanC1.pdf', '/tmp/m1p.pdf', 'sha1', 2, 'ready', ?3, ?3),
                    ('m1_unrelated', ?1, 'pdf', 'OutOfPlanC1.pdf', '/tmp/m1u.pdf', 'sha2', 2, 'ready', ?3, ?3),
                    ('m2_plan', ?2, 'pdf', 'InPlanC2.pdf', '/tmp/m2p.pdf', 'sha3', 8, 'ready', ?3, ?3)",
            params![c1.id, c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_m1p', 'm1_plan', NULL, 0, 1, 'M1 Plan Sec', 1, 2),
                    ('sec_m1u', 'm1_unrelated', NULL, 0, 1, 'M1 Unrelated Sec', 1, 2),
                    ('sec_m2p', 'm2_plan', NULL, 0, 1, 'M2 Plan Sec', 1, 8)",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('chk_m1p_0', 'sec_m1p', 'm1_plan', 0, 'Linear algebra overview inside plan C1.', 1, 1, NULL, 20),
                    ('chk_m1u_hit', 'sec_m1u', 'm1_unrelated', 0, 'Quantum entanglement alpha from unrelated course material.', 1, 1, NULL, 20)",
            [],
        )
        .unwrap();
        for i in 0..6 {
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, 'sec_m2p', 'm2_plan', ?2, ?3, ?4, ?4, NULL, 20)",
                params![
                    format!("chk_m2p_{i}"),
                    i,
                    format!("Filler background chapter {i} in plan C2."),
                    i + 1
                ],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES ('chk_m2p_hit', 'sec_m2p', 'm2_plan', 6, 'Quantum entanglement target inside plan material.', 7, 7, NULL, 20)",
            [],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Cross Course Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(c1.id.clone()),
                material_ids: vec!["m1_plan".to_string(), "m2_plan".to_string()],
            },
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: std::sync::Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });

        let scope = {
            let conn = state.db.lock().unwrap();
            resolve_scope_context(&conn, "plan", &plan.id, None).unwrap()
        };
        assert_eq!(scope.course_id.as_deref(), Some(c1.id.as_str()));
        assert_eq!(scope.plan_id.as_deref(), Some(plan.id.as_str()));

        let step = SkillStepDef {
            id: "ctx".to_string(),
            step_use: crate::skills::loader::StepKind::Retrieve,
            over: None,
            role: None,
            prompt: None,
            when: None,
            with: serde_yaml_ng::from_str(
                "top_k: 5\ninclude_neighbors: false\nquery: \"quantum entanglement\"\n",
            )
            .unwrap(),
            output: None,
            steps: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let out = execute_retrieve_step(
            &state,
            &scope,
            &step,
            None,
            &env,
            &serde_json::json!({}),
        )
        .await
        .unwrap();

        let chunks = out["chunks"].as_array().unwrap();
        let chunk_ids: Vec<&str> = chunks.iter().map(|c| c["id"].as_str().unwrap()).collect();
        let mat_ids: Vec<&str> = chunks
            .iter()
            .map(|c| c["materialId"].as_str().unwrap())
            .collect();
        let sec_ids: Vec<&str> = out["sectionIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect();

        assert!(
            chunk_ids.contains(&"chk_m2p_hit"),
            "expected cross-course plan target chunk chk_m2p_hit, got {chunk_ids:?}"
        );
        assert!(
            !chunk_ids.contains(&"chk_m1u_hit"),
            "non-plan chunk chk_m1u_hit leaked into results: {chunk_ids:?}"
        );
        assert!(
            !mat_ids.contains(&"m1_unrelated"),
            "non-plan material m1_unrelated leaked into results: {mat_ids:?}"
        );
        assert!(!sec_ids.contains(&"sec_m1u"));
        assert!(
            out["formattedContext"]
                .as_str()
                .unwrap()
                .contains("chk_m2p_hit")
        );
        assert!(
            !out["formattedContext"]
                .as_str()
                .unwrap()
                .contains("chk_m1u_hit")
        );
    }

    #[test]
    fn inject_addon_guidance_appends_to_system_and_skips_fact_check_and_grading() {
        let guidance = "#### Add-on Skill: community.obsidian-markdown\nUse [[wikilinks]].";
        let rendered = "<!-- KS_SYSTEM -->\nPrimary system\n<!-- KS_USER -->\nUser context";

        // 1. Normal markdown step injects into existing System message
        let mut msgs = split_system_user_messages(rendered);
        inject_addon_guidance_into_messages(
            &mut msgs,
            "draft",
            Some("ks.learn.lecture-notes"),
            "ks-markdown",
            Some("zh-CN"),
            rendered,
            Some(guidance),
        );
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, ChatRole::System);
        assert!(msgs[0].content.contains("### Optional Add-on Skill Guidelines"));
        assert!(msgs[0].content.contains("Use [[wikilinks]]."));
        assert!(msgs[0].content.contains("`zh-CN`"));
        assert!(msgs[0].content.contains("[[cite:<chunkId>|p.<page>]]"));
        assert!(!msgs[0].content.contains("JSON schema"));
        assert!(!msgs[1].content.contains("Optional Add-on Skill Guidelines"));

        // 2. JSON step appends JSON schema preservation rule
        let mut json_msgs = split_system_user_messages(rendered);
        inject_addon_guidance_into_messages(
            &mut json_msgs,
            "generate",
            Some("ks.practice.generate"),
            "json",
            Some("en-US"),
            rendered,
            Some(guidance),
        );
        assert!(json_msgs[0].content.contains("Strictly preserve the required JSON schema"));

        // 3. fact_check and check steps are skipped
        for skip_id in ["fact_check", "check"] {
            let mut fc_msgs = split_system_user_messages(rendered);
            inject_addon_guidance_into_messages(
                &mut fc_msgs,
                skip_id,
                Some("ks.learn.lecture-notes"),
                "ks-markdown",
                Some("en-US"),
                rendered,
                Some(guidance),
            );
            assert!(
                !fc_msgs[0].content.contains("Optional Add-on Skill Guidelines"),
                "expected step id '{skip_id}' to skip add-on guidance"
            );
        }

        // 4. ks.practice.grade-subjective is skipped
        let mut grade_msgs = split_system_user_messages(rendered);
        inject_addon_guidance_into_messages(
            &mut grade_msgs,
            "grade",
            Some("ks.practice.grade-subjective"),
            "json",
            Some("en-US"),
            rendered,
            Some(guidance),
        );
        assert!(!grade_msgs[0].content.contains("Optional Add-on Skill Guidelines"));

        // 5. Already-rendered guidance is not duplicated
        let rendered_with = format!("{rendered}\n{guidance}");
        let mut dup_msgs = split_system_user_messages(&rendered_with);
        inject_addon_guidance_into_messages(
            &mut dup_msgs,
            "draft",
            Some("ks.learn.lecture-notes"),
            "ks-markdown",
            Some("en-US"),
            &rendered_with,
            Some(guidance),
        );
        assert!(!dup_msgs[0].content.contains("Optional Add-on Skill Guidelines"));

        // 6. User-only message list gets a prepended System message
        let mut user_only = vec![ChatMessage {
            role: ChatRole::User,
            content: "Hello".to_string(),
        }];
        inject_addon_guidance_into_messages(
            &mut user_only,
            "run",
            Some("custom.foo"),
            "text",
            Some("en-US"),
            "Hello",
            Some(guidance),
        );
        assert_eq!(user_only.len(), 2);
        assert_eq!(user_only[0].role, ChatRole::System);
        assert!(user_only[0].content.contains("Use [[wikilinks]]."));
    }

    #[test]
    fn resolve_role_target_fast_uses_fast_when_configured_and_falls_back_to_main() {
        let conn = open_memory().unwrap();
        let secrets = MemoryStore::new();
        let prov = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "OpenAI".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://api.openai.com/v1".to_string(),
                api_key: Some("sk-test".to_string()),
            },
        )
        .unwrap();

        assert_eq!(parse_model_role(Some("fast")).unwrap(), ModelRole::Fast);

        // Only Main configured -> Fast automatically falls back to Main
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "gpt-4o".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                roles: roles.clone(),
                ..AppSettings::default()
            },
        )
        .unwrap();

        let fallback = resolve_role_target(&conn, &secrets, ModelRole::Fast).unwrap();
        assert_eq!(fallback.role, ModelRole::Main);
        assert_eq!(fallback.model, "gpt-4o");

        // Once Fast is configured -> Fast resolves directly
        roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: prov.id,
                model: "gpt-4o-mini".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                roles,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let direct = resolve_role_target(&conn, &secrets, ModelRole::Fast).unwrap();
        assert_eq!(direct.role, ModelRole::Fast);
        assert_eq!(direct.model, "gpt-4o-mini");
    }

    #[test]
    fn enforce_prompt_token_budget_trims_oversized_user_context_and_preserves_system_and_tail() {
        let mut small = vec![
            ChatMessage {
                role: ChatRole::System,
                content: "You are a helpful academic assistant.".to_string(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: "Short question.".to_string(),
            },
        ];
        assert!(!enforce_prompt_token_budget(&mut small, 500));

        let huge_chunk = "Transformer self-attention computes scaled dot-product attention across tokens. 注意力机制支持并行计算。[[cite:chk_1|p.3]]\n"
            .repeat(120);
        let tail = "Write the final structured synthesis in English.";
        let mut msgs = vec![
            ChatMessage {
                role: ChatRole::System,
                content: "Preserve citations and KaTeX rules.".to_string(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: format!("{huge_chunk}\n\n{tail}"),
            },
        ];
        let budget = compute_prompt_token_budget(1_000);
        assert_eq!(budget, 750);
        assert!(enforce_prompt_token_budget(&mut msgs, budget));
        assert!(
            estimate_messages_tokens(&msgs) <= budget,
            "expected trimmed prompt {} <= budget {}",
            estimate_messages_tokens(&msgs),
            budget
        );
        assert_eq!(msgs[0].content, "Preserve citations and KaTeX rules.");
        assert!(msgs[1].content.contains("context truncated to fit model context window"));
        assert!(msgs[1].content.ends_with(tail));
    }

    #[test]
    fn persist_mistake_classification_preserves_open_status_without_premature_closure() {
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let course = crate::materials::course_create(&conn, "Calculus", None).unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
             VALUES ('mis_open_1', ?1, 'Compute d/dx sin(x^2)', 'knowledge_gap', 'open', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
             VALUES ('mis_res_1', ?1, 'Compute d/dx e^x', 'knowledge_gap', 'resolved', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let scope = ScopeContext {
            scope_kind: "course".to_string(),
            course_id: Some(course.id),
            material_id: None,
            plan_id: None,
            research_project_id: None,
            paper_id: None,
            paper_ids: Vec::new(),
            default_title: "Calculus".to_string(),
            materials: Vec::new(),
            sections: Vec::new(),
        };
        let payload = serde_json::json!({
            "classifications": [
                {
                    "mistake_id": "mis_open_1",
                    "error_type": "method_unknown",
                    "error_reason": "Missed chain rule inner factor",
                    "diagnosis": "Apply d/dx f(g(x)) = f'(g(x))g'(x)."
                },
                {
                    "mistake_id": "mis_res_1",
                    "error_type": "calculation_error",
                    "error_reason": "Sign slip",
                    "diagnosis": "Double-check derivative sign."
                }
            ]
        });

        let updated = persist_mistake_classification(&mut conn, &scope, None, &payload).unwrap();
        assert_eq!(updated, 2);

        let (status1, etype1, diag1): (String, String, Option<String>) = conn
            .query_row(
                "SELECT status, error_type, diagnosis FROM mistake WHERE id = 'mis_open_1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(status1, "open", "classification must not prematurely close an open mistake");
        assert_eq!(etype1, "method_unknown");
        assert!(diag1.unwrap().contains("f'(g(x))"));

        let status2: String = conn
            .query_row(
                "SELECT status FROM mistake WHERE id = 'mis_res_1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status2, "resolved");
    }

    #[test]
    fn select_balanced_paper_chunks_covers_flat_single_section_paper_start_to_end() {
        let chunks: Vec<RetrievedChunk> = (0..30)
            .map(|i| RetrievedChunk {
                id: format!("chk_{i}"),
                material_id: "mat_p1".to_string(),
                material_title: "Paper 1".to_string(),
                section_id: "sec_all".to_string(),
                section_title: "Full Paper".to_string(),
                page_start: (i / 3) + 1,
                page_end: (i / 3) + 1,
                ord: i as i64,
                material_ord: 0,
                text: format!("Chunk {i}"),
            })
            .collect();
        let picked = select_balanced_paper_chunks(chunks, 6);
        assert_eq!(picked.len(), 6);
        assert_eq!(picked.first().unwrap().ord, 0);
        assert_eq!(picked.last().unwrap().ord, 29);
        assert!(picked.windows(2).all(|w| w[0].ord < w[1].ord));
    }

    #[tokio::test]
    async fn p0_1_vision_step_enforces_data_dir_confinement_size_cap_and_magic_headers() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path();
        let materials_dir = data_dir.join("materials");
        let mistakes_dir = data_dir.join("mistakes");
        std::fs::create_dir_all(&materials_dir).unwrap();
        std::fs::create_dir_all(&mistakes_dir).unwrap();

        // Write ks.db inside data_dir (outside materials/ and mistakes/), a fake .png text file, and a real PNG
        let ks_db_path = data_dir.join("ks.db");
        std::fs::write(&ks_db_path, b"SQLite format 3\0secret database payload").unwrap();

        let fake_png = materials_dir.join("disguised.png");
        std::fs::write(&fake_png, b"SQLite format 3\0not an image").unwrap();

        let real_png = mistakes_dir.join("valid.png");
        let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        png_bytes.extend_from_slice(&[0u8; 32]);
        std::fs::write(&real_png, &png_bytes).unwrap();

        let mut total = 0u64;
        // 1. Reject reading ks.db inside data_dir
        let db_err = resolve_and_read_controlled_vision_image(
            data_dir,
            &ks_db_path.to_string_lossy(),
            &mut total,
        )
        .await
        .unwrap_err();
        assert_eq!(db_err.code, "invalid_input");

        // 2. Reject '..' traversal attempt
        let trav_err = resolve_and_read_controlled_vision_image(
            data_dir,
            "materials/../ks.db",
            &mut total,
        )
        .await
        .unwrap_err();
        assert_eq!(trav_err.code, "invalid_input");

        // 3. Reject disguised non-image file inside materials/
        let magic_err = resolve_and_read_controlled_vision_image(
            data_dir,
            &fake_png.to_string_lossy(),
            &mut total,
        )
        .await
        .unwrap_err();
        assert_eq!(magic_err.code, "invalid_input");

        // 4. Allow valid PNG inside mistakes/
        let (ok_bytes, mime) = resolve_and_read_controlled_vision_image(
            data_dir,
            "mistakes/valid.png",
            &mut total,
        )
        .await
        .unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(ok_bytes, png_bytes);
    }

    #[tokio::test]
    async fn retrieve_query_honors_section_subtree_and_persistence_enforces_scope_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let c1 = course_create(&conn, "Course 1", None).unwrap();
        let c2 = course_create(&conn, "Course 2", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_c1', ?1, 'pdf', 'C1.pdf', '/tmp/c1.pdf', 'h1', 4, 'ready', ?3, ?3),
                    ('m_c2', ?2, 'pdf', 'C2.pdf', '/tmp/c2.pdf', 'h2', 4, 'ready', ?3, ?3)",
            params![&c1.id, &c2.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_1', 'm_c1', NULL, 0, 1, 'Chapter 1', 1, 2),
                    ('sec_2', 'm_c1', NULL, 1, 1, 'Chapter 2', 3, 4),
                    ('sec_c2', 'm_c2', NULL, 0, 1, 'Other Course Sec', 1, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
             VALUES ('chk_s1_0', 'sec_1', 'm_c1', 0, 'Intro to Chapter 1 context neighbor.', 1, 1, 20),
                    ('chk_s1_1', 'sec_1', 'm_c1', 1, 'Banach contraction mapping fixed point theorem in Chapter 1.', 1, 1, 20),
                    ('chk_s2_0', 'sec_2', 'm_c1', 2, 'Banach contraction mapping out-of-section Chapter 2.', 3, 3, 20),
                    ('chk_c2_0', 'sec_c2', 'm_c2', 0, 'Other course secret chunk.', 1, 1, 20)",
            [],
        )
        .unwrap();

        // Pre-seed 2 existing KPs in Course 1 and a mistake in Course 2
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
             VALUES ('kp_old_1', ?1, 'm_c1', 'Old KP 1', 'S1', 2, 2, '[]', ?2, ?2),
                    ('kp_old_2', ?1, 'm_c1', 'Old KP 2', 'S2', 2, 2, '[]', ?2, ?2)",
            params![&c1.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, stem, error_type, status, created_at, updated_at)
             VALUES ('mis_c2_secret', ?1, 'Secret stem', 'knowledge_gap', 'open', ?2, ?2)",
            params![&c2.id, now],
        )
        .unwrap();

        // 1. persist_knowledge_points returns exact persisted_kps.len() (1, NOT 3!) and rejects cross-course chunk chk_c2_0
        let scope_c1 = resolve_scope_context(&conn, "material", "m_c1", Some(&["sec_1".to_string()])).unwrap();
        let kp_count = persist_knowledge_points(
            &mut conn,
            "task_kp_1",
            &scope_c1,
            &KnowledgePointsEnvelope {
                knowledge_points: vec![KnowledgePointPayloadItem {
                    title: "Banach Fixed Point".to_string(),
                    summary: "Contraction mapping".to_string(),
                    difficulty: 3,
                    importance: 5,
                    tags: vec!["analysis".to_string()],
                    chunk_ids: vec!["chk_s1_1".to_string(), "chk_c2_0".to_string()],
                    prerequisites: Vec::new(),
                    section_id: None,
                }],
            },
        )
        .unwrap();
        assert_eq!(kp_count, 1, "must return persisted_kps.len(), not pre-existing course KP count");
        let leaked_link: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM knowledge_point_chunk WHERE chunk_id = 'chk_c2_0')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!leaked_link, "cross-course chunk must never be linked");

        // 2. persist_mistake_classification refuses to mutate Course 2 mistake when scoped to Course 1
        let updated_mis = persist_mistake_classification(
            &mut conn,
            &scope_c1,
            None,
            &serde_json::json!({
                "mistake_id": "mis_c2_secret",
                "error_type": "calculation_error",
                "diagnosis": "Unauthorized cross-course overwrite"
            }),
        )
        .unwrap();
        assert_eq!(updated_mis, 0);

        // 3. execute_retrieve_step with query + scope.sections=['sec_1'] + include_neighbors=true
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: std::sync::Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(std::sync::Mutex::new(HashMap::new())),
        });
        let step = SkillStepDef {
            id: "ctx".to_string(),
            step_use: crate::skills::loader::StepKind::Retrieve,
            over: None,
            role: None,
            prompt: None,
            when: None,
            with: serde_yaml_ng::from_str(
                "top_k: 4\ninclude_neighbors: true\nquery: \"Banach contraction\"\n",
            )
            .unwrap(),
            output: None,
            steps: Vec::new(),
        };
        let env = minijinja::Environment::new();
        let out = execute_retrieve_step(
            &state,
            &scope_c1,
            &step,
            None,
            &env,
            &serde_json::json!({}),
        )
        .await
        .unwrap();
        let chunk_ids: Vec<&str> = out["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect();
        assert!(chunk_ids.contains(&"chk_s1_1"));
        assert!(
            chunk_ids.contains(&"chk_s1_0"),
            "expected neighbor chunk chk_s1_0 to be expanded: {chunk_ids:?}"
        );
        assert!(
            !chunk_ids.contains(&"chk_s2_0"),
            "out-of-section chunk chk_s2_0 must be excluded by scope.sections: {chunk_ids:?}"
        );
    }

    #[test]
    fn sanitize_source_chunk_strips_pua_replacement_and_mojibake_lines() {
        let dirty = concat!(
            "正常中文教材段落：特征值满足 $Av = \\lambda v$。\n",
            "ÐÅÏ¢ÂÛÃû³Æ ÄÚÈÝ¸ÅÊö ÏµÍ³¸´Ï°Ö¸ÄÏ ¡¢£¤¥¦\n",
            "残留噪声\u{FFFD}\u{E001}\u{200B}与有效文本保留。"
        );
        let clean = sanitize_source_chunk_for_prompt(dirty);
        assert!(clean.contains("正常中文教材段落"));
        assert!(!clean.contains("ÐÅÏ¢ÂÛ"));
        assert!(!clean.contains('\u{FFFD}'));
        assert!(!clean.contains('\u{E001}'));
        assert!(clean.contains("残留噪声与有效文本保留。"));
    }

    #[test]
    fn detect_garbled_llm_output_catches_corruption_without_false_positives() {
        let valid_doc = concat!(
            "# 线性代数核心复习\n\n",
            "设矩阵 $A$ 的特征值为 $\\lambda, \\alpha, \\beta, \\Sigma, \\Delta$。\n\n",
            "```python\n",
            "def eigen(a):\n    return a\n",
            "```\n\n",
            "| 概念 | 说明 |\n| --- | --- |\n| 正交矩阵 | $Q^T Q = I$ |\n"
        );
        assert_eq!(detect_garbled_llm_output(valid_doc, Some("zh-CN")), None);

        let mojibake = "正文开始：锟斤拷锟斤拷锟斤拷出现大段编码错误。";
        assert_eq!(
            detect_garbled_llm_output(mojibake, Some("zh-CN")),
            Some("mojibake_sequence")
        );

        let repeat_phrase = "核心结论：".to_string() + &"特征值分解重要结论".repeat(10);
        assert_eq!(
            detect_garbled_llm_output(&repeat_phrase, Some("zh-CN")),
            Some("runaway_repetition")
        );

        let foreign_collapse = "本节总结：\n\nهذا نص عربي عشوائي طويل جداً مع พยัญชนะไทยมั่วๆ และ кириллица текст";
        assert_eq!(
            detect_garbled_llm_output(foreign_collapse, Some("zh-CN")),
            Some("unexpected_script_gibberish")
        );
    }

    #[test]
    fn sanitize_generated_markdown_collapses_repetition_and_closes_dangling_blocks() {
        let broken = concat!(
            "## 第一章 推导\n\n",
            "$$\n",
            "E = mc^2\n",
            "## 第二章 正常正文\n\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "重复的复习总结句。\n",
            "```mermaid\n",
            "flowchart TD\n  A --> B"
        );
        let fixed = sanitize_generated_markdown(broken);
        assert!(fixed.contains("E = mc^2\n$$\n## 第二章 正常正文"));
        assert!(fixed.matches("重复的复习总结句。").count() < 6);
        assert!(fixed.ends_with("```"));
    }

    #[tokio::test]
    async fn complete_text_with_garble_guard_retries_once_and_accumulates_usage() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct FlakyGarbleProvider {
            calls: AtomicUsize,
            temps: std::sync::Mutex<Vec<Option<f32>>>,
        }

        #[async_trait::async_trait]
        impl ChatProvider for FlakyGarbleProvider {
            fn id(&self) -> &str {
                "flaky"
            }
            fn kind(&self) -> crate::providers::ProviderKind {
                crate::providers::ProviderKind::Deepseek
            }
            fn capabilities(&self, _model: &str) -> ModelCaps {
                ModelCaps {
                    vision: false,
                    json: true,
                    tools: false,
                    reasoning: false,
                    context_window: Some(64_000),
                }
            }
            async fn list_models(&self) -> AppResult<Vec<crate::llm::ModelInfo>> {
                Ok(Vec::new())
            }
            async fn chat_stream(
                &self,
                _req: crate::llm::ChatStreamRequest,
                _cancel: CancellationToken,
                _tx: tokio::sync::mpsc::UnboundedSender<crate::llm::ChatEvent>,
            ) -> AppResult<Option<Usage>> {
                Ok(None)
            }
            async fn complete_text(
                &self,
                req: TextCompletionRequest,
                _cancel: CancellationToken,
            ) -> AppResult<crate::llm::CompletionResponse> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                self.temps.lock().unwrap().push(req.temperature);
                if n == 0 {
                    Ok(crate::llm::CompletionResponse {
                        content: "复习重点：".to_string() + &"崩溃乱码重复循环".repeat(12),
                        usage: Some(Usage {
                            prompt_tokens: 100,
                            completion_tokens: 80,
                        }),
                    })
                } else {
                    Ok(crate::llm::CompletionResponse {
                        content: "## 干净的复习笔记\n\n公式：$a^2 + b^2 = c^2$。".to_string(),
                        usage: Some(Usage {
                            prompt_tokens: 120,
                            completion_tokens: 40,
                        }),
                    })
                }
            }
            async fn complete_multimodal(
                &self,
                _req: MultimodalCompletionRequest,
                _cancel: CancellationToken,
            ) -> AppResult<crate::llm::CompletionResponse> {
                unreachable!()
            }
        }

        let provider = FlakyGarbleProvider {
            calls: AtomicUsize::new(0),
            temps: std::sync::Mutex::new(Vec::new()),
        };
        let cancel = CancellationToken::new();
        let (text, usage) = complete_text_with_garble_guard(
            &provider,
            "deepseek-chat",
            vec![ChatMessage::system("sys"), ChatMessage::user("user")],
            Some("zh-CN"),
            "draft",
            &cancel,
        )
        .await
        .unwrap();

        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        assert_eq!(*provider.temps.lock().unwrap(), vec![Some(0.3), Some(0.1)]);
        assert!(text.contains("## 干净的复习笔记"));
        assert_eq!(usage.prompt_tokens, 220);
        assert_eq!(usage.completion_tokens, 120);
    }
}
