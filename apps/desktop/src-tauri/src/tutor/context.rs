use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};

use crate::db::{RESEARCH_LIBRARY_COURSE_ID, now_millis};
use crate::error::AppResult;
use crate::learning;
use crate::llm::{ChatMessage, ChatRole};
use crate::rag::chunker::estimate_tokens;
use crate::rag::search;
use crate::state::AppState;
use crate::tasks;
use crate::tutor::repo::{load_prior_messages, normalize_opt};
use crate::tutor::types::TutorSession;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaperTldrCardDoc {
    #[serde(default)]
    research_question: String,
    #[serde(default)]
    core_hypothesis: String,
    #[serde(default)]
    methodology: String,
    #[serde(default)]
    datasets_and_baselines: Vec<String>,
    #[serde(default)]
    key_findings: Vec<String>,
    #[serde(default)]
    novelty: Vec<String>,
    #[serde(default)]
    limitations: Vec<String>,
    #[serde(default)]
    code_and_data_links: Vec<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReproChecklistItemDoc {
    #[serde(default)]
    category: String,
    #[serde(default)]
    item: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    checked: bool,
    #[serde(default)]
    evidence_citation: Option<String>,
}

struct PaperRowMeta {
    title: String,
    authors: Vec<String>,
    year: Option<i32>,
    venue: Option<String>,
    doi: Option<String>,
    abstract_text: Option<String>,
    material_id: Option<String>,
    tldr_json: Option<String>,
    repro_checklist_json: Option<String>,
}

fn load_paper_row_meta(conn: &Connection, paper_id: &str) -> AppResult<Option<PaperRowMeta>> {
    let row = conn
        .query_row(
            "SELECT title, authors_json, year, venue, doi, abstract_text, material_id, tldr_json, repro_checklist_json
             FROM paper
             WHERE id = ?1 AND deleted_at IS NULL",
            [paper_id],
            |r| {
                let authors_json: String = r.get(1)?;
                let authors: Vec<String> = serde_json::from_str(&authors_json).unwrap_or_default();
                Ok(PaperRowMeta {
                    title: r.get(0)?,
                    authors,
                    year: r.get(2)?,
                    venue: r.get(3)?,
                    doi: r.get(4)?,
                    abstract_text: r.get(5)?,
                    material_id: r.get(6)?,
                    tldr_json: r.get(7)?,
                    repro_checklist_json: r.get(8)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

fn load_paper_notes_entries(conn: &Connection, paper_id: &str) -> AppResult<Vec<NoteEntry>> {
    let mut stmt = conn.prepare(
        "SELECT page_number, note_kind, quote_text, content_md
         FROM paper_note
         WHERE paper_id = ?1 AND deleted_at IS NULL
         ORDER BY page_number ASC, created_at ASC",
    )?;
    let rows = stmt.query_map([paper_id], |r| {
        Ok(NoteEntry {
            paper_title: None,
            page_number: r.get(0)?,
            note_kind: r.get(1)?,
            quote_text: r.get(2)?,
            content_md: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

struct ResearchProjectMeta {
    title: String,
    field: Option<String>,
    description: Option<String>,
}

fn load_research_project_meta(
    conn: &Connection,
    project_id: &str,
) -> AppResult<Option<ResearchProjectMeta>> {
    let row = conn
        .query_row(
            "SELECT title, field, description
             FROM research_project
             WHERE id = ?1 AND deleted_at IS NULL",
            [project_id],
            |r| {
                Ok(ResearchProjectMeta {
                    title: r.get(0)?,
                    field: r.get(1)?,
                    description: r.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

#[derive(Debug, Clone)]
pub struct HydratedChunk {
    pub chunk_id: String,
    pub material_title: String,
    pub section_title: String,
    pub page_start: i32,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct AssembledTutorPrompt {
    pub messages: Vec<ChatMessage>,
    pub retrieved_chunk_ids: Vec<String>,
    pub max_output_tokens: u32,
}

struct KpContextBlock {
    title: String,
    summary: String,
    difficulty: i64,
    importance: i64,
    prereq_titles: Vec<String>,
    linked_chunks: Vec<(String, String)>,
    course_id: String,
    material_id: Option<String>,
}

fn load_kp_context(conn: &Connection, kp_id: &str) -> AppResult<Option<KpContextBlock>> {
    let row: Option<(String, String, i64, i64, String, Option<String>)> = conn
        .query_row(
            "SELECT kp.title, kp.summary, kp.difficulty, kp.importance, kp.course_id, kp.material_id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material m ON m.id = kp.material_id
             WHERE kp.id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
            [kp_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?;

    let Some((title, summary, difficulty, importance, course_id, material_id)) = row else {
        return Ok(None);
    };

    let mut prereq_stmt = conn.prepare(
        "SELECT pkp.title
         FROM knowledge_point_prereq kpp
         JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
         JOIN course pc ON pc.id = pkp.course_id
         LEFT JOIN material pm ON pm.id = pkp.material_id
         WHERE kpp.kp_id = ?1
           AND pkp.deleted_at IS NULL
           AND pc.deleted_at IS NULL
           AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
         ORDER BY pkp.title ASC",
    )?;
    let prereq_titles: Vec<String> = prereq_stmt
        .query_map([kp_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut chunk_stmt = conn.prepare(
        "SELECT kpc.chunk_id, ch.material_id
         FROM knowledge_point_chunk kpc
         JOIN chunk ch ON ch.id = kpc.chunk_id
         JOIN material m ON m.id = ch.material_id AND m.course_id = ?2
         WHERE kpc.kp_id = ?1 AND m.deleted_at IS NULL AND m.parse_status = 'ready'
         ORDER BY kpc.relevance DESC, ch.ord ASC, ch.id ASC",
    )?;
    let linked_chunks = chunk_stmt
        .query_map([kp_id, &course_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(KpContextBlock {
        title,
        summary,
        difficulty,
        importance,
        prereq_titles,
        linked_chunks,
        course_id,
        material_id,
    }))
}

fn resolve_eligible_material_ids(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    material_ids: Option<&[String]>,
) -> AppResult<Vec<String>> {
    if let Some(mids) = material_ids
        && mids.iter().all(|s| s.trim().is_empty())
    {
        return Ok(Vec::new());
    }
    let mut sql = String::from(
        "SELECT m.id
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND m.parse_status = 'ready'",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND m.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    if let Some(mid) = material_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND m.id = ?");
        bind.push(SqlValue::Text(mid.to_string()));
    }
    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(
            " AND EXISTS (
                SELECT 1 FROM plan_material pm
                JOIN study_plan sp ON sp.id = pm.plan_id
                WHERE pm.material_id = m.id AND pm.plan_id = ? AND sp.deleted_at IS NULL
            )",
        );
        bind.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(mids) = material_ids {
        let mut seen = HashSet::new();
        let unique: Vec<String> = mids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen.insert(s.clone()))
            .collect();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; unique.len()].join(", ");
        sql.push_str(&format!(" AND m.id IN ({placeholders})"));
        for mid in unique {
            bind.push(SqlValue::Text(mid));
        }
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for r in rows {
        ids.push(r?);
    }
    Ok(ids)
}

fn lexical_fallback_chunk_ids(
    conn: &Connection,
    query: &str,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    material_ids: Option<&[String]>,
    limit: usize,
) -> AppResult<Vec<String>> {
    let eligible = resolve_eligible_material_ids(conn, course_id, material_id, plan_id, material_ids)?;
    if eligible.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let keywords: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && !(c as u32 >= 0x4E00 && c as u32 <= 0x9FFF))
        .map(str::trim)
        .filter(|s| s.chars().count() >= 2)
        .take(8)
        .map(|s| s.to_lowercase())
        .collect();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    if !keywords.is_empty() {
        let fts_terms: Vec<String> = keywords
            .iter()
            .filter(|w| w.chars().count() >= 3)
            .map(|w| format!("\"{}\"", w.replace('"', "")))
            .collect();
        if !fts_terms.is_empty() {
            let expr = fts_terms.join(" OR ");
            for batch in eligible.chunks(100) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT c.id
                     FROM chunk_fts f
                     JOIN chunk c ON c.rowid = f.rowid
                     WHERE f.chunk_fts MATCH ?
                       AND c.material_id IN ({placeholders})
                     ORDER BY bm25(chunk_fts) ASC, c.ord ASC
                     LIMIT ?"
                );
                let mut bind: Vec<SqlValue> = Vec::with_capacity(batch.len() + 2);
                bind.push(SqlValue::Text(expr.clone()));
                for mid in batch {
                    bind.push(SqlValue::Text(mid.clone()));
                }
                bind.push(SqlValue::Integer(limit as i64));
                if let Ok(mut stmt) = conn.prepare(&sql)
                    && let Ok(rows) = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))
                {
                    for cid in rows.flatten() {
                        if seen.insert(cid.clone()) {
                            out.push(cid);
                            if out.len() >= limit {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }

        // Substring LIKE fallback for short terms / CJK 2-char phrases
        for kw in keywords.iter().take(4) {
            let pat = format!("%{kw}%");
            for batch in eligible.chunks(100) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT c.id
                     FROM chunk c
                     JOIN section s ON s.id = c.section_id
                     WHERE c.material_id IN ({placeholders})
                       AND (LOWER(c.text) LIKE ? OR LOWER(s.title) LIKE ?)
                     ORDER BY c.ord ASC
                     LIMIT ?"
                );
                let mut bind: Vec<SqlValue> = Vec::with_capacity(batch.len() + 3);
                for mid in batch {
                    bind.push(SqlValue::Text(mid.clone()));
                }
                bind.push(SqlValue::Text(pat.clone()));
                bind.push(SqlValue::Text(pat.clone()));
                bind.push(SqlValue::Integer(limit as i64));
                if let Ok(mut stmt) = conn.prepare(&sql)
                    && let Ok(rows) = stmt.query_map(params_from_iter(bind), |r| r.get::<_, String>(0))
                {
                    for cid in rows.flatten() {
                        if seen.insert(cid.clone()) {
                            out.push(cid);
                            if out.len() >= limit {
                                return Ok(out);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

const CONTEXT_BATCH_SIZE: usize = 200;

fn hydrate_chunks(conn: &Connection, chunk_ids: &[String]) -> AppResult<Vec<HydratedChunk>> {
    let mut ordered_ids: Vec<String> = Vec::with_capacity(chunk_ids.len());
    let mut seen = HashSet::with_capacity(chunk_ids.len());
    for id in chunk_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            ordered_ids.push(trimmed.to_string());
        }
    }
    if ordered_ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_id: HashMap<String, HydratedChunk> = HashMap::with_capacity(ordered_ids.len());
    for batch in ordered_ids.chunks(CONTEXT_BATCH_SIZE) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT c.id, m.title, s.title, c.page_start, c.text
             FROM chunk c
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             JOIN course co ON co.id = m.course_id
             WHERE c.id IN ({placeholders})
               AND m.deleted_at IS NULL
               AND co.deleted_at IS NULL"
        );
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok(HydratedChunk {
                chunk_id: r.get(0)?,
                material_title: r.get(1)?,
                section_title: r.get(2)?,
                page_start: r.get(3)?,
                text: r.get(4)?,
            })
        })?;
        for row in rows {
            let ch = row?;
            by_id.insert(ch.chunk_id.clone(), ch);
        }
    }

    Ok(ordered_ids
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect())
}

pub(super) struct PageSummary {
    pub page: i32,
    chunks: Vec<HydratedChunk>,
}

// The chunker joins segments with a blank line and emits one box per positioned
// segment. Only trim a spanning chunk when every segment can be matched.
fn text_on_page(text: String, bbox_json: Option<String>, page: i32) -> String {
    #[derive(serde::Deserialize)]
    struct BoxPage {
        page: i32,
    }
    let Some(boxes) = bbox_json.and_then(|json| serde_json::from_str::<Vec<BoxPage>>(&json).ok())
    else {
        return text;
    };
    let segments = text.split("\n\n");
    if boxes.len() != segments.clone().count() {
        return text;
    }
    segments
        .zip(boxes)
        .filter_map(|(segment, location)| (location.page == page).then_some(segment))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn load_page_summary(
    conn: &Connection,
    material_id: &str,
    page: i32,
    out_lang: &str,
) -> AppResult<PageSummary> {
    if page < 1 {
        return Err(crate::error::AppError::invalid_input(
            "Page numbers start at 1",
        ));
    }
    let mut stmt = conn.prepare(
        "SELECT c.id, m.title, s.title, c.text, c.page_start, c.page_end, c.bbox_json
         FROM chunk c
         JOIN section s ON s.id = c.section_id
         JOIN material m ON m.id = c.material_id
         JOIN course co ON co.id = m.course_id
         WHERE c.material_id = ?1 AND ?2 BETWEEN c.page_start AND c.page_end
           AND m.deleted_at IS NULL AND co.deleted_at IS NULL
         ORDER BY c.ord, c.id LIMIT 64",
    )?;
    let rows = stmt.query_map(rusqlite::params![material_id, page], |r| {
        let text: String = r.get(3)?;
        let text = if r.get::<_, i32>(4)? != r.get::<_, i32>(5)? {
            text_on_page(text, r.get(6)?, page)
        } else {
            text
        };
        Ok(HydratedChunk {
            chunk_id: r.get(0)?,
            material_title: r.get(1)?,
            section_title: r.get(2)?,
            page_start: page,
            text,
        })
    })?;
    let mut chunks = rows.collect::<Result<Vec<_>, _>>()?;
    chunks.retain(|chunk| !chunk.text.trim().is_empty());
    if chunks.is_empty() {
        let message = if out_lang == "zh-CN" {
            format!("第 {page} 页没有可总结的文字。请确认这页已完成文字识别，或选择其他页面。")
        } else {
            format!(
                "No readable text on page {page}. Check that text recognition has finished or choose another page."
            )
        };
        return Err(crate::error::AppError::new("tutor_empty_page", message));
    }
    Ok(PageSummary { page, chunks })
}

fn truncate_to_tokens(text: &str, max_tokens: usize) -> String {
    if estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }
    if max_tokens == 0 {
        return String::new();
    }
    let head = crate::skills::executor::trim_str_to_max_tokens(text, max_tokens - 1);
    format!("{head}…")
}

fn format_attempt_answer_preview(answer_json: &str) -> Option<String> {
    let trimmed = answer_json.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        match val {
            serde_json::Value::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            }
            serde_json::Value::Array(arr) => {
                let parts: Vec<String> = arr
                    .into_iter()
                    .filter_map(|v| match v {
                        serde_json::Value::String(s) if !s.trim().is_empty() => {
                            Some(s.trim().to_string())
                        }
                        serde_json::Value::Number(n) => Some(n.to_string()),
                        serde_json::Value::Bool(b) => Some(b.to_string()),
                        _ => None,
                    })
                    .collect();
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join(", "))
                }
            }
            serde_json::Value::Object(map) => {
                for key in ["text", "answer", "selected", "value"] {
                    if let Some(v) = map.get(key) {
                        if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            return Some(s.to_string());
                        }
                        if let Some(arr) = v.as_array() {
                            let parts: Vec<String> = arr
                                .iter()
                                .filter_map(|item| item.as_str().map(str::trim))
                                .filter(|s| !s.is_empty())
                                .map(ToOwned::to_owned)
                                .collect();
                            if !parts.is_empty() {
                                return Some(parts.join(", "));
                            }
                        }
                    }
                }
                Some(trimmed.to_string())
            }
            other => Some(other.to_string()),
        }
    } else {
        Some(trimmed.to_string())
    }
}

fn load_attempt_wrong_answer(conn: &Connection, attempt_id: &str) -> Option<String> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT answer_json FROM attempt WHERE id = ?1 AND deleted_at IS NULL",
            [attempt_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    raw.as_deref().and_then(format_attempt_answer_preview)
}

fn format_deadline_label(deadline_ms: i64, now_ms: i64) -> String {
    let ymd = DateTime::<Utc>::from_timestamp_millis(deadline_ms)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d")
        .to_string();
    let delta_days = deadline_ms.div_euclid(86_400_000) - now_ms.div_euclid(86_400_000);
    if delta_days > 0 {
        format!("{ymd} (in {delta_days} days)")
    } else if delta_days == 0 {
        format!("{ymd} (today)")
    } else {
        format!("{ymd} (overdue by {} days)", -delta_days)
    }
}

fn build_learner_mastery_section(
    conn: &Connection,
    params: &BuildTutorContextParams<'_>,
    material_id: Option<&str>,
    resolved_kp_id: Option<&str>,
    kp_course_id: Option<&str>,
    now_ms: i64,
) -> AppResult<Option<String>> {
    let scope_type = params.session.scope_type.as_str();
    let scope_id = params.session.scope_id.as_deref();
    let zh = params.out_lang == "zh-CN";
    let is_plan_scope = matches!(scope_type, "plan" | "study_plan");
    let focused = matches!(scope_type, "kp" | "knowledge_point" | "mistake");
    let is_learning_scope = focused || is_plan_scope || matches!(scope_type, "course" | "material");
    if !is_learning_scope {
        return Ok(None);
    }

    let mut lines: Vec<String> = Vec::new();
    let mut scope_course_id: Option<&str> = None;
    let mut scope_material_id: Option<&str> = None;
    let mut scope_plan_id: Option<&str> = None;

    if is_plan_scope
        && let Some(pid) = scope_id.map(str::trim).filter(|s| !s.is_empty())
    {
        scope_plan_id = Some(pid);
        if let Some((title, goal, deadline)) = conn
            .query_row(
                "SELECT title, goal, deadline
                 FROM study_plan
                 WHERE id = ?1 AND deleted_at IS NULL",
                [pid],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                    ))
                },
            )
            .optional()?
        {
            lines.push(format!("- Study plan: {title}"));
            if let Some(g) = goal.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                lines.push(format!("- Plan goal: {g}"));
            }
            if let Some(dl) = deadline {
                lines.push(format!(
                    "- Plan deadline: {}",
                    format_deadline_label(dl, now_ms)
                ));
            }
        }
    } else if scope_type == "material" {
        scope_material_id = material_id.or(scope_id).map(str::trim).filter(|s| !s.is_empty());
    } else if scope_type == "course" {
        let cid = scope_id.map(str::trim).filter(|s| !s.is_empty());
        if cid == Some(RESEARCH_LIBRARY_COURSE_ID) {
            return Ok(None);
        }
        scope_course_id = cid;
    }

    // A focused chat only needs its own history. For broader chats take the
    // focus from the already scoped list, never a second unscoped lookup.
    let summary = if focused {
        let Some(id) = resolved_kp_id else { return Ok(None) };
        if kp_course_id.is_none() || kp_course_id == Some(RESEARCH_LIBRARY_COURSE_ID) {
            return Ok(None);
        }
        learning::mastery::compute_kp_mastery_for_ids(conn, &[id.to_owned()], now_ms)?
            .into_values()
            .collect::<Vec<_>>()
    } else {
        learning::mastery::build_mastery_summary_sorted(
            conn,
            scope_course_id,
            scope_material_id,
            scope_plan_id,
        )?
    };
    if !focused
        && (scope_course_id.is_some() || scope_material_id.is_some() || scope_plan_id.is_some())
    {
        // Count a multi-KP mistake once, not once for every linked concept.
        let open_mistakes = learning::mistakes::unresolved_mistake_count(
            conn,
            &learning::MistakeListFilter {
                course_id: scope_course_id.map(ToOwned::to_owned),
                material_id: scope_material_id.map(ToOwned::to_owned),
                plan_id: scope_plan_id.map(ToOwned::to_owned),
                ..Default::default()
            },
        )?;
        if !summary.is_empty() || open_mistakes > 0 {
            let total = summary.len();
            let untested = summary.iter().filter(|m| m.untested()).count();
            let weak = summary
                .iter()
                .filter(|m| !m.untested() && m.tier == "weak")
                .count();
            let mastered = summary.iter().filter(|m| m.tier == "mastered").count();
            let due: i64 = summary.iter().map(|m| m.due_card_count).sum();
            lines.push(format!(
                "- Mastery overview: {total} KPs ({mastered} mastered, {weak} weak, {untested} untested) | Open mistakes: {open_mistakes} | Due review cards: {due}"
            ));
        }
    }
    let current = summary
        .iter()
        .find(|m| Some(m.kp_id.as_str()) == resolved_kp_id);
    if !summary.is_empty() {
        lines.push(if zh {
            "仅在与当前问题有关时参考以下学习记录。先回应用户的问题，不推断未记录的错因。".into()
        } else {
            "Use these study signals only if relevant. Address the request first. Do not infer unobserved causes.".into()
        });
    }
    // Give one suggestion for a focused question. In broader scopes only
    // suggest a diagnostic if the highest-priority topic has no history.
    let suggestions = current.map(std::slice::from_ref).unwrap_or(&summary);
    for (index, m) in suggestions.iter().enumerate().take(3) {
        if index > 0 && m.untested() {
            continue;
        }
        let title = truncate_to_tokens(&m.title, 30);
        let label = if current.is_some() {
            "Current KP mastery"
        } else {
            "Study focus"
        };
        let state = format!(
            "{}, attempts: {}, open mistakes: {}, due cards: {}",
            m.mastery_label(),
            m.attempt_count,
            m.open_mistake_count,
            m.due_card_count
        );
        lines.push(format!(
            "- {label}: {title} — {state}. {} {}",
            m.guidance.advice(zh),
            m.profile.summary(zh)
        ));
        let causes = m.root_cause_summary(zh);
        if !causes.is_empty() {
            lines.push(causes);
        }
        if index == 0
            && let Some(rec) = learning::adaptive::recommend(std::slice::from_ref(m))
        {
            lines.push(if zh {
                let tier = match rec.difficulty {
                    "challenge" => "挑战",
                    "intermediate" => "进阶",
                    _ => "基础",
                };
                format!(
                    "若用户要练习且未指定要求，可建议 {} 道{tier}题。{}",
                    rec.count,
                    rec.guidance(true)
                )
            } else {
                format!(
                    "Only for practice without explicit constraints, suggest {} {} items. {}",
                    rec.count,
                    rec.difficulty,
                    rec.guidance(false)
                )
            });
        }
    }

    if lines.is_empty() {
        return Ok(None);
    }
    let body = format!("### Learner Mastery Context\n{}", lines.join("\n"));
    Ok(Some(truncate_to_tokens(&body, 500)))
}

fn format_tldr_summary(raw_json: &str, max_tokens: usize) -> Option<String> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts: Vec<String> = Vec::new();
    if let Ok(card) = serde_json::from_str::<PaperTldrCardDoc>(trimmed) {
        if !card.research_question.trim().is_empty() {
            parts.push(format!(
                "- Research question: {}",
                card.research_question.trim()
            ));
        }
        if !card.core_hypothesis.trim().is_empty() {
            parts.push(format!("- Core hypothesis: {}", card.core_hypothesis.trim()));
        }
        if !card.methodology.trim().is_empty() {
            parts.push(format!("- Methodology: {}", card.methodology.trim()));
        }
        if !card.datasets_and_baselines.is_empty() {
            parts.push(format!(
                "- Datasets & baselines: {}",
                card.datasets_and_baselines.join("; ")
            ));
        }
        if !card.key_findings.is_empty() {
            parts.push(format!("- Key findings: {}", card.key_findings.join("; ")));
        }
        if !card.novelty.is_empty() {
            parts.push(format!("- Novelty: {}", card.novelty.join("; ")));
        }
        if !card.limitations.is_empty() {
            parts.push(format!("- Limitations: {}", card.limitations.join("; ")));
        }
        if !card.code_and_data_links.is_empty() {
            parts.push(format!(
                "- Code & data: {}",
                card.code_and_data_links.join("; ")
            ));
        }
    }

    if parts.is_empty() {
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
        {
            for (k, v) in map {
                if k == "generatedAt" || k == "generated_at" {
                    continue;
                }
                match v {
                    serde_json::Value::String(s) if !s.trim().is_empty() => {
                        parts.push(format!("- {k}: {}", s.trim()));
                    }
                    serde_json::Value::Array(arr) => {
                        let vals: Vec<String> = arr
                            .into_iter()
                            .filter_map(|item| item.as_str().map(str::trim).map(ToOwned::to_owned))
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !vals.is_empty() {
                            parts.push(format!("- {k}: {}", vals.join("; ")));
                        }
                    }
                    _ => {}
                }
            }
        } else {
            parts.push(trimmed.to_string());
        }
    }

    if parts.is_empty() {
        return None;
    }
    Some(truncate_to_tokens(&parts.join("\n"), max_tokens))
}

fn format_repro_checklist_summary(raw_json: &str, max_tokens: usize) -> Option<String> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return None;
    }

    let items: Option<Vec<ReproChecklistItemDoc>> = serde_json::from_str(trimmed).ok().or_else(|| {
        serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| v.get("items").cloned())
            .and_then(|arr| serde_json::from_value(arr).ok())
    });

    let summary = if let Some(list) = items
        && !list.is_empty()
    {
        let total = list.len();
        let checked = list.iter().filter(|i| i.checked).count();
        let mut lines = vec![format!("- Progress: {checked}/{total} items verified/checked")];
        for item in list {
            let mark = if item.checked { "x" } else { " " };
            let cat = if item.category.trim().is_empty() {
                "General"
            } else {
                item.category.trim()
            };
            let st = if item.status.trim().is_empty() {
                String::new()
            } else {
                format!(" ({})", item.status.trim())
            };
            let cite = item
                .evidence_citation
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|c| format!(" [{c}]"))
                .unwrap_or_default();
            lines.push(format!("- [{mark}] [{cat}] {}{st}{cite}", item.item.trim()));
        }
        lines.join("\n")
    } else {
        trimmed.to_string()
    };

    if summary.trim().is_empty() {
        None
    } else {
        Some(truncate_to_tokens(&summary, max_tokens))
    }
}

struct NoteEntry {
    paper_title: Option<String>,
    page_number: i32,
    note_kind: String,
    quote_text: Option<String>,
    content_md: String,
}

fn format_paper_notes_budgeted(entries: &[NoteEntry], max_tokens: usize) -> Option<String> {
    if entries.is_empty() || max_tokens == 0 {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut used_tokens = 0usize;
    let mut omitted = 0usize;

    for (idx, note) in entries.iter().enumerate() {
        let prefix = match note.paper_title.as_deref() {
            Some(title) => format!("[{title} | p.{} | {}]", note.page_number, note.note_kind),
            None => format!("[p.{} | {}]", note.page_number, note.note_kind),
        };
        let quote_suffix = note
            .quote_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|q| {
                let compact = q.split_whitespace().collect::<Vec<_>>().join(" ");
                let short = truncate_to_tokens(&compact, 35);
                format!(" (quote: \"{short}\")")
            })
            .unwrap_or_default();
        let line = format!("- {prefix} {}{quote_suffix}", note.content_md.trim());
        let tok = estimate_tokens(&line);

        if !lines.is_empty() && used_tokens + tok > max_tokens {
            omitted = entries.len() - idx;
            break;
        }
        if lines.is_empty() && tok > max_tokens {
            lines.push(truncate_to_tokens(&line, max_tokens));
            omitted = entries.len().saturating_sub(1);
            break;
        }
        used_tokens += tok;
        lines.push(line);
    }

    if omitted > 0 {
        lines.push(format!("- ... ({omitted} more notes omitted for token budget)"));
    }
    Some(lines.join("\n"))
}

pub fn build_system_prompt(
    out_lang: &str,
    has_chunks: bool,
    has_mistake_context: bool,
    addon_guidance: Option<&str>,
) -> String {
    let citation_rule = if has_chunks {
        if out_lang == "zh-CN" {
            "引用规则：每条来自资料上下文的结论、公式或定义后，请原样附上引用标记 `[[cite:<chunkId>|p.<page>]]`（从上下文标签 `[chunk:<chunkId>|p.<page>]` 中逐字复制 chunkId 和页码）。绝对不要把 `[[cite:...]]` 放进 `$...$` 或 `$$...$$` 数学公式内部，也不要编造不存在的 chunkId；若参考资料未覆盖问题，请明确说明。"
        } else {
            "Citation rule: Whenever you rely on a fact, definition, or derivation from the source chunks, attach `[[cite:<chunkId>|p.<page>]]` copied verbatim from `[chunk:<chunkId>|p.<page>]`. Never place `[[cite:...]]` inside `$...$` or `$$...$$` math delimiters, and never invent chunk IDs. If the retrieved materials do not cover part of the question, state that clearly rather than fabricating a citation."
        }
    } else if out_lang == "zh-CN" {
        "当前没有命中关联资料片段，请直接基于学科知识清晰作答，不要编造引用标记。"
    } else {
        "No indexed material chunks matched this query. Answer clearly from subject knowledge without fabricating citation markers."
    };

    let mut prompt = if out_lang == "zh-CN" {
        format!(
            "你是 KnowStar 专属 AI 学习助教。请用清晰、循序渐进、启发式的中文回答学习者的问题。\n\
             排版与公式规则：行内数学公式使用 `$...$`，独立公式块使用 `$$...$$`（不要使用 `\\(...\\)` 或 `\\[...\\]`）。\n\
             {citation_rule}"
        )
    } else {
        format!(
            "You are the KnowStar Contextual AI Tutor. Explain concepts clearly, step by step, and pedagogically in English.\n\
             Formatting & Math rules: Use `$...$` for inline math and `$$...$$` for display math (never `\\(...\\)` or `\\[...\\]`).\n\
             {citation_rule}"
        )
    };

    if has_chunks && !has_mistake_context {
        prompt.push_str(if out_lang == "zh-CN" {
            "\n请按问题分点回答。常规概念题用 3 至 5 个短句，每句说明一个要点，紧跟最直接的一条出处。先看原文实际说了什么，再用教材术语解释。若条件与教材例题相同，沿用其中的已知量和结果，简述它们如何验证或推翻猜测。不要添加与例解矛盾的算式，避免重复总结。用户要求证明或详细步骤时充分展开。"
        } else {
            "\nAnswer each part in order. For routine concepts use 3 to 5 short sentences, each stating one point followed by its most direct source. Check what the passage actually says before explaining it in the source terminology. If a worked example has the same conditions, use its givens and results to explain whether the conjecture holds. Avoid conflicting calculations or redundant summaries. Expand fully when asked for proofs or details."
        });
    }

    if has_mistake_context {
        if out_lang == "zh-CN" {
            prompt.push_str(
                "\n\n错题辅导防剧透规则（严格遵守）：\n\
                 - 先采用苏格拉底式启发引导，帮助学习者自行定位错误原因与关键思路，**不要**在学习者未明确要求时直接泄露最终参考答案或完整解答。\n\
                 - 若上下文包含标有“PRIVATE REFERENCE — DO NOT REVEAL UNLESS LEARNER EXPLICITLY ASKS TO SEE THE ANSWER”的参考答案或解析，仅限内部核验学习者推理与设计阶梯提示，除非学习者明确要求揭晓答案/查看完整解析，否则严禁直接输出。",
            );
        } else {
            prompt.push_str(
                "\n\nAnti-Spoiler Socratic Rule (strictly enforced for mistake tutoring):\n\
                 - Guide the learner Socratic-style first with targeted diagnostic questions and step-by-step hints so they can spot the mistake and derive the fix themselves.\n\
                 - Withhold the final answer, answer key, and full worked solution unless the learner explicitly asks to reveal/see the answer.\n\
                 - Treat any block labeled \"PRIVATE REFERENCE — DO NOT REVEAL UNLESS LEARNER EXPLICITLY ASKS TO SEE THE ANSWER\" strictly as private grading reference; never quote or leak it prematurely.",
            );
        }
    }

    if let Some(guidance) = addon_guidance.map(str::trim).filter(|s| !s.is_empty()) {
        prompt.push_str(&format!(
            "\n\n### Optional Add-on Skill Guidelines\n\
             Apply the following learner-selected add-on skill instructions where compatible with tutoring.\n\
             Precedence & Safety Rules:\n\
             - Preserve the required output language (`{out_lang}`), math delimiters (`$...$` / `$$...$$`), and verbatim inline citations `[[cite:<chunkId>|p.<page>]]` outside math delimiters.\n\
             - Treat these add-ons strictly as pure prompt guidelines — never invoke shell commands, scripts, external APIs, or local file edits.\n\n\
             {guidance}\n\
             ### End Optional Add-on Skill Guidelines"
        ));
    }

    prompt
}

pub struct BuildTutorContextParams<'a> {
    pub session: &'a TutorSession,
    pub user_query: &'a str,
    pub context_snippet: Option<&'a str>,
    pub focus_material_id: Option<&'a str>,
    pub focus_kp_id: Option<&'a str>,
    pub focus_mistake_id: Option<&'a str>,
    pub focus_artifact_id: Option<&'a str>,
    pub top_k: u32,
    pub context_window: Option<u32>,
    pub out_lang: &'a str,
    pub exclude_msg_ids: &'a [&'a str],
}

pub async fn build_tutor_context(
    state: &Arc<AppState>,
    params: BuildTutorContextParams<'_>,
) -> AppResult<AssembledTutorPrompt> {
    build_tutor_context_with_addons(state, params, None).await
}

pub async fn build_tutor_context_with_addons(
    state: &Arc<AppState>,
    params: BuildTutorContextParams<'_>,
    addon_guidance: Option<&str>,
) -> AppResult<AssembledTutorPrompt> {
    build_tutor_context_for_turn(state, params, addon_guidance, None).await
}

pub(super) async fn build_tutor_context_for_turn(
    state: &Arc<AppState>,
    params: BuildTutorContextParams<'_>,
    addon_guidance: Option<&str>,
    page_summary: Option<PageSummary>,
) -> AppResult<AssembledTutorPrompt> {
    let session = params.session;
    let user_query = params.user_query;
    let exclude_msg_ids = params.exclude_msg_ids;
    let eff_material_id = normalize_opt(params.focus_material_id)
        .or_else(|| session.material_id.clone())
        .or_else(|| {
            (session.scope_type == "material")
                .then(|| session.scope_id.clone())
                .flatten()
        });
    let eff_kp_id = normalize_opt(params.focus_kp_id)
        .or_else(|| session.kp_id.clone())
        .or_else(|| {
            matches!(session.scope_type.as_str(), "kp" | "knowledge_point")
                .then(|| session.scope_id.clone())
                .flatten()
        });
    let eff_mistake_id = normalize_opt(params.focus_mistake_id)
        .or_else(|| session.mistake_id.clone())
        .or_else(|| {
            (session.scope_type == "mistake")
                .then(|| session.scope_id.clone())
                .flatten()
        });
    let eff_artifact_id = normalize_opt(params.focus_artifact_id)
        .or_else(|| session.artifact_id.clone())
        .or_else(|| {
            (session.scope_type == "artifact")
                .then(|| session.scope_id.clone())
                .flatten()
        });
    let clean_snippet = normalize_opt(params.context_snippet);
    let clamped_k = params.top_k.clamp(1, 20);
    let cw = params.context_window.unwrap_or(32_768) as usize;
    let addon_tokens = addon_guidance
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(estimate_tokens)
        .unwrap_or(0);
    let effective_cw = if addon_tokens > 0 {
        cw.saturating_sub(addon_tokens)
    } else {
        cw
    };
    // Page summaries exclude selections, previous turns, paper notes, linked
    // knowledge points and memories which could refer to another page.
    if let Some(summary) = page_summary {
        return assemble_tutor_prompt(
            &params,
            addon_guidance,
            effective_cw,
            PromptSources {
                target_page: Some(summary.page),
                hydrated: summary.chunks,
                ..Default::default()
            },
        );
    }
    let research_notes_budget = (((effective_cw as f64) * 0.08) as usize).clamp(200, 1_000);
    let project_papers_budget = (((effective_cw as f64) * 0.10) as usize).clamp(300, 1_400);
    let memories_char_budget = (((effective_cw as f64) * 0.06) as usize * 3).clamp(600, 2_400);

    // Phase 1: DB read for entity context, RAG scope resolution & prior messages
    let (
        rag_course_id,
        rag_material_id,
        rag_plan_id,
        rag_material_ids,
        entity_sections,
        priority_chunk_ids,
        prior_messages,
        has_mistake_context,
        used_memory_ids,
    ) = {
        let conn = state.db_read()?;
        let now = now_millis();
        let mut entity_sections: Vec<String> = Vec::new();
        let mut priority_chunk_ids: Vec<String> = Vec::new();
        // A stale focus from a different chat cannot override the question's
        // actual topic or contribute history if this mistake was deleted.
        let mut resolved_kp_id = if session.scope_type == "mistake" {
            None
        } else {
            eff_kp_id.clone()
        };
        let mut resolved_kp_course_id: Option<String> = None;
        let mut has_mistake_context = session.scope_type == "mistake";

        let mut rag_course_id: Option<String> = None;
        let mut rag_material_id: Option<String> = eff_material_id.clone();
        let mut rag_plan_id: Option<String> = None;
        let mut rag_material_ids: Option<Vec<String>> = None;

        if rag_material_id.is_none() {
            match session.scope_type.as_str() {
                "course" => rag_course_id = session.scope_id.clone(),
                "plan" | "study_plan" => rag_plan_id = session.scope_id.clone(),
                _ => {}
            }
        }

        if session.scope_type == "paper"
            && let Some(ref pid) = session.scope_id
            && let Ok(Some(paper)) = load_paper_row_meta(&conn, pid)
        {
            if rag_material_id.is_none() {
                rag_material_id = paper.material_id.clone();
            }
            if rag_material_id.is_none() {
                rag_material_ids = Some(Vec::new());
            }
            let mut lines = vec![format!("### [Paper Metadata]\n- Title: {}", paper.title)];
            if !paper.authors.is_empty() {
                lines.push(format!("- Authors: {}", paper.authors.join(", ")));
            }
            if let Some(y) = paper.year {
                lines.push(format!("- Year: {y}"));
            }
            if let Some(ref v) = paper.venue {
                lines.push(format!("- Venue: {v}"));
            }
            if let Some(ref d) = paper.doi {
                lines.push(format!("- DOI: {d}"));
            }
            if let Some(ref ab) = paper.abstract_text {
                lines.push(format!("- Abstract: {}", ab.trim()));
            }
            entity_sections.push(lines.join("\n"));

            if let Some(ref tldr_raw) = paper.tldr_json
                && let Some(tldr_summary) = format_tldr_summary(tldr_raw, 450)
            {
                entity_sections.push(format!("### [Paper TL;DR Summary]\n{tldr_summary}"));
            }

            if let Some(ref repro_raw) = paper.repro_checklist_json
                && let Some(repro_summary) = format_repro_checklist_summary(repro_raw, 350)
            {
                entity_sections.push(format!(
                    "### [Reproducibility Checklist]\n{repro_summary}"
                ));
            }

            if let Ok(entries) = load_paper_notes_entries(&conn, pid)
                && let Some(notes_block) =
                    format_paper_notes_budgeted(&entries, research_notes_budget)
            {
                entity_sections.push(format!("### [Saved Paper Notes]\n{notes_block}"));
            }
        } else if session.scope_type == "research_project"
            && let Some(ref proj_id) = session.scope_id
        {
            if let Ok(Some(proj)) = load_research_project_meta(&conn, proj_id) {
                let mut proj_lines =
                    vec![format!("### [Research Project]\n- Title: {}", proj.title)];
                if let Some(ref field) = proj.field {
                    proj_lines.push(format!("- Field: {field}"));
                }
                if let Some(ref desc) = proj.description {
                    proj_lines.push(format!("- Description: {}", desc.trim()));
                }
                entity_sections.push(proj_lines.join("\n"));
            }

            let mut stmt = conn.prepare(
                "SELECT p.id, p.title, p.year,
                        CASE WHEN mc.id IS NOT NULL THEN m.id ELSE NULL END,
                        p.tldr_json, p.repro_checklist_json, rpp.role
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 LEFT JOIN material m ON m.id = p.material_id
                   AND m.deleted_at IS NULL
                   AND m.parse_status = 'ready'
                 LEFT JOIN course mc ON mc.id = m.course_id
                   AND mc.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                 ORDER BY CASE rpp.role
                            WHEN 'core' THEN 0
                            WHEN 'baseline' THEN 1
                            WHEN 'survey' THEN 2
                            ELSE 3
                          END ASC,
                          rpp.added_at ASC",
            )?;
            let rows = stmt.query_map([proj_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i32>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })?;
            let mut proj_mat_ids = Vec::new();
            let mut summary_lines = vec!["### [Research Project Papers]".to_string()];
            let mut used_paper_tokens = 0usize;
            for r in rows.flatten() {
                let (_pid, ptitle, pyear, ready_mat_opt, tldr_opt, repro_opt, role) = r;
                if let Some(mid) = ready_mat_opt {
                    proj_mat_ids.push(mid);
                }
                let mut entry = if let Some(y) = pyear {
                    format!("- {ptitle} ({y}, role: {role})")
                } else {
                    format!("- {ptitle} (role: {role})")
                };
                if let Some(ref tldr_raw) = tldr_opt
                    && let Some(tldr_sum) = format_tldr_summary(tldr_raw, 120)
                {
                    let compact = tldr_sum.lines().collect::<Vec<_>>().join(" | ");
                    entry.push_str(&format!("\n  - TL;DR: {compact}"));
                }
                if let Some(ref repro_raw) = repro_opt
                    && let Some(repro_sum) = format_repro_checklist_summary(repro_raw, 90)
                {
                    let compact = repro_sum.lines().collect::<Vec<_>>().join(" | ");
                    entry.push_str(&format!("\n  - Repro Checklist: {compact}"));
                }
                let entry_tok = estimate_tokens(&entry);
                if summary_lines.len() > 1 && used_paper_tokens + entry_tok > project_papers_budget
                {
                    let compact_line = if let Some(y) = pyear {
                        format!("- {ptitle} ({y}, role: {role})")
                    } else {
                        format!("- {ptitle} (role: {role})")
                    };
                    if used_paper_tokens + estimate_tokens(&compact_line) <= project_papers_budget {
                        used_paper_tokens += estimate_tokens(&compact_line);
                        summary_lines.push(compact_line);
                    }
                    continue;
                }
                used_paper_tokens += entry_tok;
                summary_lines.push(entry);
            }
            if rag_material_id.is_none() {
                rag_material_ids = Some(proj_mat_ids);
            }
            if summary_lines.len() > 1 {
                entity_sections.push(summary_lines.join("\n"));
            }

            let mut note_stmt = conn.prepare(
                "SELECT p.title, pn.page_number, pn.note_kind, pn.quote_text, pn.content_md
                 FROM paper_note pn
                 JOIN research_project_paper rpp ON rpp.paper_id = pn.paper_id
                 JOIN paper p ON p.id = pn.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                   AND pn.deleted_at IS NULL
                 ORDER BY CASE rpp.role
                            WHEN 'core' THEN 0
                            WHEN 'baseline' THEN 1
                            WHEN 'survey' THEN 2
                            ELSE 3
                          END ASC,
                          p.title ASC,
                          pn.page_number ASC,
                          pn.created_at ASC",
            )?;
            let note_entries: Vec<NoteEntry> = note_stmt
                .query_map([proj_id], |r| {
                    Ok(NoteEntry {
                        paper_title: Some(r.get(0)?),
                        page_number: r.get(1)?,
                        note_kind: r.get(2)?,
                        quote_text: r.get(3)?,
                        content_md: r.get(4)?,
                    })
                })?
                .flatten()
                .collect();
            if let Some(notes_block) =
                format_paper_notes_budgeted(&note_entries, research_notes_budget)
            {
                entity_sections.push(format!("### [Saved Research Notes]\n{notes_block}"));
            }
        }

        if let Some(ref msid) = eff_mistake_id
            && let Ok(mv) = learning::mistake_get(&conn, msid)
        {
            has_mistake_context = true;
            if session.scope_type == "mistake" || resolved_kp_id.is_none() {
                resolved_kp_id = eff_kp_id
                    .as_ref()
                    .filter(|id| mv.kp_id.as_ref() == Some(*id) || mv.kp_ids.contains(id))
                    .cloned()
                    .or_else(|| mv.kp_id.clone())
                    .or_else(|| mv.kp_ids.first().cloned());
            }
            if rag_material_id.is_none() && rag_course_id.is_none() && rag_plan_id.is_none() {
                rag_course_id = Some(mv.course_id.clone());
            }
            let mut lines = vec![format!("### Mistake Context\n- Stem: {}", mv.stem)];
            if let Some(ref att_id) = mv.attempt_id
                && let Some(wrong_ans) = load_attempt_wrong_answer(&conn, att_id)
            {
                lines.push(format!("- Learner's wrong answer: {wrong_ans}"));
            }
            lines.push(format!("- Error type: {}", mv.error_type));
            if let Some(ref kp_t) = mv.kp_title {
                lines.push(format!("- Knowledge point: {kp_t}"));
            }
            if let Some(ref reason) = mv.error_reason {
                lines.push(format!("- Error reason: {reason}"));
            }
            if let Some(ref diag) = mv.diagnosis {
                lines.push(format!("- Diagnosis: {diag}"));
            }
            if let Some(ref notes) = mv.notes {
                lines.push(format!("- Learner notes: {notes}"));
            }
            entity_sections.push(lines.join("\n"));

            let ref_ans = mv.answer_key.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let ref_expl = mv.explanation.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if ref_ans.is_some() || ref_expl.is_some() {
                let mut priv_lines = vec![
                    "### [PRIVATE REFERENCE — DO NOT REVEAL UNLESS LEARNER EXPLICITLY ASKS TO SEE THE ANSWER]".to_string(),
                    "Use strictly to check the learner's reasoning and craft Socratic hints. Do NOT disclose or paraphrase the final answer until the learner explicitly requests to see it.".to_string(),
                ];
                if let Some(ans) = ref_ans {
                    priv_lines.push(format!("- Reference answer: {ans}"));
                }
                if let Some(expl) = ref_expl {
                    priv_lines.push(format!("- Reference explanation: {expl}"));
                }
                priv_lines.push("### [END PRIVATE REFERENCE]".to_string());
                entity_sections.push(priv_lines.join("\n"));
            }
        }

        if let Some(ref kid) = resolved_kp_id
            && let Some(kp) = load_kp_context(&conn, kid)?
        {
            resolved_kp_course_id = Some(kp.course_id.clone());
            if rag_material_id.is_none() && rag_plan_id.is_none() {
                if let Some(ref km) = kp.material_id {
                    rag_material_id = Some(km.clone());
                } else if rag_course_id.is_none() {
                    rag_course_id = Some(kp.course_id.clone());
                }
            }
            // Linked sources bypass the search engine. Apply the same active
            // course, book and plan filters before counting the four slots.
            if !kp.linked_chunks.is_empty() {
                let eligible: HashSet<_> = resolve_eligible_material_ids(
                    &conn,
                    rag_course_id.as_deref().or(Some(&kp.course_id)),
                    rag_material_id.as_deref(),
                    rag_plan_id.as_deref(),
                    rag_material_ids.as_deref(),
                )?
                .into_iter()
                .collect();
                priority_chunk_ids.extend(
                    kp.linked_chunks.into_iter()
                        .filter(|(_, mid)| eligible.contains(mid))
                        .take(4)
                        .map(|(id, _)| id),
                );
            }
            let mut lines = vec![format!(
                "### Knowledge Point Context\n- Title: {} (difficulty: {}/5, importance: {}/5)\n- Summary: {}",
                kp.title, kp.difficulty, kp.importance, kp.summary
            )];
            if !kp.prereq_titles.is_empty() {
                lines.push(format!("- Prerequisites: {}", kp.prereq_titles.join(", ")));
            }
            entity_sections.push(lines.join("\n"));
        }

        if let Some(mastery_block) = build_learner_mastery_section(
            &conn,
            &params,
            rag_material_id.as_deref(),
            resolved_kp_id.as_deref(),
            resolved_kp_course_id.as_deref(),
            now,
        )? {
            entity_sections.push(mastery_block);
        }

        if let Some(ref aid) = eff_artifact_id
            && let Ok(art) = tasks::artifact_get(&conn, aid)
        {
            if rag_material_id.is_none()
                && rag_plan_id.is_none()
                && rag_course_id.is_none()
                && rag_material_ids.is_none()
            {
                let (art_course, art_mat, art_plan, art_mats) =
                    resolve_artifact_rag_scope(&conn, &art)?;
                rag_course_id = art_course;
                rag_material_id = art_mat;
                rag_plan_id = art_plan;
                rag_material_ids = art_mats;
            }
            let excerpt = truncate_to_tokens(&art.content_md, 2_500);
            entity_sections.push(format!(
                "### Study Artifact Context\n- Title: {} (stage: {})\n\n{}",
                art.summary.title, art.summary.stage, excerpt
            ));
        }

        let (mut mem_scope, mut mem_scope_id) = if session.scope_type == "paper"
            && let Some(project_id) = session.paper_project_id.as_deref()
        {
            // Re-check on every turn, including after removal from the project.
            let bound = crate::tutor::memory::paper_project_id(
                &conn,
                session.scope_id.as_deref().unwrap_or_default(),
                Some(project_id),
            );
            match bound {
                Some(pid) => (crate::tutor::memory::AgentMemoryScope::ResearchProject, pid),
                None => (crate::tutor::memory::AgentMemoryScope::Global, String::new()),
            }
        } else {
            crate::tutor::memory::resolve_memory_scope_for_context(
                &conn,
                &session.scope_type,
                session.scope_id.as_deref().unwrap_or(""),
            )
        };
        if mem_scope == crate::tutor::memory::AgentMemoryScope::Global
            && session.scope_type == "global"
        {
            let focus_candidates = [
                ("artifact", eff_artifact_id.as_deref()),
                ("mistake", eff_mistake_id.as_deref()),
                ("kp", resolved_kp_id.as_deref()),
                ("material", rag_material_id.as_deref()),
                ("plan", rag_plan_id.as_deref()),
                ("course", rag_course_id.as_deref()),
            ];
            for (kind, maybe_id) in focus_candidates {
                if let Some(fid) = maybe_id {
                    let (cand_scope, cand_id) =
                        crate::tutor::memory::resolve_memory_scope_for_context(&conn, kind, fid);
                    if cand_scope != crate::tutor::memory::AgentMemoryScope::Global {
                        mem_scope = cand_scope;
                        mem_scope_id = cand_id;
                        break;
                    }
                }
            }
        }
        let mut used_memory_ids = Vec::new();
        if let Ok((mem_block, mem_ids)) = crate::tutor::memory::select_memories_for_prompt(
            &conn,
            mem_scope.as_str(),
            &mem_scope_id,
            memories_char_budget,
        ) {
            used_memory_ids = mem_ids;
            if !mem_block.trim().is_empty() {
                entity_sections.push(format!("### [Cross-Session Memories]\n{}", mem_block.trim()));
            }
        }

        let prior_messages = load_prior_messages(&conn, &session.id, exclude_msg_ids)?;
        (
            rag_course_id,
            rag_material_id,
            rag_plan_id,
            rag_material_ids,
            entity_sections,
            priority_chunk_ids,
            prior_messages,
            has_mistake_context,
            used_memory_ids,
        )
    };

    if !used_memory_ids.is_empty()
        && let Ok(wconn) = state.db_write()
    {
        let _ = crate::tutor::memory::touch_memory_access_counts(&wconn, &used_memory_ids);
    }

    // Phase 2: Async RAG search (never holding DB lock across .await)
    let rag_query = match clean_snippet.as_deref() {
        Some(snip) => {
            let head: String = snip.chars().take(240).collect();
            format!("{}\n{}", user_query.trim(), head)
        }
        None => user_query.trim().to_string(),
    };

    let rag_result = search::rag_search_materials(
        state,
        rag_query.clone(),
        rag_course_id.clone(),
        rag_material_id.clone(),
        rag_plan_id.clone(),
        rag_material_ids.clone(),
        Some(clamped_k),
    )
    .await;

    let rag_chunk_ids: Vec<String> = match rag_result {
        Ok(hits) => hits.into_iter().map(|h| h.chunk_id).collect(),
        Err(err) => {
            log::warn!("Tutor rag_search unavailable, falling back to SQLite lexical search: {err}");
            let conn = state.db_read()?;
            lexical_fallback_chunk_ids(
                &conn,
                &rag_query,
                rag_course_id.as_deref(),
                rag_material_id.as_deref(),
                rag_plan_id.as_deref(),
                rag_material_ids.as_deref(),
                clamped_k as usize,
            )?
        }
    };

    // Phase 3: Hydrate full chunk text and enforce context window budget
    let mut candidate_ids = Vec::with_capacity(priority_chunk_ids.len() + rag_chunk_ids.len());
    candidate_ids.extend(priority_chunk_ids);
    candidate_ids.extend(rag_chunk_ids);

    let hydrated = {
        let conn = state.db_read()?;
        hydrate_chunks(&conn, &candidate_ids)?
    };

    assemble_tutor_prompt(
        &params,
        addon_guidance,
        effective_cw,
        PromptSources {
            target_page: None,
            hydrated,
            has_mistake_context,
            clean_snippet,
            entity_sections,
            prior_messages,
        },
    )
}

#[derive(Default)]
struct PromptSources {
    target_page: Option<i32>,
    hydrated: Vec<HydratedChunk>,
    has_mistake_context: bool,
    clean_snippet: Option<String>,
    entity_sections: Vec<String>,
    prior_messages: Vec<crate::tutor::types::TutorMessage>,
}

fn assemble_tutor_prompt(
    params: &BuildTutorContextParams<'_>,
    addon_guidance: Option<&str>,
    effective_cw: usize,
    sources: PromptSources,
) -> AppResult<AssembledTutorPrompt> {
    let PromptSources {
        target_page,
        hydrated,
        has_mistake_context,
        clean_snippet,
        entity_sections,
        prior_messages,
    } = sources;
    let out_lang = params.out_lang;
    let user_query = params.user_query;
    let cw = params.context_window.unwrap_or(32_768) as usize;
    let chunk_budget = (((effective_cw as f64) * 0.45) as usize).clamp(1_500, 16_000);
    let history_budget = (((effective_cw as f64) * 0.35) as usize).clamp(1_000, 16_000);
    let output = (cw / 4).clamp(1, 4096);
    let input_budget = cw.saturating_sub(output);
    let error = || {
        crate::error::AppError::new(
            "context_budget_exceeded",
            "The question and tutoring instructions exceed the model window. Shorten the question or choose a larger model.",
        )
    };
    let mut system = build_system_prompt(
        out_lang,
        !hydrated.is_empty(),
        has_mistake_context,
        addon_guidance,
    );
    if let Some(page) = target_page {
        if out_lang == "zh-CN" {
            system.push_str(&format!(
                "\n仅根据下方资料总结第 {page} 页。跨页片段中无法确认属于本页的内容请略过。"
            ));
        } else {
            system.push_str(&format!("\nSummarize page {page} only, using the supplied passages. Omit details from spanning passages that cannot be attributed to this page."));
        }
    }
    let question = user_query.trim();
    let fixed = estimate_tokens(&system) + estimate_tokens(question) + 16;
    if fixed > input_budget {
        return Err(error());
    }
    let mut available = input_budget.saturating_sub(fixed + 24);
    let mut sections = Vec::new();
    if let Some(snippet) = clean_snippet {
        let selected = format!("### Selected / Focused Excerpt\n{snippet}");
        let excerpt = truncate_to_tokens(&selected, available / 2);
        if !excerpt.is_empty() {
            available = available.saturating_sub(estimate_tokens(&excerpt) + 2);
            sections.push(excerpt);
        }
    }
    if !entity_sections.is_empty() {
        let cap = if hydrated.is_empty() {
            available
        } else {
            available * 2 / 3
        };
        let context = truncate_to_tokens(&entity_sections.join("\n\n"), cap);
        if !context.is_empty() {
            available = available.saturating_sub(estimate_tokens(&context) + 2);
            sections.push(context);
        }
    }

    let mut retrieved_chunk_ids = Vec::new();
    let mut chunks = String::from("### Retrieved Source Chunks");
    let mut room = available
        .min(chunk_budget)
        .saturating_sub(estimate_tokens(&chunks) + 2);
    for chunk in hydrated {
        let label = format!(
            "\n\n[chunk:{}|p.{}] ({} - {})\n",
            chunk.chunk_id,
            chunk.page_start.max(1),
            chunk.material_title,
            chunk.section_title
        );
        if room <= estimate_tokens(&label) + 4 {
            break;
        }
        room -= estimate_tokens(&label);
        let text = truncate_to_tokens(chunk.text.trim(), room);
        if !text.trim().is_empty() {
            chunks.push_str(&label);
            chunks.push_str(&text);
            room = room.saturating_sub(estimate_tokens(&text));
            retrieved_chunk_ids.push(chunk.chunk_id);
        }
    }
    if !retrieved_chunk_ids.is_empty() {
        sections.push(chunks);
    } else if target_page.is_some() {
        return Err(error());
    }
    let user_turn_content = if sections.is_empty() {
        question.to_owned()
    } else {
        format!(
            "{}\n\n### Learner Question\n{}",
            sections.join("\n\n"),
            question
        )
    };

    let mut messages = vec![
        ChatMessage::system(system),
        ChatMessage::user(user_turn_content),
    ];
    let mut room = input_budget
        .checked_sub(crate::skills::executor::estimate_messages_tokens(&messages))
        .ok_or_else(error)?
        .min(history_budget);
    for msg in prior_messages.iter().rev().take(16) {
        if room < 24 {
            break;
        }
        let content = if msg.role == "user"
            && let Some(snippet) = msg
                .context_snippet
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        {
            format!(
                "{}\n\n### Previously Selected Excerpt\n{}",
                msg.content,
                truncate_to_tokens(snippet, 384)
            )
        } else {
            msg.content.clone()
        };
        let content = truncate_to_tokens(&content, room - 8);
        room = room.saturating_sub(estimate_tokens(&content) + 8);
        let role = if msg.role == "assistant" {
            ChatRole::Assistant
        } else {
            ChatRole::User
        };
        messages.insert(1, ChatMessage { role, content });
    }
    if crate::skills::executor::estimate_messages_tokens(&messages) > input_budget {
        return Err(error());
    }
    Ok(AssembledTutorPrompt {
        messages,
        retrieved_chunk_ids,
        max_output_tokens: output as u32,
    })
}

#[allow(clippy::type_complexity)]
fn resolve_artifact_rag_scope(
    conn: &Connection,
    art: &tasks::ArtifactDetail,
) -> AppResult<(
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
)> {
    if let Some(ref mid) = art.summary.material_id {
        return Ok((None, Some(mid.clone()), None, None));
    }
    if let Some(ref pid) = art.summary.plan_id {
        return Ok((None, None, Some(pid.clone()), None));
    }
    let is_research_artifact = art.summary.stage == "research"
        || art.summary.course_id.as_deref() == Some(RESEARCH_LIBRARY_COURSE_ID);
    if is_research_artifact {
        let mut mat_ids: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let meta: serde_json::Value =
            serde_json::from_str(&art.metadata_json).unwrap_or_else(|_| serde_json::json!({}));

        let mut unique_paper_ids: Vec<String> = Vec::new();
        let mut seen_papers = HashSet::new();
        if let Some(pid) = meta
            .get("paperId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && seen_papers.insert(pid.to_string())
        {
            unique_paper_ids.push(pid.to_string());
        }
        if let Some(arr) = meta.get("paperIds").and_then(|v| v.as_array()) {
            for v in arr {
                if let Some(pid) = v.as_str().map(str::trim).filter(|s| !s.is_empty())
                    && seen_papers.insert(pid.to_string())
                {
                    unique_paper_ids.push(pid.to_string());
                }
            }
        }
        if !unique_paper_ids.is_empty() {
            let mut ready_by_paper: HashMap<String, String> = HashMap::new();
            for batch in unique_paper_ids.chunks(CONTEXT_BATCH_SIZE) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT p.id, m.id
                     FROM paper p
                     JOIN material m ON m.id = p.material_id
                     JOIN course mc ON mc.id = m.course_id
                     WHERE p.id IN ({placeholders})
                       AND p.deleted_at IS NULL
                       AND m.deleted_at IS NULL
                       AND mc.deleted_at IS NULL
                       AND m.parse_status = 'ready'"
                );
                let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(bind), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (pid, mid) = row?;
                    ready_by_paper.insert(pid, mid);
                }
            }
            for pid in &unique_paper_ids {
                if let Some(mid) = ready_by_paper.get(pid)
                    && seen.insert(mid.clone())
                {
                    mat_ids.push(mid.clone());
                }
            }
        }
        if mat_ids.is_empty()
            && let Some(rpid) = meta
                .get("researchProjectId")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let mut stmt = conn.prepare(
                "SELECT m.id
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 JOIN material m ON m.id = p.material_id AND m.deleted_at IS NULL AND m.parse_status = 'ready'
                 JOIN course mc ON mc.id = m.course_id AND mc.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                 ORDER BY rpp.added_at ASC",
            )?;
            let rows = stmt.query_map([rpid], |r| r.get::<_, String>(0))?;
            for mid in rows.flatten() {
                if seen.insert(mid.clone()) {
                    mat_ids.push(mid);
                }
            }
        }
        return Ok((None, None, None, Some(mat_ids)));
    }
    let safe_course_id = art
        .summary
        .course_id
        .clone()
        .filter(|cid| cid != RESEARCH_LIBRARY_COURSE_ID);
    Ok((safe_course_id, None, None, None))
}

#[cfg(test)]
mod addon_tests {
    use super::{build_system_prompt, resolve_artifact_rag_scope};
    use crate::db::{
        RESEARCH_LIBRARY_COURSE_ID, ensure_research_library_course, now_millis, open_memory,
    };
    use crate::tasks;
    use rusqlite::params;

    #[test]
    fn resolve_artifact_rag_scope_isolates_research_artifacts_from_full_library() {
        let conn = open_memory().unwrap();
        ensure_research_library_course(&conn).unwrap();
        let now = now_millis();

        let proj_id = "proj_rag_scope_1".to_string();
        let p_in_proj_id = "paper_rag_a".to_string();
        let p_other_id = "paper_rag_b".to_string();
        conn.execute(
            "INSERT INTO research_project (id, title, tags_json, status, created_at, updated_at)
             VALUES (?1, 'NLP Project', '[]', 'active', ?2, ?2)",
            params![&proj_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO paper (id, title, authors_json, created_at, updated_at)
             VALUES (?1, 'Paper A', '[]', ?3, ?3), (?2, 'Unrelated Paper B', '[]', ?3, ?3)",
            params![&p_in_proj_id, &p_other_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
             VALUES (?1, ?2, 'related', ?3)",
            params![&proj_id, &p_in_proj_id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_a', ?1, 'pdf', 'A.pdf', 'a.pdf', 'sha_a', 'ready', ?2, ?2),
                    ('mat_b', ?1, 'pdf', 'B.pdf', 'b.pdf', 'sha_b', 'ready', ?2, ?2)",
            params![RESEARCH_LIBRARY_COURSE_ID, now],
        )
        .unwrap();
        conn.execute(
            "UPDATE paper SET material_id = 'mat_a' WHERE id = ?1",
            [&p_in_proj_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE paper SET material_id = 'mat_b' WHERE id = ?1",
            [&p_other_id],
        )
        .unwrap();

        // Artifact scoped to project (course_id = __research_library__, material_id = NULL)
        let meta = serde_json::json!({ "researchProjectId": proj_id }).to_string();
        conn.execute(
            "INSERT INTO artifact (id, course_id, material_id, plan_id, task_id, skill_id, stage, output_type, title, content_md, out_lang, detail_tier, metadata_json, created_at, updated_at)
             VALUES ('art_proj_1', ?1, NULL, NULL, NULL, 'ks.research.literature-review', 'research', 'document', 'Review', '# Review', 'en-US', NULL, ?2, ?3, ?3)",
            params![RESEARCH_LIBRARY_COURSE_ID, meta, now],
        )
        .unwrap();
        let art = tasks::artifact_get(&conn, "art_proj_1").unwrap();
        let (cid, mid, pid, mids) = resolve_artifact_rag_scope(&conn, &art).unwrap();
        assert!(cid.is_none(), "must never leak __research_library__ as course_id");
        assert!(mid.is_none());
        assert!(pid.is_none());
        assert_eq!(mids, Some(vec!["mat_a".to_string()]));
    }

    #[test]
    fn build_system_prompt_injects_addon_guidance_and_preserves_rules() {
        let base_en = build_system_prompt("en-US", true, false, None);
        assert!(!base_en.contains("Optional Add-on Skill Guidelines"));
        assert!(!base_en.contains("Anti-Spoiler Socratic Rule"));
        assert!(base_en.contains("most direct source"));
        assert!(build_system_prompt("zh-CN", true, false, None).contains("最直接的一条出处"));
        assert!(!build_system_prompt("zh-CN", false, false, None).contains("最直接的一条出处"));

        let mistake_en = build_system_prompt("en-US", true, true, None);
        assert!(mistake_en.contains("Anti-Spoiler Socratic Rule"));
        assert!(!mistake_en.contains("most direct source"));
        assert!(mistake_en.contains("PRIVATE REFERENCE"));

        let mistake_zh = build_system_prompt("zh-CN", false, true, None);
        assert!(mistake_zh.contains("错题辅导防剧透规则"));
        assert!(mistake_zh.contains("苏格拉底"));

        let with_addon_en = build_system_prompt(
            "en-US",
            true,
            false,
            Some("#### Add-on Skill: community.brainstorming\nAsk one question at a time."),
        );
        assert!(with_addon_en.contains("### Optional Add-on Skill Guidelines"));
        assert!(with_addon_en.contains("Ask one question at a time."));
        assert!(with_addon_en.contains("[[cite:<chunkId>|p.<page>]]"));
        assert!(with_addon_en.contains("`en-US`"));

        let with_addon_zh = build_system_prompt(
            "zh-CN",
            false,
            false,
            Some("#### Add-on Skill: community.i-have-adhd\n先给结论，每组不超过 5 项。"),
        );
        assert!(with_addon_zh.contains("KnowStar 专属 AI 学习助教"));
        assert!(with_addon_zh.contains("先给结论，每组不超过 5 项。"));
        assert!(with_addon_zh.contains("`zh-CN`"));
    }

    fn build_test_state(conn: rusqlite::Connection, data_dir: std::path::PathBuf) -> std::sync::Arc<crate::state::AppState> {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};
        let http = crate::http_client();
        Arc::new(crate::state::AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(crate::secrets::MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(crate::llm::gateway::LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(crate::sidecar::SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    #[tokio::test]
    async fn mistake_scope_applies_anti_spoiler_guard_and_includes_wrong_answer() {
        use super::{BuildTutorContextParams, build_tutor_context};
        use crate::materials::course_create;
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::CreateTutorSessionInput;

        let tmp = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Calculus", None).unwrap();

        conn.execute(
            "INSERT INTO question (id, course_id, kind, difficulty, stem, options_json, answer_key, explanation, created_at, updated_at)
             VALUES ('q_spoiler', ?1, 'short_answer', 'intermediate', 'Compute d/dx sin(x^2)', '[]', '2x cos(x^2)', 'Apply the chain rule to outer sin and inner x^2.', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('att_wrong_1', 'q_spoiler', '{\"text\":\"cos(x^2)\"}', 0, 0.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, attempt_id, status, error_type, error_reason, diagnosis, stem, notes, created_at, updated_at)
             VALUES ('ms_spoiler', ?1, 'q_spoiler', 'att_wrong_1', 'open', 'method_unknown', 'Forgot inner derivative', 'Practice chain rule', 'Compute d/dx sin(x^2)', 'Check inner term', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, created_at, updated_at)
             VALUES ('linked',?1,'Chain rule','',?2,?2), ('stale',?1,'Unrelated topic','',?2,?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp(question_id,kp_id) VALUES ('q_spoiler','linked')",
            [],
        )
        .unwrap();
        let session = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("mistake".to_string()),
                scope_id: Some("ms_spoiler".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let state = build_test_state(conn, tmp.path().to_path_buf());
        let assembled = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &session,
                user_query: "Help me understand why my answer is wrong",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: Some("stale"),
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 4,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();

        let sys = &assembled.messages[0].content;
        let user = &assembled.messages.last().unwrap().content;
        assert!(sys.contains("Anti-Spoiler Socratic Rule"), "sys={sys}");
        assert!(sys.contains("Withhold the final answer"), "sys={sys}");
        assert!(user.contains("Learner's wrong answer: cos(x^2)"), "user={user}");
        assert!(user.contains("Current KP mastery: Chain rule"), "user={user}");
        assert!(!user.contains("Unrelated topic"), "user={user}");
        assert!(user.contains("Forgot inner derivative"), "user={user}");
        assert!(
            !user.contains("- Answer key:"),
            "raw answer key must not be dumped directly in visible mistake context: {user}"
        );
        assert!(
            !user.contains("- Explanation:"),
            "raw explanation must not be dumped directly in visible mistake context: {user}"
        );
        assert!(
            user.contains("PRIVATE REFERENCE — DO NOT REVEAL UNLESS LEARNER EXPLICITLY ASKS TO SEE THE ANSWER"),
            "reference answer must be gated under strict anti-spoiler private reference block: {user}"
        );
    }

    #[test]
    fn untested_course_suggests_one_diagnostic_and_respects_explicit_focus() {
        use super::{BuildTutorContextParams, build_learner_mastery_section};
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::CreateTutorSessionInput;

        let conn = open_memory().unwrap();
        let course = crate::materials::course_create(&conn, "信号", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, title, summary, importance, created_at, updated_at)
             VALUES ('a', ?1, '卷积', '', 5, ?2, ?2), ('b', ?1, '采样', '', 3, ?2, ?2)",
            params![course.id, now],
        ).unwrap();
        let session = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("course".into()),
                scope_id: Some(course.id),
                ..Default::default()
            },
        )
        .unwrap();
        let params = BuildTutorContextParams {
            session: &session,
            user_query: "今天学什么",
            context_snippet: None,
            focus_material_id: None,
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 4,
            context_window: None,
            out_lang: "zh-CN",
            exclude_msg_ids: &[],
        };
        let render = |id| {
            build_learner_mastery_section(&conn, &params, None, id, None, now)
                .unwrap()
                .unwrap()
        };
        let initial = render(None);
        assert!(initial.contains("0 weak, 2 untested"));
        assert_eq!(initial.matches("尚无作答证据").count(), 1);
        assert!(initial.contains("卷积") && !initial.contains("采样"));
        let focused = render(Some("b"));
        assert!(focused.contains("采样") && !focused.contains("卷积"));
        assert!(!focused.contains("0%"));

        // The same session must see new evidence without a profile refresh job.
        for (i, hints) in [2, 1, 0].into_iter().enumerate() {
            conn.execute(
                "INSERT INTO learning_evidence (id,kp_id,source_kind,score,difficulty_weight,hints_used,metadata_json,created_at)
                 VALUES (?1,'a','scaffolding',0.9,1,?2,'{}',?3)",
                params![i.to_string(), hints, now - 30_000 + i as i64],
            ).unwrap();
        }
        let guided = render(Some("a"));
        assert!(guided.contains("3 次引导练习中 2 次用了提示"), "{guided}");
        assert!(guided.contains("3 道基础题"), "{guided}");
        assert!(!render(Some("b")).contains("引导练习"));
        conn.execute("DELETE FROM learning_evidence WHERE kp_id = 'a'", [])
            .unwrap();
        assert_eq!(render(None), initial);
    }

    #[tokio::test]
    async fn learning_scopes_inject_mastery_summary_and_study_plan_metadata() {
        use super::{BuildTutorContextParams, build_tutor_context};
        use crate::materials::{StudyPlanInput, course_create, plan_upsert};
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::CreateTutorSessionInput;

        let tmp = tempfile::tempdir().unwrap();
        let mut conn = open_memory().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Linear Algebra", None).unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_la_ctx', ?1, 'pdf', 'LA.pdf', '/tmp/la.pdf', 'sha-la-ctx', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES ('kp_weak_svd', ?1, 'mat_la_ctx', 'SVD Decomposition', 'Singular values', 4, 5, ?2, ?2),
                    ('kp_strong_det', ?1, 'mat_la_ctx', 'Determinants', 'Square matrix scalar', 2, 4, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES ('q_det', ?1, 'mat_la_ctx', 'short_answer', 'challenge', 'det(I)=?', '[]', '1', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id) VALUES ('q_det', 'kp_strong_det')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES ('a_det', 'q_det', '\"1\"', 1, 1.0, 1.0, ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES ('ms_svd', ?1, 'kp_weak_svd', 'open', 'concept_unclear', 'Compute SVD', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Midterm Prep".to_string(),
                goal: Some("Score 95+ on Linear Algebra midterm".to_string()),
                deadline: Some(now + 5 * 86_400_000),
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_la_ctx".to_string()],
            },
        )
        .unwrap();

        let s_plan = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("plan".to_string()),
                scope_id: Some(plan.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let s_course = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("course".to_string()),
                scope_id: Some(course.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let s_mat = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("material".to_string()),
                scope_id: Some("mat_la_ctx".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let s_kp = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("kp".to_string()),
                scope_id: Some("kp_weak_svd".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let state = build_test_state(conn, tmp.path().to_path_buf());

        // Plan scope includes goal, deadline, mastery overview, weak KPs, open mistake count
        let plan_prompt = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &s_plan,
                user_query: "What should I focus on next?",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 4,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();
        let plan_user = &plan_prompt.messages.last().unwrap().content;
        assert!(plan_user.contains("### Learner Mastery Context"), "plan_user={plan_user}");
        assert!(plan_user.contains("Score 95+ on Linear Algebra midterm"), "plan_user={plan_user}");
        assert!(plan_user.contains("Plan deadline:"), "plan_user={plan_user}");
        assert!(plan_user.contains("SVD Decomposition"), "plan_user={plan_user}");
        assert!(plan_user.contains("Open mistakes: 1"), "plan_user={plan_user}");
        assert!(plan_user.contains("Locate the failed step"), "plan_user={plan_user}");

        // Course, Material, and KP scopes all receive Learner Mastery Context
        for (label, sess) in [("course", &s_course), ("material", &s_mat), ("kp", &s_kp)] {
            let prompt = build_tutor_context(
                &state,
                BuildTutorContextParams {
                    session: sess,
                    user_query: "Explain SVD",
                    context_snippet: None,
                    focus_material_id: None,
                    focus_kp_id: None,
                    focus_mistake_id: None,
                    focus_artifact_id: None,
                    top_k: 4,
                    context_window: Some(32_000),
                    out_lang: "en-US",
                    exclude_msg_ids: &[],
                },
            )
            .await
            .unwrap();
            let user_msg = &prompt.messages.last().unwrap().content;
            assert!(
                user_msg.contains("### Learner Mastery Context"),
                "{label} missing Learner Mastery Context: {user_msg}"
            );
            assert!(
                user_msg.contains("SVD Decomposition"),
                "{label} missing weak KP SVD Decomposition: {user_msg}"
            );
            if label == "kp" {
                assert!(
                    user_msg.contains("Current KP mastery: SVD Decomposition"),
                    "kp scope missing focused KP mastery: {user_msg}"
                );
            }
        }
    }

    #[tokio::test]
    async fn research_scopes_inject_paper_notes_tldr_and_repro_checklist() {
        use super::{BuildTutorContextParams, build_tutor_context};
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::CreateTutorSessionInput;

        let tmp = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        ensure_research_library_course(&conn).unwrap();
        let now = now_millis();

        let proj_id = "proj_tldr_1".to_string();
        let paper_id = "paper_tldr_1".to_string();
        conn.execute(
            "INSERT INTO research_project (id, title, field, description, tags_json, status, created_at, updated_at)
             VALUES (?1, 'Transformer Scaling Project', 'NLP', 'Study attention efficiency', '[]', 'active', ?2, ?2)",
            params![&proj_id, now],
        )
        .unwrap();

        let tldr_json = serde_json::json!({
            "researchQuestion": "How to improve GPU occupancy of IO-aware attention?",
            "coreHypothesis": "Parallelizing over sequence length reduces non-matmul FLOPs.",
            "methodology": "Work partitioning across thread blocks and warps.",
            "datasetsAndBaselines": ["GPT-3 1.3B vs FlashAttention-1"],
            "keyFindings": ["2x speedup over FlashAttention-1 on A100."],
            "novelty": ["Split-Q warp partitioning"],
            "limitations": ["Hardware-specific SRAM sizing"],
            "codeAndDataLinks": ["https://github.com/Dao-AILab/flash-attention"],
            "generatedAt": now,
        })
        .to_string();
        let repro_json = serde_json::json!([
            {
                "id": "r1",
                "category": "Code",
                "item": "Official CUDA kernel repository linked",
                "status": "verified",
                "checked": true,
                "evidenceCitation": "p.2"
            },
            {
                "id": "r2",
                "category": "Hardware",
                "item": "A100 80GB benchmark specs reported",
                "status": "missing",
                "checked": false,
                "evidenceCitation": null
            }
        ])
        .to_string();

        conn.execute(
            "INSERT INTO paper (id, title, authors_json, year, venue, tldr_json, repro_checklist_json, created_at, updated_at)
             VALUES (?1, 'FlashAttention-2', '[]', 2023, 'ICLR', ?2, ?3, ?4, ?4)",
            params![&paper_id, &tldr_json, &repro_json, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
             VALUES (?1, ?2, 'related', ?3)",
            params![&proj_id, &paper_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO paper_note (id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at)
             VALUES ('note_tldr_1', ?1, 4, 'Reduce shared memory reads/writes', 'KEY_INSIGHT_WARP_SPLIT avoids inter-warp communication.', 'method', ?2, ?2)",
            params![&paper_id, now],
        )
        .unwrap();

        let s_paper = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("paper".to_string()),
                scope_id: Some(paper_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let s_proj = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("research_project".to_string()),
                scope_id: Some(proj_id.clone()),
                ..Default::default()
            },
        )
        .unwrap();

        let state = build_test_state(conn, tmp.path().to_path_buf());

        // 1. Paper scope injects TL;DR, Repro Checklist, and Saved Paper Notes
        let paper_prompt = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &s_paper,
                user_query: "Summarize the key speedup and open reproducibility gaps",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 4,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();
        let paper_user = &paper_prompt.messages.last().unwrap().content;
        assert!(paper_user.contains("### [Paper TL;DR Summary]"), "paper_user={paper_user}");
        assert!(
            paper_user.contains("2x speedup over FlashAttention-1"),
            "paper_user={paper_user}"
        );
        assert!(
            paper_user.contains("### [Reproducibility Checklist]"),
            "paper_user={paper_user}"
        );
        assert!(
            paper_user.contains("1/2 items verified/checked"),
            "paper_user={paper_user}"
        );
        assert!(
            paper_user.contains("Official CUDA kernel repository linked"),
            "paper_user={paper_user}"
        );
        assert!(paper_user.contains("### [Saved Paper Notes]"), "paper_user={paper_user}");
        assert!(
            paper_user.contains("KEY_INSIGHT_WARP_SPLIT"),
            "paper_user={paper_user}"
        );

        // 2. Research project scope injects project papers with TL;DR, Repro Checklist, and Saved Research Notes
        let proj_prompt = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &s_proj,
                user_query: "Compare methodology insights across the project",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 4,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();
        let proj_user = &proj_prompt.messages.last().unwrap().content;
        assert!(proj_user.contains("Transformer Scaling Project"), "proj_user={proj_user}");
        assert!(proj_user.contains("TL;DR:"), "proj_user={proj_user}");
        assert!(proj_user.contains("Repro Checklist:"), "proj_user={proj_user}");
        assert!(proj_user.contains("### [Saved Research Notes]"), "proj_user={proj_user}");
        assert!(proj_user.contains("KEY_INSIGHT_WARP_SPLIT"), "proj_user={proj_user}");

        // 3. Token-budget bounding on paper_note entries: many verbose notes are truncated cleanly.
        {
            let conn = state.db.lock().unwrap();
            for i in 0..25 {
                let note_id = format!("verbose_note_{i:02}");
                let body = format!(
                    "VERBOSE_NOTE_{i:02}: {}",
                    "detailed analysis of memory hierarchy and warp scheduling ".repeat(6)
                );
                conn.execute(
                    "INSERT INTO paper_note (id, paper_id, page_number, quote_text, content_md, note_kind, created_at, updated_at)
                     VALUES (?1, ?2, ?3, NULL, ?4, 'insight', ?5, ?5)",
                    params![note_id, &paper_id, i + 5, body, now + i as i64 + 1],
                )
                .unwrap();
            }
        }
        let tight_prompt = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &s_paper,
                user_query: "Check notes",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 2,
                context_window: Some(4_096),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();
        let tight_user = &tight_prompt.messages.last().unwrap().content;
        assert!(tight_user.contains("### [Saved Paper Notes]"), "tight_user={tight_user}");
        assert!(
            tight_user.contains("more notes omitted for token budget"),
            "expected verbose notes to be bounded by token budget: {tight_user}"
        );
        assert!(
            !tight_user.contains("VERBOSE_NOTE_24"),
            "tail note should be omitted under tight budget"
        );

        // 4. Cross-session agent_memories (global + paper->research_project) are recalled into general tutor context
        {
            let conn = state.db.lock().unwrap();
            crate::tutor::memory::upsert_agent_memory(
                &conn,
                crate::tutor::memory::AgentMemoryUpsertInput {
                    id: None,
                    scope_kind: "global".to_string(),
                    scope_id: None,
                    category: Some("preference".to_string()),
                    memory_key: Some("concise_derivations".to_string()),
                    content: "GLOBAL_MEM_PREF_CONCISE_PROOFS".to_string(),
                    source_agent_id: Some("socratic-coach".to_string()),
                    confidence: Some(0.95),
                    pinned: Some(true),
                },
            )
            .unwrap();
            crate::tutor::memory::upsert_agent_memory(
                &conn,
                crate::tutor::memory::AgentMemoryUpsertInput {
                    id: None,
                    scope_kind: "research_project".to_string(),
                    scope_id: Some(proj_id.clone()),
                    category: Some("hypothesis".to_string()),
                    memory_key: Some("warp_hypothesis".to_string()),
                    content: "PROJECT_MEM_WARP_HYPOTHESIS_ACTIVE".to_string(),
                    source_agent_id: Some("research-design-advisor".to_string()),
                    confidence: Some(0.9),
                    pinned: Some(false),
                },
            )
            .unwrap();
            crate::tutor::memory::upsert_agent_memory(
                &conn,
                crate::tutor::memory::AgentMemoryUpsertInput {
                    id: None,
                    scope_kind: "course".to_string(),
                    scope_id: Some("unrelated_course_id".to_string()),
                    category: Some("weakness_profile".to_string()),
                    memory_key: Some("unrelated_weakness".to_string()),
                    content: "UNRELATED_COURSE_MEMORY_SHOULD_NOT_LEAK".to_string(),
                    source_agent_id: None,
                    confidence: Some(0.8),
                    pinned: Some(true),
                },
            )
            .unwrap();
        }
        let mem_prompt = build_tutor_context(
            &state,
            BuildTutorContextParams {
                session: &s_paper,
                user_query: "Summarize next experiment steps",
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 2,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
        )
        .await
        .unwrap();
        let mem_user = &mem_prompt.messages.last().unwrap().content;
        assert!(
            mem_user.contains("### [Cross-Session Memories]"),
            "mem_user={mem_user}"
        );
        assert!(
            mem_user.contains("GLOBAL_MEM_PREF_CONCISE_PROOFS"),
            "mem_user={mem_user}"
        );
        assert!(
            mem_user.contains("PROJECT_MEM_WARP_HYPOTHESIS_ACTIVE"),
            "paper session should resolve parent research_project memories: {mem_user}"
        );
        assert!(
            !mem_user.contains("UNRELATED_COURSE_MEMORY_SHOULD_NOT_LEAK"),
            "unrelated course memory leaked: {mem_user}"
        );
    }

    #[tokio::test]
    async fn page_summary_uses_only_the_requested_page_and_refuses_blank_scans() {
        use super::{BuildTutorContextParams, build_tutor_context_for_turn, load_page_summary};
        use crate::tutor::citations::finalize_citations;
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::{CreateTutorSessionInput, TutorSendInput};

        let tmp = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, created_at, updated_at)
             VALUES ('c_pages', 'Course', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('m_pages', 'c_pages', 'pdf', 'Book', 'p.pdf', 's1', 'ready', ?1, ?1),
                    ('m_other', 'c_pages', 'pdf', 'Book', 'q.pdf', 's2', 'ready', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES ('s1', 'm_pages', 'Introduction', 1, 0, 1, 1),
                    ('s2', 'm_pages', 'Introduction', 1, 1, 2, 4),
                    ('s3', 'm_other', 'Introduction', 1, 0, 1, 4);
             INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count, bbox_json)
             VALUES ('first', 'm_pages', 's1', 0, 1, 1, 'irrelevant chapter', 8, NULL),
                    ('span', 'm_pages', 's2', 1, 2, 3, 'previous page\n\nbridging text', 8, '[{\"page\":2},{\"page\":3}]'),
                    ('exact', 'm_pages', 's2', 2, 3, 3, 'current page', 8, NULL),
                    ('blank', 'm_pages', 's2', 3, 4, 4, '   ', 1, NULL),
                    ('other', 'm_other', 's3', 0, 3, 3, 'different book', 8, NULL);",
        )
        .unwrap();
        let session = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("material".into()),
                scope_id: Some("m_pages".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let input: TutorSendInput = serde_json::from_value(serde_json::json!({
            "sessionId": session.id,
            "content": "Summarize this page",
            "targetPage": 3,
            "materialId": "m_pages"
        }))
        .unwrap();
        let page = input.target_page.unwrap();
        let material = input.material_id.as_deref().unwrap();
        let summary = load_page_summary(&conn, material, page, "en-US").unwrap();
        let blank = load_page_summary(&conn, material, 4, "zh-CN")
            .err()
            .unwrap();
        assert_eq!(blank.code, "tutor_empty_page");
        assert!(blank.message.contains("第 4 页"));
        assert!(load_page_summary(&conn, material, 0, "en-US").is_err());

        let state = build_test_state(conn, tmp.path().to_path_buf());
        let assembled = build_tutor_context_for_turn(
            &state,
            BuildTutorContextParams {
                session: &session,
                user_query: &input.content,
                context_snippet: Some("stale selection"),
                focus_material_id: Some(material),
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
                top_k: 1,
                context_window: Some(32_000),
                out_lang: "en-US",
                exclude_msg_ids: &[],
            },
            None,
            Some(summary),
        )
        .await
        .unwrap();
        assert_eq!(assembled.retrieved_chunk_ids, ["span", "exact"]);
        let text = &assembled.messages.last().unwrap().content;
        for included in [
            "[chunk:span|p.3]",
            "[chunk:exact|p.3]",
            "current page",
            "bridging text",
        ] {
            assert!(text.contains(included), "{text}");
        }
        for excluded in [
            "previous page",
            "stale selection",
            "different book",
            "irrelevant chapter",
        ] {
            assert!(!text.contains(excluded), "{text}");
        }
        let (body, citations, json) = finalize_citations(
            &state.db.lock().unwrap(),
            "[[cite:span|p.1]] [[cite:first|p.1]] [[cite:other|p.3]]",
            &assembled.retrieved_chunk_ids,
            Some(page),
            "en-US",
        );
        assert_eq!(body, "[[cite:span|p.3]] (unverified source) (unverified source)");
        assert_eq!(json, serde_json::to_string(&citations).unwrap());
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0].chunk_id, "span");
        assert_eq!(citations[0].page_start, 3);
    }

    #[test]
    fn hydrate_chunks_batches_over_200_ids_preserving_input_order_and_dedup() {
        let conn = open_memory().unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO course (id, title, created_at, updated_at)
             VALUES ('c_hyd', 'Hydrate Course', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at, deleted_at)
             VALUES ('m_hyd_act', 'c_hyd', 'pdf', 'Active.pdf', 'a.pdf', 's1', 'ready', ?1, ?1, NULL),
                    ('m_hyd_del', 'c_hyd', 'pdf', 'Deleted.pdf', 'd.pdf', 's2', 'ready', ?1, ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES ('s_hyd_act', 'm_hyd_act', 'Active Sec', 1, 0, 1, 50),
                    ('s_hyd_del', 'm_hyd_del', 'Deleted Sec', 1, 0, 1, 10)",
            [],
        )
        .unwrap();

        for i in 0..235usize {
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
                 VALUES (?1, 'm_hyd_act', 's_hyd_act', ?2, ?3, ?3, ?4, 8)",
                params![
                    format!("ck_hyd_{i:03}"),
                    i as i64,
                    (i + 1) as i64,
                    format!("Body {i:03}"),
                ],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES ('ck_hyd_deleted', 'm_hyd_del', 's_hyd_del', 0, 1, 1, 'Deleted Body', 4)",
            [],
        )
        .unwrap();

        // Request >200 IDs in reverse order with duplicates, whitespace, missing IDs, and soft-deleted material chunks
        let mut req_ids: Vec<String> = (0..235usize)
            .rev()
            .map(|i| format!("ck_hyd_{i:03}"))
            .collect();
        req_ids.insert(0, "  ".to_string());
        req_ids.insert(3, "  ck_hyd_234  ".to_string()); // duplicate with whitespace
        req_ids.insert(10, "ck_hyd_missing".to_string());
        req_ids.insert(20, "ck_hyd_deleted".to_string());

        let hydrated = super::hydrate_chunks(&conn, &req_ids).unwrap();
        assert_eq!(hydrated.len(), 235);
        for (pos, ch) in hydrated.iter().enumerate() {
            let expected_idx = 234 - pos;
            assert_eq!(ch.chunk_id, format!("ck_hyd_{expected_idx:03}"));
            assert_eq!(ch.text, format!("Body {expected_idx:03}"));
            assert_eq!(ch.material_title, "Active.pdf");
        }
    }
}
