use std::collections::HashSet;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value as SqlValue};

use crate::error::{AppError, AppResult};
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
}

struct KpContextBlock {
    title: String,
    summary: String,
    difficulty: i64,
    importance: i64,
    prereq_titles: Vec<String>,
    linked_chunk_ids: Vec<String>,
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
        "SELECT kpc.chunk_id
         FROM knowledge_point_chunk kpc
         JOIN chunk ch ON ch.id = kpc.chunk_id
         JOIN material m ON m.id = ch.material_id
         WHERE kpc.kp_id = ?1 AND m.deleted_at IS NULL
         ORDER BY ch.ord ASC",
    )?;
    let linked_chunk_ids: Vec<String> = chunk_stmt
        .query_map([kp_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(KpContextBlock {
        title,
        summary,
        difficulty,
        importance,
        prereq_titles,
        linked_chunk_ids,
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

fn hydrate_chunks(conn: &Connection, chunk_ids: &[String]) -> AppResult<Vec<HydratedChunk>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stmt = conn.prepare(
        "SELECT c.id, m.title, s.title, c.page_start, c.text
         FROM chunk c
         JOIN section s ON s.id = c.section_id
         JOIN material m ON m.id = c.material_id
         JOIN course co ON co.id = m.course_id
         WHERE c.id = ?1
           AND m.deleted_at IS NULL
           AND co.deleted_at IS NULL",
    )?;
    for id in chunk_ids {
        let trimmed = id.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        if let Some(ch) = stmt
            .query_row([trimmed], |r| {
                Ok(HydratedChunk {
                    chunk_id: r.get(0)?,
                    material_title: r.get(1)?,
                    section_title: r.get(2)?,
                    page_start: r.get(3)?,
                    text: r.get(4)?,
                })
            })
            .optional()?
        {
            out.push(ch);
        }
    }
    Ok(out)
}

fn truncate_to_tokens(text: &str, max_tokens: usize) -> String {
    if estimate_tokens(text) <= max_tokens {
        return text.to_string();
    }
    let approx_chars = max_tokens.saturating_mul(3);
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= approx_chars {
            break;
        }
        out.push(ch);
    }
    format!("{out}…")
}

fn build_system_prompt(out_lang: &str, has_chunks: bool, addon_guidance: Option<&str>) -> String {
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
    let session = params.session;
    let user_query = params.user_query;
    let out_lang = params.out_lang;
    let exclude_msg_ids = params.exclude_msg_ids;
    let eff_material_id =
        normalize_opt(params.focus_material_id).or_else(|| session.material_id.clone());
    let eff_kp_id = normalize_opt(params.focus_kp_id).or_else(|| session.kp_id.clone());
    let eff_mistake_id =
        normalize_opt(params.focus_mistake_id).or_else(|| session.mistake_id.clone());
    let eff_artifact_id =
        normalize_opt(params.focus_artifact_id).or_else(|| session.artifact_id.clone());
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
    let chunk_budget = (((effective_cw as f64) * 0.45) as usize).clamp(1_500, 16_000);
    let history_budget = (((effective_cw as f64) * 0.35) as usize).clamp(1_000, 16_000);

    // Phase 1: DB read for entity context, RAG scope resolution & prior messages
    let (
        rag_course_id,
        rag_material_id,
        rag_plan_id,
        rag_material_ids,
        entity_sections,
        priority_chunk_ids,
        prior_messages,
    ) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let mut entity_sections: Vec<String> = Vec::new();
        let mut priority_chunk_ids: Vec<String> = Vec::new();
        let mut resolved_kp_id = eff_kp_id.clone();

        let mut rag_course_id: Option<String> = None;
        let mut rag_material_id: Option<String> = eff_material_id.clone();
        let mut rag_plan_id: Option<String> = None;
        let mut rag_material_ids: Option<Vec<String>> = None;

        if rag_material_id.is_none() {
            match session.scope_type.as_str() {
                "course" => rag_course_id = session.scope_id.clone(),
                "plan" => rag_plan_id = session.scope_id.clone(),
                _ => {}
            }
        }

        if session.scope_type == "paper"
            && let Some(ref pid) = session.scope_id
            && let Ok(paper) = crate::research::research_paper_get(&conn, pid)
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
        } else if session.scope_type == "research_project"
            && let Some(ref proj_id) = session.scope_id
        {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.title, p.year, p.material_id
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = ?1
                 ORDER BY rpp.added_at ASC",
            )?;
            let rows = stmt.query_map([proj_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<i32>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            let mut proj_mat_ids = Vec::new();
            let mut summary_lines = vec!["### [Research Project Papers]".to_string()];
            for r in rows.flatten() {
                let (_pid, ptitle, pyear, mat_opt) = r;
                if let Some(mid) = mat_opt {
                    let ready: bool = conn
                        .query_row(
                            "SELECT EXISTS(
                                SELECT 1 FROM material m
                                JOIN course c ON c.id = m.course_id
                                WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
                             )",
                            [&mid],
                            |r| r.get(0),
                        )
                        .unwrap_or(false);
                    if ready {
                        proj_mat_ids.push(mid);
                    }
                }
                if let Some(y) = pyear {
                    summary_lines.push(format!("- {ptitle} ({y})"));
                } else {
                    summary_lines.push(format!("- {ptitle}"));
                }
            }
            if rag_material_id.is_none() {
                rag_material_ids = Some(proj_mat_ids);
            }
            if summary_lines.len() > 1 {
                entity_sections.push(summary_lines.join("\n"));
            }
        }

        if let Some(ref msid) = eff_mistake_id
            && let Ok(mv) = learning::mistake_get(&conn, msid)
        {
            if resolved_kp_id.is_none() {
                resolved_kp_id = mv.kp_id.clone();
            }
            if rag_material_id.is_none() && rag_course_id.is_none() && rag_plan_id.is_none() {
                rag_course_id = Some(mv.course_id.clone());
            }
            let mut lines = vec![
                format!("### Mistake Context\n- Stem: {}", mv.stem),
                format!("- Error type: {}", mv.error_type),
            ];
            if let Some(ref kp_t) = mv.kp_title {
                lines.push(format!("- Knowledge point: {kp_t}"));
            }
            if let Some(ref reason) = mv.error_reason {
                lines.push(format!("- Error reason: {reason}"));
            }
            if let Some(ref diag) = mv.diagnosis {
                lines.push(format!("- Diagnosis: {diag}"));
            }
            if let Some(ref ans) = mv.answer_key {
                lines.push(format!("- Answer key: {ans}"));
            }
            if let Some(ref expl) = mv.explanation {
                lines.push(format!("- Explanation: {expl}"));
            }
            if let Some(ref notes) = mv.notes {
                lines.push(format!("- Learner notes: {notes}"));
            }
            entity_sections.push(lines.join("\n"));
        }

        if let Some(ref kid) = resolved_kp_id
            && let Some(kp) = load_kp_context(&conn, kid)?
        {
            if rag_material_id.is_none() && rag_plan_id.is_none() {
                if let Some(ref km) = kp.material_id {
                    rag_material_id = Some(km.clone());
                } else if rag_course_id.is_none() {
                    rag_course_id = Some(kp.course_id.clone());
                }
            }
            priority_chunk_ids.extend(kp.linked_chunk_ids.into_iter().take(4));
            let mut lines = vec![format!(
                "### Knowledge Point Context\n- Title: {} (difficulty: {}/5, importance: {}/5)\n- Summary: {}",
                kp.title, kp.difficulty, kp.importance, kp.summary
            )];
            if !kp.prereq_titles.is_empty() {
                lines.push(format!("- Prerequisites: {}", kp.prereq_titles.join(", ")));
            }
            entity_sections.push(lines.join("\n"));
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

        let prior_messages = load_prior_messages(&conn, &session.id, exclude_msg_ids)?;
        (
            rag_course_id,
            rag_material_id,
            rag_plan_id,
            rag_material_ids,
            entity_sections,
            priority_chunk_ids,
            prior_messages,
        )
    };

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
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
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
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        hydrate_chunks(&conn, &candidate_ids)?
    };

    let mut kept_chunks: Vec<HydratedChunk> = Vec::new();
    let mut chunk_tokens = 0usize;
    for chunk in hydrated {
        let formatted = format!(
            "[chunk:{}|p.{}] ({} - {})\n{}",
            chunk.chunk_id,
            chunk.page_start.max(1),
            chunk.material_title,
            chunk.section_title,
            chunk.text.trim()
        );
        let tok = estimate_tokens(&formatted);
        if !kept_chunks.is_empty() && chunk_tokens + tok > chunk_budget {
            break;
        }
        chunk_tokens += tok;
        kept_chunks.push(chunk);
    }

    let retrieved_chunk_ids: Vec<String> = kept_chunks.iter().map(|c| c.chunk_id.clone()).collect();
    let chunks_block = if kept_chunks.is_empty() {
        None
    } else {
        let joined = kept_chunks
            .iter()
            .map(|c| {
                format!(
                    "[chunk:{}|p.{}] ({} - {})\n{}",
                    c.chunk_id,
                    c.page_start.max(1),
                    c.material_title,
                    c.section_title,
                    c.text.trim()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        Some(format!("### Retrieved Source Chunks\n{joined}"))
    };

    // Assemble messages: System -> Bounded History -> Ephemeral grounded current user turn
    let mut messages = Vec::new();
    messages.push(ChatMessage {
        role: ChatRole::System,
        content: build_system_prompt(out_lang, !kept_chunks.is_empty(), addon_guidance),
    });

    let mut history_kept: Vec<ChatMessage> = Vec::new();
    let mut hist_tokens = 0usize;
    for msg in prior_messages.iter().rev().take(16) {
        let tok = estimate_tokens(&msg.content);
        if !history_kept.is_empty() && hist_tokens + tok > history_budget {
            break;
        }
        let role = if msg.role == "assistant" {
            ChatRole::Assistant
        } else {
            ChatRole::User
        };
        hist_tokens += tok;
        history_kept.push(ChatMessage {
            role,
            content: msg.content.clone(),
        });
    }
    history_kept.reverse();
    messages.extend(history_kept);

    let mut current_parts: Vec<String> = Vec::new();
    current_parts.extend(entity_sections);
    if let Some(snip) = clean_snippet {
        current_parts.push(format!("### Selected / Focused Excerpt\n{snip}"));
    }
    if let Some(cb) = chunks_block {
        current_parts.push(cb);
    }
    let user_turn_content = if current_parts.is_empty() {
        user_query.trim().to_string()
    } else {
        format!(
            "{}\n\n### Learner Question\n{}",
            current_parts.join("\n\n"),
            user_query.trim()
        )
    };
    messages.push(ChatMessage {
        role: ChatRole::User,
        content: user_turn_content,
    });

    Ok(AssembledTutorPrompt {
        messages,
        retrieved_chunk_ids,
    })
}

fn is_material_ready(conn: &Connection, material_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM material m
            JOIN course c ON c.id = m.course_id
            WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND m.parse_status = 'ready'
         )",
        [material_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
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
        || art.summary.course_id.as_deref() == Some(crate::research::RESEARCH_LIBRARY_COURSE_ID);
    if is_research_artifact {
        let mut mat_ids: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let meta: serde_json::Value =
            serde_json::from_str(&art.metadata_json).unwrap_or_else(|_| serde_json::json!({}));

        let mut paper_ids: Vec<String> = Vec::new();
        if let Some(pid) = meta
            .get("paperId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            paper_ids.push(pid.to_string());
        }
        if let Some(arr) = meta.get("paperIds").and_then(|v| v.as_array()) {
            for v in arr {
                if let Some(pid) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    paper_ids.push(pid.to_string());
                }
            }
        }
        for pid in paper_ids {
            if let Ok(paper) = crate::research::research_paper_get(conn, &pid)
                && let Some(mid) = paper.material_id
                && is_material_ready(conn, &mid)
                && seen.insert(mid.clone())
            {
                mat_ids.push(mid);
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
                "SELECT p.material_id
                 FROM research_project_paper rpp
                 JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
                 WHERE rpp.project_id = ?1 AND p.material_id IS NOT NULL
                 ORDER BY rpp.added_at ASC",
            )?;
            let rows = stmt.query_map([rpid], |r| r.get::<_, String>(0))?;
            for mid in rows.flatten() {
                if is_material_ready(conn, &mid) && seen.insert(mid.clone()) {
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
        .filter(|cid| cid != crate::research::RESEARCH_LIBRARY_COURSE_ID);
    Ok((safe_course_id, None, None, None))
}

#[cfg(test)]
mod addon_tests {
    use super::{build_system_prompt, resolve_artifact_rag_scope};
    use crate::db::{now_millis, open_memory};
    use crate::research::{
        PaperCreateInput, RESEARCH_LIBRARY_COURSE_ID, ResearchProjectInput,
        ensure_research_library_course, research_paper_create, research_project_upsert,
    };
    use crate::tasks;
    use rusqlite::params;

    #[test]
    fn resolve_artifact_rag_scope_isolates_research_artifacts_from_full_library() {
        let conn = open_memory().unwrap();
        ensure_research_library_course(&conn).unwrap();
        let now = now_millis();

        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                id: None,
                title: "NLP Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_in_proj = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Paper A".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_other = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Unrelated Paper B".to_string(),
                ..Default::default()
            },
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
            [&p_in_proj.id],
        )
        .unwrap();
        conn.execute(
            "UPDATE paper SET material_id = 'mat_b' WHERE id = ?1",
            [&p_other.id],
        )
        .unwrap();

        // Artifact scoped to project (course_id = __research_library__, material_id = NULL)
        let meta = serde_json::json!({ "researchProjectId": proj.id }).to_string();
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
        let base_en = build_system_prompt("en-US", true, None);
        assert!(!base_en.contains("Optional Add-on Skill Guidelines"));

        let with_addon_en = build_system_prompt(
            "en-US",
            true,
            Some("#### Add-on Skill: community.brainstorming\nAsk one question at a time."),
        );
        assert!(with_addon_en.contains("### Optional Add-on Skill Guidelines"));
        assert!(with_addon_en.contains("Ask one question at a time."));
        assert!(with_addon_en.contains("[[cite:<chunkId>|p.<page>]]"));
        assert!(with_addon_en.contains("`en-US`"));

        let with_addon_zh = build_system_prompt(
            "zh-CN",
            false,
            Some("#### Add-on Skill: community.i-have-adhd\n先给结论，每组不超过 5 项。"),
        );
        assert!(with_addon_zh.contains("KnowStar 专属 AI 学习助教"));
        assert!(with_addon_zh.contains("先给结论，每组不超过 5 项。"));
        assert!(with_addon_zh.contains("`zh-CN`"));
    }
}
