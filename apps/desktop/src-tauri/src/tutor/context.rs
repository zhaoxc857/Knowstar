use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};

use crate::db::{RESEARCH_LIBRARY_COURSE_ID, now_millis};
use crate::error::AppResult;
use crate::export::preprocess::without_question_solutions;
use crate::learning;
use crate::llm::{ChatMessage, ChatRole};
use crate::rag::chunker::estimate_tokens;
use crate::rag::search;
use crate::state::AppState;
use crate::tasks;
use crate::tutor::repo::{load_prior_messages, normalize_opt};
use crate::tutor::types::TutorSession;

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
    pub(super) citation_keys: HashMap<String, (String, i32)>,
    /// Exact reader-page slices admitted to this turn, including spanning chunks.
    pub(super) reader_pages: HashMap<String, i32>,
    /// Whether the final budget omitted or shortened supplied context.
    pub context_trimmed: bool,
    pub has_mistake_context: bool,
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
               AND c.deleted_at IS NULL AND c.is_implicit <> 2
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
           AND pc.deleted_at IS NULL AND pc.is_implicit <> 2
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
) -> AppResult<Vec<String>> {
    let mut sql = String::from(
        "SELECT m.id
         FROM material m
         JOIN course c ON c.id = m.course_id
         WHERE m.deleted_at IS NULL
           AND c.deleted_at IS NULL AND c.is_implicit <> 2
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
    limit: usize,
) -> AppResult<Vec<String>> {
    let eligible = resolve_eligible_material_ids(conn, course_id, material_id, plan_id)?;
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
               AND co.deleted_at IS NULL AND co.is_implicit <> 2"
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
fn text_on_page(text: &str, bbox_json: Option<String>, page: i32) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct BoxPage {
        page: i32,
    }
    let boxes = serde_json::from_str::<Vec<BoxPage>>(&bbox_json?).ok()?;
    let segments = text.split("\n\n");
    if boxes.len() != segments.clone().count() {
        return None;
    }
    Some(
        segments
            .zip(boxes)
            .filter_map(|(segment, location)| (location.page == page).then_some(segment))
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
}

fn load_page_chunks(
    conn: &Connection,
    material_id: &str,
    page: i32,
    allow_unmapped_spans: bool,
) -> AppResult<Vec<HydratedChunk>> {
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
           AND m.deleted_at IS NULL AND co.deleted_at IS NULL AND co.is_implicit <> 2
         ORDER BY c.ord, c.id LIMIT 64",
    )?;
    let rows = stmt.query_map(rusqlite::params![material_id, page], |r| {
        let text: String = r.get(3)?;
        let text = if r.get::<_, i32>(4)? != r.get::<_, i32>(5)? {
            // Summaries warn about ambiguous spans. A normal question should
            // never move a whole unlocated span to the current page.
            text_on_page(&text, r.get(6)?, page)
                .or_else(|| allow_unmapped_spans.then_some(text))
                .unwrap_or_default()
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
    Ok(chunks)
}

pub(super) fn load_page_summary(
    conn: &Connection,
    material_id: &str,
    page: i32,
    out_lang: &str,
) -> AppResult<PageSummary> {
    let chunks = load_page_chunks(conn, material_id, page, true)?;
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
    build_tutor_context_for_turn(state, params, addon_guidance, None, None, false, false).await
}

pub(super) async fn build_tutor_context_for_turn(
    state: &Arc<AppState>,
    params: BuildTutorContextParams<'_>,
    addon_guidance: Option<&str>,
    page_summary: Option<PageSummary>,
    reader_page: Option<i32>,
    withhold_answer: bool,
    short_citations: bool,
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
    // Page summaries exclude selections, previous turns, linked
    // knowledge points and memories which could refer to another page.
    if let Some(summary) = page_summary {
        return assemble_tutor_prompt(
            &params,
            addon_guidance,
            effective_cw,
            PromptSources {
                short_citations,
                target_page: Some(summary.page),
                hydrated: summary.chunks,
                ..Default::default()
            },
        );
    }
    let memories_char_budget = (((effective_cw as f64) * 0.06) as usize * 3).clamp(600, 2_400);

    // Phase 1: DB read for entity context, RAG scope resolution & prior messages
    let mut excerpt_trimmed = false;
    let (
        rag_course_id,
        rag_material_id,
        rag_plan_id,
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

        if rag_material_id.is_none() {
            match session.scope_type.as_str() {
                "course" => rag_course_id = session.scope_id.clone(),
                "plan" | "study_plan" => rag_plan_id = session.scope_id.clone(),
                _ => {}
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
            {
                if let Some(mid) = art.summary.material_id {
                    rag_material_id = Some(mid);
                } else if let Some(pid) = art.summary.plan_id {
                    rag_plan_id = Some(pid);
                } else {
                    rag_course_id = art.summary.course_id;
                }
            }
            let content = if withhold_answer {
                without_question_solutions(&art.content_md)
            } else {
                art.content_md
            };
            let excerpt = truncate_to_tokens(&content, 2_500);
            excerpt_trimmed = excerpt != content;
            entity_sections.push(format!(
                "### Study Artifact Context\n- Title: {} (stage: {})\n\n{}",
                art.summary.title, art.summary.stage, excerpt
            ));
        }

        let (mut mem_scope, mut mem_scope_id) =
            crate::tutor::memory::resolve_memory_scope_for_context(
                &conn,
                &session.scope_type,
                session.scope_id.as_deref().unwrap_or(""),
            );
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

        let mut prior_messages = load_prior_messages(&conn, &session.id, exclude_msg_ids)?;
        if withhold_answer {
            for msg in &mut prior_messages {
                if let Some(snippet) = &mut msg.context_snippet {
                    *snippet = without_question_solutions(snippet);
                }
            }
        }
        (
            rag_course_id,
            rag_material_id,
            rag_plan_id,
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

    let rag_result = search::rag_search(
        state,
        rag_query.clone(),
        rag_course_id.clone(),
        rag_material_id.clone(),
        rag_plan_id.clone(),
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
                clamped_k as usize,
            )?
        }
    };

    // Phase 3: Hydrate full chunk text and enforce context window budget
    let mut candidate_ids = Vec::with_capacity(priority_chunk_ids.len() + rag_chunk_ids.len());
    candidate_ids.extend(priority_chunk_ids);
    candidate_ids.extend(rag_chunk_ids);

    // Ordinary reader questions keep selections, history and complementary
    // search results. A lexical match elsewhere cannot displace the actual page.
    let mut reader_pages = HashMap::new();
    let hydrated = {
        let conn = state.db_read()?;
        let mut focused = Vec::new();
        if let (Some(page), Some(material)) =
            (reader_page.filter(|&p| p > 0), rag_material_id.as_deref())
            && session.scope_type == "material"
            && session.scope_id.as_deref() == Some(material)
        {
            focused = load_page_chunks(&conn, material, page, false)?;
            for chunk in &mut focused {
                if withhold_answer {
                    chunk.text = without_question_solutions(&chunk.text);
                }
                reader_pages.insert(chunk.chunk_id.clone(), page);
            }
            candidate_ids.retain(|id| !reader_pages.contains_key(id));
            focused.retain(|c| !c.text.trim().is_empty());
        }
        focused.extend(hydrate_chunks(&conn, &candidate_ids)?);
        focused
    };

    assemble_tutor_prompt(
        &params,
        addon_guidance,
        effective_cw,
        PromptSources {
            short_citations,
            target_page: None,
            reader_pages,
            hydrated,
            excerpt_trimmed,
            has_mistake_context,
            clean_snippet,
            entity_sections,
            prior_messages,
        },
    )
}

#[derive(Default)]
struct PromptSources {
    short_citations: bool,
    target_page: Option<i32>,
    reader_pages: HashMap<String, i32>,
    hydrated: Vec<HydratedChunk>,
    excerpt_trimmed: bool,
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
        short_citations,
        target_page,
        mut reader_pages,
        mut hydrated,
        excerpt_trimmed,
        has_mistake_context,
        clean_snippet,
        entity_sections,
        prior_messages,
    } = sources;
    // Blank OCR results must neither consume the label budget nor prompt the
    // model to cite a passage it never received.
    hydrated.retain(|chunk| !chunk.text.trim().is_empty());
    let had_sources = !hydrated.is_empty();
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
        had_sources,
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
    } else if let Some(page) = hydrated.first().and_then(|c| reader_pages.get(&c.chunk_id)) {
        if out_lang == "zh-CN" {
            system.push_str(&format!("\n学习者正在阅读第 {page} 页。问到本页时，优先依据并引用本页中直接支持结论的片段。其他页可用于补充，注明各自出处，不要把推论当成原文。"));
        } else {
            system.push_str(&format!("\nThe learner is reading page {page}. For questions about this page, use and cite passages on it that directly support the answer. Cite other pages separately for context and distinguish inferences from source text."));
        }
    }
    let question = user_query.trim();
    let fixed = estimate_tokens(&system) + estimate_tokens(question) + 16;
    if fixed > input_budget {
        return Err(error());
    }
    let mut available = input_budget.saturating_sub(fixed + 24);
    let mut context_trimmed = excerpt_trimmed;
    let mut sections = Vec::new();
    if let Some(snippet) = clean_snippet {
        let selected = format!("### Selected / Focused Excerpt\n{snippet}");
        let excerpt = truncate_to_tokens(&selected, available / 2);
        context_trimmed |= excerpt != selected;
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
        let entities = entity_sections.join("\n\n");
        let context = truncate_to_tokens(&entities, cap);
        context_trimmed |= context != entities;
        if !context.is_empty() {
            available = available.saturating_sub(estimate_tokens(&context) + 2);
            sections.push(context);
        }
    }

    // Long UUIDs are easily mistyped by small local models. Expose a
    // short key only for the passages actually admitted to this turn.
    let short_citations = short_citations && hydrated.iter().all(|c| c.chunk_id.len() >= 20);
    let mut citation_keys = HashMap::new();
    let mut retrieved_chunk_ids = Vec::new();
    let mut chunks = String::from("### Retrieved Source Chunks");
    let mut room = available
        .min(chunk_budget)
        .saturating_sub(estimate_tokens(&chunks) + 2);
    for chunk in hydrated {
        let key = if short_citations {
            format!("s{}", retrieved_chunk_ids.len() + 1)
        } else {
            chunk.chunk_id.clone()
        };
        let label = format!(
            "\n\n[chunk:{}|p.{}] ({} - {})\n",
            key,
            chunk.page_start.max(1),
            chunk.material_title,
            chunk.section_title
        );
        if room <= estimate_tokens(&label) + 4 {
            context_trimmed = true;
            break;
        }
        room -= estimate_tokens(&label);
        let text = truncate_to_tokens(chunk.text.trim(), room);
        context_trimmed |= text != chunk.text.trim();
        if !text.trim().is_empty() {
            chunks.push_str(&label);
            chunks.push_str(&text);
            room = room.saturating_sub(estimate_tokens(&text));
            if short_citations {
                citation_keys.insert(key, (chunk.chunk_id.clone(), chunk.page_start.max(1)));
            }
            retrieved_chunk_ids.push(chunk.chunk_id);
        }
    }
    if !retrieved_chunk_ids.is_empty() {
        sections.push(chunks);
    } else if target_page.is_some() {
        return Err(error());
    } else if had_sources {
        system = build_system_prompt(out_lang, false, has_mistake_context, addon_guidance);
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
            let excerpt = truncate_to_tokens(snippet, 384);
            context_trimmed |= excerpt != snippet;
            format!(
                "{}\n\n### Previously Selected Excerpt\n{}",
                msg.content,
                excerpt
            )
        } else {
            msg.content.clone()
        };
        let clipped = truncate_to_tokens(&content, room - 8);
        context_trimmed |= clipped != content;
        let content = clipped;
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
    reader_pages.retain(|id, _| retrieved_chunk_ids.contains(id));
    Ok(AssembledTutorPrompt {
        reader_pages,
        has_mistake_context,
        context_trimmed: context_trimmed || messages.len() - 2 < prior_messages.len(),
        messages,
        retrieved_chunk_ids,
        citation_keys,
        max_output_tokens: output as u32,
    })
}

#[cfg(test)]
mod addon_tests {
    use super::build_system_prompt;
    use crate::db::{now_millis, open_memory};
    use rusqlite::params;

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

    #[test]
    fn prompt_reports_omitted_history_excerpts_and_chunks_without_advertising_empty_sources() {
        use super::{BuildTutorContextParams, HydratedChunk, PromptSources, assemble_tutor_prompt};
        use crate::tutor::repo::{load_prior_messages, tutor_session_create};

        let conn = open_memory().unwrap();
        let session = tutor_session_create(&conn, Default::default()).unwrap();
        let long = "较长的课程文字。".repeat(2_000);
        conn.execute(
            "INSERT INTO tutor_message (id, session_id, role, content, token_in, token_out, created_at)
             VALUES ('old', ?1, 'user', ?2, 0, 0, '2026-01-01')",
            params![session.id, long],
        ).unwrap();
        let assemble = |sources| {
            let params = BuildTutorContextParams {
                session: &session,
                user_query: "What is a basis?",
                out_lang: "en-US",
                context_window: Some(2_048),
                top_k: 2,
                exclude_msg_ids: &[],
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: None,
            };
            let result = assemble_tutor_prompt(&params, None, 2_048, sources).unwrap();
            assert!(crate::skills::executor::estimate_messages_tokens(&result.messages) <= 1_536);
            assert!(
                result
                    .messages
                    .last()
                    .unwrap()
                    .content
                    .ends_with(params.user_query)
            );
            result
        };
        let chunk = |text: &str, title: &str| HydratedChunk {
            chunk_id: "source".into(),
            material_title: title.into(),
            section_title: "Basis".into(),
            page_start: 2,
            text: text.into(),
        };
        for sources in [
            PromptSources {
                clean_snippet: Some(long.clone()),
                ..Default::default()
            },
            PromptSources {
                prior_messages: load_prior_messages(&conn, &session.id, &[]).unwrap(),
                ..Default::default()
            },
            PromptSources {
                hydrated: vec![chunk(&long, "Book")],
                ..Default::default()
            },
        ] {
            assert!(assemble(sources).context_trimmed);
        }
        for skipped in [chunk("Short", &long), chunk("  ", "Book")] {
            let result = assemble(PromptSources {
                hydrated: vec![skipped],
                ..Default::default()
            });
            assert!(result.retrieved_chunk_ids.is_empty());
            assert_eq!(
                result.messages[0].content,
                build_system_prompt("en-US", false, false, None)
            );
        }
    }

    #[tokio::test]
    async fn artifact_excerpt_limit_also_sets_the_trimmed_indicator() {
        use super::{BuildTutorContextParams, build_tutor_context, build_tutor_context_for_turn};
        use crate::tutor::repo::tutor_session_create;
        let dir = tempfile::tempdir().unwrap();
        let conn = open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO task (id, kind, scope_kind, scope_id, title, status, params_json, created_at, updated_at)
             VALUES ('task', 'skill', 'global', '', 'Notes', 'completed', '{}', 1, 1);"
        ).unwrap();
        conn.execute(
            "INSERT INTO artifact (id, task_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('notes', 'task', 'notes', 'preview', 'document', 'Notes', ?1, 'en-US', '{}', 1, 1)",
            [format!(":::question\nstem: Basis?\nanswer: SECRET\n:::\n{}", "Course notes on linear algebra. ".repeat(1_500))],
        ).unwrap();
        let session = tutor_session_create(&conn, Default::default()).unwrap();
        let state = build_test_state(conn, dir.path().to_owned());
        let params = || BuildTutorContextParams {
                session: &session,
                user_query: "What is a basis?",
                out_lang: "en-US",
                context_window: Some(32_768),
                top_k: 2,
                exclude_msg_ids: &[],
                context_snippet: None,
                focus_material_id: None,
                focus_kp_id: None,
                focus_mistake_id: None,
                focus_artifact_id: Some("notes"),
        };
        let hint = build_tutor_context_for_turn(&state, params(), None, None, None, true, false).await.unwrap();
        let prompt = &hint.messages.last().unwrap().content;
        assert!(hint.context_trimmed && prompt.contains("Basis?") && !prompt.contains("SECRET"));
        let result = build_tutor_context(&state, params()).await.unwrap();
        assert!(result.messages.last().unwrap().content.contains("SECRET"));
        assert!(
            result
                .messages
                .last()
                .unwrap()
                .content
                .contains("Course notes")
        );
        assert!(result.context_trimmed);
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
        assert!(assembled.has_mistake_context);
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

    fn page_fixture() -> (rusqlite::Connection, super::TutorSession) {
        use crate::tutor::repo::tutor_session_create;
        use crate::tutor::types::CreateTutorSessionInput;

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
        (conn, session)
    }

    #[test]
    fn reader_page_cannot_relabel_an_unmapped_spanning_chunk() {
        let (conn, _) = page_fixture();
        conn.execute("UPDATE chunk SET bbox_json = NULL WHERE id = 'span'", []).unwrap();
        let chunks = super::load_page_chunks(&conn, "m_pages", 3, false).unwrap();
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].chunk_id, "exact");
    }

    #[tokio::test]
    async fn reader_page_has_priority_even_when_only_a_different_page_matches_search() {
        use super::{BuildTutorContextParams, build_tutor_context_for_turn};
        use crate::tutor::types::TutorSendInput;

        let tmp = tempfile::tempdir().unwrap();
        let (conn, session) = page_fixture();
        let state = build_test_state(conn, tmp.path().to_path_buf());
        let input: TutorSendInput = serde_json::from_value(serde_json::json!({
            "sessionId": session.id,
            "content": "irrelevant chapter",
            "materialId": "m_pages",
            "readerPage": 3
        }))
        .unwrap();
        assert!(input.target_page.is_none());
        let params = || BuildTutorContextParams {
            session: &session,
            user_query: &input.content,
            context_snippet: Some("My own selection"),
            focus_material_id: input.material_id.as_deref(),
            focus_kp_id: None,
            focus_mistake_id: None,
            focus_artifact_id: None,
            top_k: 1,
            context_window: Some(32_000),
            out_lang: "en-US",
            exclude_msg_ids: &[],
        };
        let assembled = build_tutor_context_for_turn(
            &state, params(), None, None, input.reader_page, false, false,
        )
        .await
        .unwrap();
        assert_eq!(assembled.retrieved_chunk_ids, ["span", "exact", "first"]);
        let text = &assembled.messages.last().unwrap().content;
        for included in ["[chunk:span|p.3]", "bridging text", "current page", "My own selection", "[chunk:first|p.1]"] {
            assert!(text.contains(included), "{text}");
        }
        for excluded in ["previous page", "different book"] {
            assert!(!text.contains(excluded), "{text}");
        }
        assert!(!assembled.messages[0].content.contains("Summarize page"));
        assert!(assembled.messages[0].content.contains("reading page 3"));
        let (body, refs, _) = crate::tutor::citations::finalize_citations_by_page(
            &state.db_read().unwrap(),
            "[[cite:span|p.2]] [[cite:first|p.3]] [[cite:other|p.3]]",
            &assembled.retrieved_chunk_ids,
            |id| assembled.reader_pages.get(id).copied(),
            "en-US",
        );
        assert_eq!(body, "[[cite:span|p.3]] [[cite:first|p.1]] (unverified source)");
        assert_eq!(refs.len(), 2);
        assert_eq!((refs[0].page_start, refs[0].page_end), (3, 3));
        // The same chunk can be both the displayed source and a search hit.
        let adjacent = build_tutor_context_for_turn(
            &state, params(), None, None, Some(1), false, false,
        )
        .await
        .unwrap();
        assert_eq!(adjacent.retrieved_chunk_ids, ["first"]);
        let mut different = params();
        different.focus_material_id = Some("m_other");
        let mismatch = build_tutor_context_for_turn(
            &state, different, None, None, Some(3), false, false,
        )
        .await
        .unwrap();
        assert!(mismatch.reader_pages.is_empty());
        // An unreadable or stale page is a soft hint, never a license to
        // invent a page label or to discard the normal book search.
        for hint in [None, Some(0), Some(4), Some(99)] {
            let other = build_tutor_context_for_turn(&state, params(), None, None, hint, false, false)
                .await
                .unwrap();
            assert_eq!(other.retrieved_chunk_ids, ["first"]);
        }
    }

    #[tokio::test]
    async fn page_summary_uses_only_the_requested_page_and_refuses_blank_scans() {
        use super::{BuildTutorContextParams, build_tutor_context_for_turn, load_page_summary};
        use crate::tutor::citations::finalize_citations;
        use crate::tutor::types::TutorSendInput;

        let tmp = tempfile::tempdir().unwrap();
        let (conn, session) = page_fixture();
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
            Some(1),
            false,
            true,
        )
        .await
        .unwrap();
        assert_eq!(assembled.retrieved_chunk_ids, ["span", "exact"]);
        assert!(!assembled.context_trimmed);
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
