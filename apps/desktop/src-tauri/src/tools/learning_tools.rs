use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::evidence::{
    LearningEvidenceInput, LearningEvidenceSource, record_learning_evidence, summarize_kp_evidence,
};
use crate::learning::mastery::compute_kp_mastery_for_ids;
use crate::learning::mistakes::normalize_error_type;
use crate::learning::review::{CreateFlashcardInput, create_flashcard};
use crate::db::RESEARCH_LIBRARY_COURSE_ID;
use crate::tools::registry::{AgentTool, ToolAccess, ToolContext, ToolOutput, ToolRegistry};

const MAX_GAP_FLASHCARDS_PER_SESSION: usize = 5;

fn get_opt_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = args
            .get(*key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val);
        }
    }
    None
}

fn get_opt_f64(args: &Value, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(val) = args.get(*key).and_then(|v| v.as_f64())
            && val.is_finite()
        {
            return Some(val);
        }
    }
    None
}

fn get_opt_i64(args: &Value, keys: &[&str]) -> Option<i64> {
    for key in keys {
        if let Some(val) = args.get(*key).and_then(|v| v.as_i64()) {
            return Some(val);
        }
    }
    None
}

fn get_opt_string_vec(args: &Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(arr) = args.get(*key).and_then(|v| v.as_array()) {
            return arr
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect();
        }
    }
    Vec::new()
}

fn tool_access_denied(msg: impl Into<String>) -> AppError {
    AppError::new("tool_access_denied", msg.into())
}

fn resolve_kp_id_arg(ctx: &ToolContext, args: &Value) -> Option<String> {
    if let Some(kp) = get_opt_str(args, &["kp_id", "kpId"]) {
        return Some(kp.to_string());
    }
    let scope_kind = ctx.scope_kind.trim().to_ascii_lowercase();
    let scope_id = ctx.scope_id.trim();
    if matches!(scope_kind.as_str(), "kp" | "knowledge_point") && !scope_id.is_empty() {
        return Some(scope_id.to_string());
    }
    None
}

fn resolve_allowed_study_courses_for_ctx(
    conn: &Connection,
    ctx: &ToolContext,
) -> AppResult<Option<HashSet<String>>> {
    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
    let sid = ctx.scope_id.trim();
    if sid.is_empty() || sk.is_empty() || sk == "global" {
        return Ok(None);
    }
    match sk.as_str() {
        "research_project" | "project" | "researchproject" | "paper" => {
            Err(tool_access_denied(format!(
                "Cross-domain access denied: learning tool cannot execute inside '{}' scope",
                ctx.scope_kind
            )))
        }
        "course" => Ok(Some(HashSet::from([sid.to_string()]))),
        "material" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(Some(cid.into_iter().collect()))
        }
        "kp" | "knowledge_point" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM knowledge_point WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(Some(cid.into_iter().collect()))
        }
        "mistake" => {
            let cid: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(Some(cid.into_iter().collect()))
        }
        "plan" | "study_plan" => {
            let mut set = HashSet::new();
            if let Some(Some(cid)) = conn
                .query_row(
                    "SELECT course_id FROM study_plan WHERE id = ?1 AND deleted_at IS NULL",
                    [sid],
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()?
                && !cid.trim().is_empty()
            {
                set.insert(cid);
            }
            let mut stmt = conn.prepare(
                "SELECT DISTINCT m.course_id
                 FROM plan_material pm
                 JOIN material m ON m.id = pm.material_id
                 WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL",
            )?;
            for row in stmt.query_map([sid], |r| r.get::<_, String>(0))? {
                set.insert(row?);
            }
            Ok(Some(set))
        }
        _ => Ok(None),
    }
}

fn check_available_question(conn: &Connection, qid: &str) -> AppResult<()> {
    if crate::learning::retest::is_reserved(conn, qid)? {
        return Err(tool_access_denied("Question not available"));
    }
    Ok(())
}

fn verify_args_and_entity_course_in_ctx(
    conn: &Connection,
    ctx: &ToolContext,
    args: &Value,
    entity_course_id: Option<&str>,
    entity_desc: &str,
) -> AppResult<()> {
    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
    let sid = ctx.scope_id.trim();
    // The coach can receive a question either from its active context
    // or from a tool argument. Check both under the same lock as the write.
    for qid in [
        (sk == "question").then_some(sid),
        get_opt_str(args, &["question_id", "questionId"]),
    ].into_iter().flatten() {
        check_available_question(conn, qid)?;
    }
    if sk == "course"
        && !sid.is_empty()
        && let Some(arg_cid) = get_opt_str(args, &["course_id", "courseId"])
        && arg_cid != sid
    {
        return Err(tool_access_denied(format!(
            "Cross-course access denied: active scope is course '{sid}', cannot target course '{arg_cid}'"
        )));
    }
    if sk == "material"
        && !sid.is_empty()
        && let Some(arg_mid) = get_opt_str(args, &["material_id", "materialId"])
        && arg_mid != sid
    {
        return Err(tool_access_denied(format!(
            "Cross-material access denied: active scope is material '{sid}', cannot target material '{arg_mid}'"
        )));
    }
    if let Some(allowed) = resolve_allowed_study_courses_for_ctx(conn, ctx)? {
        if let Some(arg_cid) = get_opt_str(args, &["course_id", "courseId"])
            && !allowed.contains(arg_cid)
        {
            return Err(tool_access_denied(format!(
                "Cross-course access denied: course '{arg_cid}' does not belong to active {} scope '{sid}'",
                ctx.scope_kind
            )));
        }
        if let Some(ecid) = entity_course_id
            && !allowed.contains(ecid)
        {
            return Err(tool_access_denied(format!(
                "Cross-scope access denied: {entity_desc} belongs to course '{ecid}', outside active {} scope '{sid}'",
                ctx.scope_kind
            )));
        }
    }
    Ok(())
}

fn load_active_kp_meta_scoped(
    conn: &Connection,
    ctx: &ToolContext,
    args: &Value,
    kp_id: &str,
) -> AppResult<(String, String, String, Option<String>)> {
    verify_args_and_entity_course_in_ctx(conn, ctx, args, None, "course")?;
    let meta = load_active_kp_meta(conn, kp_id)?;
    verify_args_and_entity_course_in_ctx(
        conn,
        ctx,
        args,
        Some(&meta.0),
        &format!("knowledge point '{kp_id}'"),
    )?;
    Ok(meta)
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        (format!("{head}…"), true)
    } else {
        (head, false)
    }
}

fn load_active_kp_meta(
    conn: &Connection,
    kp_id: &str,
) -> AppResult<(String, String, String, Option<String>)> {
    let row: Option<(String, String, String, Option<String>)> = conn
        .query_row(
            "SELECT kp.course_id, kp.title, kp.summary, kp.material_id
             FROM knowledge_point kp
             JOIN course c ON c.id = kp.course_id
             LEFT JOIN material m ON m.id = kp.material_id
             WHERE kp.id = ?1
               AND kp.deleted_at IS NULL
               AND c.deleted_at IS NULL
               AND (kp.material_id IS NULL OR m.deleted_at IS NULL)",
            [kp_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    row.ok_or_else(|| AppError::invalid_input(format!("Knowledge point not found: {kp_id}")))
}

fn ensure_study_course_id(conn: &Connection, course_id: &str) -> AppResult<String> {
    let cid = course_id.trim();
    if cid.is_empty() {
        return Err(AppError::invalid_input("course_id cannot be empty"));
    }
    if cid == RESEARCH_LIBRARY_COURSE_ID {
        return Err(AppError::invalid_input(
            "Cannot write learning records into the system Research Library container",
        ));
    }
    let is_implicit: Option<i64> = conn
        .query_row(
            "SELECT is_implicit FROM course WHERE id = ?1 AND deleted_at IS NULL",
            [cid],
            |r| r.get(0),
        )
        .optional()?;
    match is_implicit {
        None => Err(AppError::course_not_found(cid)),
        Some(2) => Err(AppError::invalid_input(
            "Cannot write learning records into the system Research Library container",
        )),
        Some(_) => Ok(cid.to_string()),
    }
}

fn count_session_created_gap_flashcards(conn: &Connection, session_id: Option<&str>) -> AppResult<usize> {
    let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let mut stmt = conn.prepare(
        "SELECT content
         FROM tutor_message
         WHERE session_id = ?1
           AND role = 'tool'
           AND visibility = 'internal'
         UNION
         SELECT json_extract(result_json, '$.content')
         FROM tutor_write_receipt WHERE session_id = ?1",
    )?;
    let rows = stmt.query_map([sid], |r| r.get::<_, String>(0))?;
    let mut total = 0usize;
    for row in rows {
        let content = row?;
        if let Ok(val) = serde_json::from_str::<Value>(&content)
            && val.get("tool").and_then(|v| v.as_str()) == Some("create_gap_flashcards")
            && let Some(n) = val.get("createdCount").and_then(|v| v.as_u64())
        {
            total = total.saturating_add(n as usize);
        }
    }
    Ok(total)
}

pub struct GetKpMasteryAndPrereqsTool;

#[async_trait]
impl AgentTool for GetKpMasteryAndPrereqsTool {
    fn name(&self) -> &'static str {
        "get_kp_mastery_and_prereqs"
    }

    fn description(&self) -> &'static str {
        "Inspect a knowledge point's mastery score, tier, direct prerequisites with their mastery status, recent learning evidence, and open mistakes count."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID to inspect."
                }
            },
            "required": ["kp_id"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("get_kp_mastery_and_prereqs requires non-empty 'kp_id'")
        })?;

        let (content, structured) = {
            let conn = ctx.state.db_read()?;
            let (course_id, title, summary, _) =
                load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;
            let now_ms = now_millis();

            let mut prereq_stmt = conn.prepare(
                "SELECT kpp.prereq_kp_id, kpp.strength
                 FROM knowledge_point_prereq kpp
                 JOIN knowledge_point pkp ON pkp.id = kpp.prereq_kp_id
                 JOIN course pc ON pc.id = pkp.course_id
                 LEFT JOIN material pm ON pm.id = pkp.material_id
                 WHERE kpp.kp_id = ?1
                   AND kpp.prereq_kp_id != kpp.kp_id
                   AND pkp.deleted_at IS NULL
                   AND pc.deleted_at IS NULL
                   AND (pkp.material_id IS NULL OR pm.deleted_at IS NULL)
                 ORDER BY kpp.strength DESC, pkp.title ASC",
            )?;
            let prereq_pairs: Vec<(String, f64)> = prereq_stmt
                .query_map([&kp_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;

            let mut all_ids = Vec::with_capacity(1 + prereq_pairs.len());
            all_ids.push(kp_id.clone());
            for (pid, _) in &prereq_pairs {
                all_ids.push(pid.clone());
            }

            let metrics = compute_kp_mastery_for_ids(&conn, &all_ids, now_ms)?;
            let kp_metric = metrics.get(&kp_id).cloned().ok_or_else(|| {
                AppError::invalid_input(format!("Knowledge point not found: {kp_id}"))
            })?;
            let evidence_summary = summarize_kp_evidence(&conn, &kp_id)?;

            let mut prereq_items = Vec::with_capacity(prereq_pairs.len());
            let mut lines = vec![format!(
                "KP '{}' ({kp_id}): mastery={}%, tier={}, attempts={}, openMistakes={}, dueCards={}",
                kp_metric.title,
                kp_metric.mastery_pct,
                kp_metric.tier,
                kp_metric.attempt_count,
                kp_metric.open_mistake_count,
                kp_metric.due_card_count,
            )];
            if !summary.trim().is_empty() {
                lines.push(format!("Summary: {}", summary.trim()));
            }
            if evidence_summary.total_count > 0 {
                lines.push(format!(
                    "Evidence records: total={}, teachback={}, scaffolding={}, transfer={}, attempts={}, reviews={}",
                    evidence_summary.total_count,
                    evidence_summary.teachback_count,
                    evidence_summary.scaffolding_count,
                    evidence_summary.transfer_count,
                    evidence_summary.attempt_count,
                    evidence_summary.review_count,
                ));
            }
            if prereq_pairs.is_empty() {
                lines.push("Direct prerequisites: none.".to_string());
            } else {
                lines.push("Direct prerequisites:".to_string());
                for (pid, strength) in &prereq_pairs {
                    if let Some(pm) = metrics.get(pid) {
                        lines.push(format!(
                            "- {} ({}): mastery={}%, tier={}, openMistakes={}, strength={:.2}",
                            pm.title,
                            pm.kp_id,
                            pm.mastery_pct,
                            pm.tier,
                            pm.open_mistake_count,
                            strength
                        ));
                        prereq_items.push(json!({
                            "kpId": pm.kp_id,
                            "title": pm.title,
                            "masteryScore": pm.mastery_score,
                            "masteryPct": pm.mastery_pct,
                            "tier": pm.tier,
                            "openMistakeCount": pm.open_mistake_count,
                            "strength": strength,
                        }));
                    }
                }
            }

            let structured = json!({
                "kpId": kp_id,
                "courseId": course_id,
                "title": title,
                "summary": summary,
                "masteryScore": kp_metric.mastery_score,
                "masteryPct": kp_metric.mastery_pct,
                "tier": kp_metric.tier,
                "attemptCount": kp_metric.attempt_count,
                "accuracy": kp_metric.accuracy,
                "openMistakeCount": kp_metric.open_mistake_count,
                "dueCardCount": kp_metric.due_card_count,
                "evidenceSummary": evidence_summary,
                "prerequisites": prereq_items,
            });
            (lines.join("\n"), structured)
        };

        Ok(ToolOutput::ok(content, Some(structured)))
    }
}

pub struct GetKpGroundTruthChunksTool;

#[async_trait]
impl AgentTool for GetKpGroundTruthChunksTool {
    fn name(&self) -> &'static str {
        "get_kp_ground_truth_chunks"
    }

    fn description(&self) -> &'static str {
        "Fetch authoritative textbook/lecture chunks linked to a knowledge point with verbatim [[cite:<chunkId>|p.<page>]] locators for private rubric verification."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID whose linked ground-truth chunks should be fetched."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of chunks to return (1-20, default 8).",
                    "minimum": 1,
                    "maximum": 20
                }
            },
            "required": ["kp_id"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("get_kp_ground_truth_chunks requires non-empty 'kp_id'")
        })?;
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 20) as i64)
            .unwrap_or(8);

        let (content, structured) = {
            let conn = ctx.state.db_read()?;
            let (_, kp_title, kp_summary, _) =
                load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;

            let mut stmt = conn.prepare(
                "SELECT ch.id, ch.material_id, m.title, COALESCE(s.title, ''),
                        ch.page_start, ch.page_end, ch.text, kpc.relevance
                 FROM knowledge_point_chunk kpc
                 JOIN chunk ch ON ch.id = kpc.chunk_id
                 JOIN material m ON m.id = ch.material_id
                 LEFT JOIN section s ON s.id = ch.section_id
                 WHERE kpc.kp_id = ?1
                   AND m.deleted_at IS NULL
                 ORDER BY kpc.relevance DESC, ch.ord ASC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![&kp_id, limit], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i32>(4)?,
                    r.get::<_, i32>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, f64>(7)?,
                ))
            })?;

            let mut chunks_json = Vec::new();
            let mut blocks = Vec::new();
            for row in rows {
                let (
                    chunk_id,
                    material_id,
                    material_title,
                    section_title,
                    page_start,
                    page_end,
                    raw_text,
                    relevance,
                ) = row?;
                let page = page_start.max(1);
                let citation = format!("[[cite:{chunk_id}|p.{page}]]");
                let (text, truncated) = truncate_chars(raw_text.trim(), 2000);
                blocks.push(format!(
                    "{citation} ({material_title} — {section_title}, p.{page}, rel={relevance:.2})\n{text}"
                ));
                chunks_json.push(json!({
                    "chunkId": chunk_id,
                    "materialId": material_id,
                    "materialTitle": material_title,
                    "sectionTitle": section_title,
                    "pageStart": page_start,
                    "pageEnd": page_end,
                    "citation": citation,
                    "relevance": relevance,
                    "text": text,
                    "truncated": truncated,
                }));
            }

            let content = if blocks.is_empty() {
                format!(
                    "No linked source chunks found for knowledge point '{kp_title}' ({kp_id}). Summary: {kp_summary}"
                )
            } else {
                format!(
                    "Ground-truth chunks for '{kp_title}' ({kp_id}):\n\n{}",
                    blocks.join("\n\n---\n\n")
                )
            };

            let structured = json!({
                "kpId": kp_id,
                "kpTitle": kp_title,
                "chunks": chunks_json,
            });
            (content, structured)
        };

        Ok(ToolOutput::ok(content, Some(structured)))
    }
}

pub struct LogScaffoldingSessionTool;

#[async_trait]
impl AgentTool for LogScaffoldingSessionTool {
    fn name(&self) -> &'static str {
        "log_scaffolding_session"
    }

    fn description(&self) -> &'static str {
        "Record Socratic scaffolding learning evidence for a knowledge point, capturing hints used, achieved score, sticking breakpoint, and articulated invariant rule."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID for which scaffolding occurred (optional when session is scoped to a KP, question, or material)."
                },
                "score": {
                    "type": "number",
                    "description": "Achieved mastery/completion score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "hints_used": {
                    "type": "integer",
                    "description": "Number of hint tiers consumed by the learner (0-4+).",
                    "minimum": 0
                },
                "breakpoint_step": {
                    "type": "string",
                    "description": "Optional description of the step or concept where the learner got stuck."
                },
                "invariant_rule": {
                    "type": "string",
                    "description": "Optional invariant rule articulated by the learner."
                },
                "confidence": {
                    "type": "integer",
                    "description": "Optional self-reported or estimated learner confidence (1-5).",
                    "minimum": 1,
                    "maximum": 5
                },
                "notes": {
                    "type": "string",
                    "description": "Optional concise session debrief note."
                }
            },
            "required": ["score", "hints_used"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let score = get_opt_f64(&args, &["score"]).ok_or_else(|| {
            AppError::invalid_input("log_scaffolding_session requires numeric 'score' in [0, 1]")
        })?;
        let hints_used = get_opt_i64(&args, &["hints_used", "hintsUsed"]).unwrap_or(0);
        if hints_used < 0 {
            return Err(AppError::invalid_input(
                "log_scaffolding_session 'hints_used' cannot be negative",
            ));
        }
        let breakpoint_step =
            get_opt_str(&args, &["breakpoint_step", "breakpointStep"]).map(ToOwned::to_owned);
        let invariant_rule =
            get_opt_str(&args, &["invariant_rule", "invariantRule"]).map(ToOwned::to_owned);
        let notes = get_opt_str(&args, &["notes"]).map(ToOwned::to_owned);
        let confidence = get_opt_i64(&args, &["confidence"]).map(|c| c.clamp(1, 5));
        let question_id = get_opt_str(&args, &["question_id", "questionId"]).map(ToOwned::to_owned);
        let kp_id_opt = resolve_kp_id_arg(ctx, &args);

        let (record_opt, mastery_pct, degraded_scope) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            verify_args_and_entity_course_in_ctx(&conn, ctx, &args, None, "course")?;
            if let Some(ref qid) = question_id
                && let Some(q_cid) = conn
                    .query_row(
                        "SELECT course_id FROM question WHERE id = ?1 AND deleted_at IS NULL",
                        [qid],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
            {
                verify_args_and_entity_course_in_ctx(
                    &conn,
                    ctx,
                    &args,
                    Some(&q_cid),
                    &format!("question '{qid}'"),
                )?;
            }

            let mut degraded_material_id: Option<String> = None;
            let mut degraded_course_id: Option<String> = None;

            let kp_id_resolved: Option<String> = match kp_id_opt {
                Some(kid) => {
                    let _ = load_active_kp_meta_scoped(&conn, ctx, &args, &kid)?;
                    Some(kid)
                }
                None => {
                    if let Some(ref qid) = question_id {
                        let linked: Option<String> = conn
                            .query_row(
                                "SELECT qk.kp_id
                                 FROM question_kp qk
                                 JOIN knowledge_point kp ON kp.id = qk.kp_id
                                 WHERE qk.question_id = ?1 AND kp.deleted_at IS NULL
                                 ORDER BY qk.weight DESC LIMIT 1",
                                [qid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        Some(linked.ok_or_else(|| {
                            AppError::invalid_input(
                                "log_scaffolding_session requires a valid 'kp_id'",
                            )
                        })?)
                    } else {
                        let mut mat_candidate: Option<String> = None;
                        let mut course_candidate: Option<String> = None;
                        let mut session_kp_candidate: Option<String> = None;

                        let scope_kind = ctx.scope_kind.trim().to_ascii_lowercase();
                        let scope_id = ctx.scope_id.trim();
                        if scope_kind == "material" && !scope_id.is_empty() {
                            mat_candidate = Some(scope_id.to_string());
                        } else if scope_kind == "course" && !scope_id.is_empty() {
                            course_candidate = Some(scope_id.to_string());
                        }

                        if let Some(sid) = ctx
                            .session_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            && let Some((s_kp, s_mat, s_scope_type, s_scope_id, s_state_json)) = conn
                                .query_row(
                                    "SELECT kp_id, material_id, scope_type, scope_id, state_json
                                     FROM tutor_session
                                     WHERE id = ?1",
                                    [sid],
                                    |r| {
                                        Ok((
                                            r.get::<_, Option<String>>(0)?,
                                            r.get::<_, Option<String>>(1)?,
                                            r.get::<_, String>(2)?,
                                            r.get::<_, Option<String>>(3)?,
                                            r.get::<_, String>(4)?,
                                        ))
                                    },
                                )
                                .optional()?
                        {
                            session_kp_candidate =
                                s_kp.filter(|s| !s.trim().is_empty());
                            if mat_candidate.is_none() {
                                mat_candidate = s_mat
                                    .filter(|s| !s.trim().is_empty())
                                    .or_else(|| {
                                        (s_scope_type == "material")
                                            .then_some(s_scope_id.clone())
                                            .flatten()
                                            .filter(|s| !s.trim().is_empty())
                                    });
                            }
                            if course_candidate.is_none() {
                                if s_scope_type == "course" {
                                    course_candidate =
                                        s_scope_id.filter(|s| !s.trim().is_empty());
                                }
                                if course_candidate.is_none()
                                    && let Ok(parsed) =
                                        serde_json::from_str::<Value>(&s_state_json)
                                {
                                    course_candidate = parsed
                                        .get("courseId")
                                        .and_then(|v| v.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(ToOwned::to_owned);
                                }
                            }
                        }

                        let mut valid_mat: Option<String> = None;
                        let mut valid_course: Option<String> = None;

                        if let Some(ref mid) = mat_candidate
                            && let Some(mat_course) = conn
                                .query_row(
                                    "SELECT m.course_id
                                     FROM material m
                                     JOIN course c ON c.id = m.course_id
                                     WHERE m.id = ?1
                                       AND m.deleted_at IS NULL
                                       AND c.deleted_at IS NULL
                                       AND c.is_implicit != 2",
                                    [mid],
                                    |r| r.get::<_, String>(0),
                                )
                                .optional()?
                            && mat_course != RESEARCH_LIBRARY_COURSE_ID
                        {
                            valid_mat = Some(mid.clone());
                            valid_course = Some(mat_course);
                        }

                        if valid_course.is_none()
                            && let Some(ref cid) = course_candidate
                            && cid != RESEARCH_LIBRARY_COURSE_ID
                            && conn
                                .query_row(
                                    "SELECT id
                                     FROM course
                                     WHERE id = ?1 AND deleted_at IS NULL AND is_implicit != 2",
                                    [cid],
                                    |r| r.get::<_, String>(0),
                                )
                                .optional()?
                                .is_some()
                        {
                            valid_course = Some(cid.clone());
                        }

                        let mut resolved: Option<String> = None;
                        if let Some(ref kid) = session_kp_candidate {
                            resolved = conn
                                .query_row(
                                    "SELECT kp.id
                                     FROM knowledge_point kp
                                     JOIN course c ON c.id = kp.course_id
                                     WHERE kp.id = ?1
                                       AND kp.deleted_at IS NULL
                                       AND c.deleted_at IS NULL
                                       AND c.is_implicit != 2",
                                    [kid],
                                    |r| r.get(0),
                                )
                                .optional()?;
                        }
                        if resolved.is_none()
                            && let Some(ref mid) = valid_mat
                        {
                            resolved = conn
                                .query_row(
                                    "SELECT kp.id
                                     FROM knowledge_point kp
                                     JOIN course c ON c.id = kp.course_id
                                     LEFT JOIN knowledge_point_chunk kpc ON kpc.kp_id = kp.id
                                     LEFT JOIN chunk ch ON ch.id = kpc.chunk_id
                                     WHERE (kp.material_id = ?1 OR ch.material_id = ?1)
                                       AND kp.deleted_at IS NULL
                                       AND c.deleted_at IS NULL
                                       AND c.is_implicit != 2
                                     ORDER BY kp.importance DESC, kp.updated_at DESC
                                     LIMIT 1",
                                    [mid],
                                    |r| r.get(0),
                                )
                                .optional()?;
                        }
                        if resolved.is_none()
                            && let Some(ref cid) = valid_course
                        {
                            resolved = conn
                                .query_row(
                                    "SELECT kp.id
                                     FROM knowledge_point kp
                                     JOIN course c ON c.id = kp.course_id
                                     LEFT JOIN material m ON m.id = kp.material_id
                                     WHERE kp.course_id = ?1
                                       AND kp.deleted_at IS NULL
                                       AND c.deleted_at IS NULL
                                       AND c.is_implicit != 2
                                       AND (kp.material_id IS NULL OR m.deleted_at IS NULL)
                                     ORDER BY kp.importance DESC, kp.updated_at DESC
                                     LIMIT 1",
                                    [cid],
                                    |r| r.get(0),
                                )
                                .optional()?;
                        }

                        if resolved.is_none() {
                            if valid_mat.is_none() && valid_course.is_none() {
                                return Err(AppError::invalid_input(
                                    "log_scaffolding_session requires non-empty 'kp_id'",
                                ));
                            }
                            degraded_material_id = valid_mat;
                            degraded_course_id = valid_course;
                        }
                        resolved
                    }
                }
            };

            if let Some(kp_id) = kp_id_resolved {
                let metadata = json!({
                    "agentId": ctx.agent_id,
                    "sessionId": ctx.session_id,
                    "questionId": question_id,
                    "breakpoint_step": breakpoint_step,
                    "invariant_rule": invariant_rule,
                    "notes": notes,
                });
                let record = record_learning_evidence(
                    &conn,
                    LearningEvidenceInput {
                        kp_id: kp_id.clone(),
                        source_kind: LearningEvidenceSource::Scaffolding,
                        score,
                        difficulty_weight: Some(1.0),
                        hints_used: Some(hints_used),
                        confidence,
                        metadata_json: Some(metadata.to_string()),
                        created_at: None,
                    },
                )?;
                let metrics = compute_kp_mastery_for_ids(&conn, &[kp_id], now_millis())?;
                let mastery_pct = metrics.values().next().map(|m| m.mastery_pct).unwrap_or(0);
                (Some(record), mastery_pct, None)
            } else {
                (None, 0, Some((degraded_material_id, degraded_course_id)))
            }
        };

        if let Some(record) = record_opt {
            let structured = json!({
                "tool": "log_scaffolding_session",
                "logged": true,
                "evidenceId": record.id,
                "kpId": record.kp_id,
                "score": record.score,
                "hintsUsed": record.hints_used,
                "updatedMasteryPct": mastery_pct,
            });
            Ok(ToolOutput::ok(
                format!(
                    "Logged scaffolding evidence {} for KP {} (score={:.2}, hints_used={}, updated mastery={}%).",
                    record.id, record.kp_id, record.score, record.hints_used, mastery_pct
                ),
                Some(structured),
            ))
        } else {
            let (mat_id, cid) = degraded_scope.unwrap_or((None, None));
            let structured = json!({
                "tool": "log_scaffolding_session",
                "logged": false,
                "reason": "no_knowledge_point_linked",
                "materialId": mat_id,
                "courseId": cid,
                "score": score,
                "hintsUsed": hints_used,
            });
            Ok(ToolOutput::ok(
                "No knowledge point is linked to this material/course yet; scaffolding session completed without writing learning_evidence.",
                Some(structured),
            ))
        }
    }
}

pub struct QueueVariantDrillTool;

#[async_trait]
impl AgentTool for QueueVariantDrillTool {
    fn name(&self) -> &'static str {
        "queue_variant_drill"
    }

    fn description(&self) -> &'static str {
        "Queue a recommended transfer variant drill by annotating an existing open mistake or opening a targeted mistake record linked to the question or knowledge point."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Optional knowledge point ID to target with a follow-up variant drill."
                },
                "question_id": {
                    "type": "string",
                    "description": "Optional source question ID that needed scaffolding."
                },
                "mistake_id": {
                    "type": "string",
                    "description": "Optional existing open mistake ID to attach the variant drill note to."
                },
                "focus_concept": {
                    "type": "string",
                    "description": "Concise description of the concept, sticking step, or transfer skill for the variant drill."
                },
                "flawed_rule": {
                    "type": "string",
                    "description": "Optional flawed rule or misconception observed."
                },
                "invariant_rule": {
                    "type": "string",
                    "description": "Optional corrected invariant rule to verify in the variant drill."
                }
            },
            "required": ["focus_concept"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let focus_concept = get_opt_str(&args, &["focus_concept", "focusConcept", "reason"])
            .ok_or_else(|| {
                AppError::invalid_input("queue_variant_drill requires non-empty 'focus_concept'")
            })?
            .to_string();
        let kp_id_arg = resolve_kp_id_arg(ctx, &args);
        let question_id_arg =
            get_opt_str(&args, &["question_id", "questionId"]).map(ToOwned::to_owned);
        let mistake_id_arg = resolve_mistake_id_arg_scoped(ctx, &args)?;
        let flawed_rule = get_opt_str(&args, &["flawed_rule", "flawedRule"]).map(ToOwned::to_owned);
        let invariant_rule =
            get_opt_str(&args, &["invariant_rule", "invariantRule"]).map(ToOwned::to_owned);

        let (mistake_id, created, resolved_kp_id, resolved_question_id) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            verify_args_and_entity_course_in_ctx(&conn, ctx, &args, None, "course")?;
            if let Some(ref kid) = kp_id_arg {
                let _ = load_active_kp_meta_scoped(&conn, ctx, &args, kid)?;
            }
            if let Some(ref qid) = question_id_arg
                && let Some(q_cid) = conn
                    .query_row(
                        "SELECT course_id FROM question WHERE id = ?1 AND deleted_at IS NULL",
                        [qid],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
            {
                verify_args_and_entity_course_in_ctx(
                    &conn,
                    ctx,
                    &args,
                    Some(&q_cid),
                    &format!("question '{qid}'"),
                )?;
            }
            if let Some(ref mid) = mistake_id_arg {
                // An explicit drill target must never fall back to a different
                // open mistake if it was deleted during a coaching session.
                let m_cid: String = conn
                    .query_row(
                        "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                        [mid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        AppError::invalid_input("The selected mistake is unavailable")
                    })?;
                verify_args_and_entity_course_in_ctx(
                    &conn,
                    ctx,
                    &args,
                    Some(&m_cid),
                    &format!("mistake '{mid}'"),
                )?;
            }
            let now = now_millis();
            let note_entry = format!("[Variant Drill Queued] {focus_concept}");

            let mut existing_mistake: Option<(String, Option<String>, Option<String>, Option<String>)> =
                None;
            if let Some(ref mid) = mistake_id_arg {
                existing_mistake = conn
                    .query_row(
                        "SELECT id, notes, kp_id, question_id
                         FROM mistake
                         WHERE id = ?1 AND deleted_at IS NULL",
                        [mid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
            }
            if existing_mistake.is_none()
                && let Some(ref qid) = question_id_arg
            {
                existing_mistake = conn
                    .query_row(
                        "SELECT id, notes, kp_id, question_id
                         FROM mistake
                         WHERE question_id = ?1 AND status = 'open' AND deleted_at IS NULL
                         ORDER BY updated_at DESC LIMIT 1",
                        [qid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
            }
            if existing_mistake.is_none()
                && let Some(ref kid) = kp_id_arg
            {
                existing_mistake = conn
                    .query_row(
                        "SELECT id, notes, kp_id, question_id
                         FROM mistake
                         WHERE kp_id = ?1 AND status = 'open' AND deleted_at IS NULL
                         ORDER BY updated_at DESC LIMIT 1",
                        [kid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
            }

            if let Some((mid, prev_notes, prev_kp, prev_q)) = existing_mistake {
                if let Some(ref qid) = prev_q {
                    check_available_question(&conn, qid)?;
                }
                let merged_notes = match prev_notes.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(existing) if existing.contains(&note_entry) => existing.to_string(),
                    Some(existing) => format!("{existing}\n{note_entry}"),
                    None => note_entry,
                };
                conn.execute(
                    "UPDATE mistake
                     SET notes = ?1,
                         flawed_rule = COALESCE(?2, flawed_rule),
                         invariant_rule = COALESCE(?3, invariant_rule),
                         updated_at = ?4
                     WHERE id = ?5",
                    params![merged_notes, flawed_rule, invariant_rule, now, &mid],
                )?;
                (
                    mid,
                    false,
                    prev_kp.or(kp_id_arg),
                    prev_q.or(question_id_arg),
                )
            } else {
                // Create a clean open mistake entry for variant drill follow-up.
                let mut course_id: Option<String> = None;
                let mut stem: Option<String> = None;
                let mut validated_question_id: Option<String> = None;
                let mut validated_kp_id: Option<String> = None;

                if let Some(ref qid) = question_id_arg {
                    let qrow: Option<(String, String)> = conn
                        .query_row(
                            "SELECT q.course_id, q.stem
                             FROM question q
                             JOIN course c ON c.id = q.course_id
                             WHERE q.id = ?1 AND q.deleted_at IS NULL AND c.deleted_at IS NULL",
                            [qid],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    if let Some((cid, qstem)) = qrow {
                        course_id = Some(cid);
                        stem = Some(qstem);
                        validated_question_id = Some(qid.clone());
                    }
                }

                if let Some(ref kid) = kp_id_arg
                    && let Ok((cid, ktitle, _, _)) = load_active_kp_meta(&conn, kid)
                {
                    if course_id.is_none() {
                        course_id = Some(cid);
                    }
                    if stem.is_none() {
                        stem = Some(format!("Variant drill target: {ktitle} — {focus_concept}"));
                    }
                    validated_kp_id = Some(kid.clone());
                }

                if course_id.is_none() {
                    let sk = ctx.scope_kind.trim().to_ascii_lowercase();
                    let sid = ctx.scope_id.trim();
                    if sk == "course" && !sid.is_empty() {
                        course_id = Some(sid.to_string());
                    } else if sk == "material" && !sid.is_empty() {
                        course_id = conn
                            .query_row(
                                "SELECT course_id FROM material WHERE id = ?1 AND deleted_at IS NULL",
                                [sid],
                                |r| r.get(0),
                            )
                            .optional()?;
                    }
                }

                let cid = course_id.ok_or_else(|| {
                    AppError::invalid_input(
                        "queue_variant_drill could not resolve a valid course from question_id, kp_id, or scope",
                    )
                })?;
                let cid = ensure_study_course_id(&conn, &cid)?;
                let final_stem = stem.unwrap_or_else(|| format!("Variant drill: {focus_concept}"));
                let new_id = Uuid::now_v7().to_string();

                conn.execute(
                    "INSERT INTO mistake (
                        id, course_id, question_id, attempt_id, kp_id, status,
                        error_type, error_reason, diagnosis, source_image_path,
                        stem, notes, flawed_rule, invariant_rule, created_at, updated_at
                     ) VALUES (
                        ?1, ?2, ?3, NULL, ?4, 'open',
                        'method_unknown', ?5, ?6, NULL,
                        ?7, ?8, ?9, ?10, ?11, ?11
                     )",
                    params![
                        &new_id,
                        &cid,
                        &validated_question_id,
                        &validated_kp_id,
                        "Queued from Socratic scaffolding",
                        &focus_concept,
                        &final_stem,
                        &note_entry,
                        &flawed_rule,
                        &invariant_rule,
                        now,
                    ],
                )?;

                (new_id, true, validated_kp_id, validated_question_id)
            }
        };

        let structured = json!({
            "tool": "queue_variant_drill",
            "mistakeId": mistake_id,
            "created": created,
            "kpId": resolved_kp_id,
            "questionId": resolved_question_id,
            "focusConcept": focus_concept,
        });
        let action_desc = if created {
            "Created open mistake and queued variant drill"
        } else {
            "Attached variant drill recommendation to open mistake"
        };
        Ok(ToolOutput::ok(
            format!("{action_desc} ({mistake_id}): {focus_concept}"),
            Some(structured),
        ))
    }
}

pub struct RecordTeachbackEvidenceTool;

#[async_trait]
impl AgentTool for RecordTeachbackEvidenceTool {
    fn name(&self) -> &'static str {
        "record_teachback_evidence"
    }

    fn description(&self) -> &'static str {
        "Persist Feynman teach-back examination evidence for a knowledge point including overall score, rubric sub-scores, confidence, and diagnosed misconceptions."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID evaluated during teach-back."
                },
                "score": {
                    "type": "number",
                    "description": "Calibrated overall mastery score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "confidence": {
                    "type": "integer",
                    "description": "Estimated learner confidence / clarity rating (1-5).",
                    "minimum": 1,
                    "maximum": 5
                },
                "coverage_score": {
                    "type": "number",
                    "description": "Rubric coverage score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "accuracy_score": {
                    "type": "number",
                    "description": "Rubric conceptual accuracy score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "boundary_score": {
                    "type": "number",
                    "description": "Rubric boundary conditions & edge cases score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "transfer_score": {
                    "type": "number",
                    "description": "Optional rubric transfer application score in [0.0, 1.0].",
                    "minimum": 0.0,
                    "maximum": 1.0
                },
                "misconceptions": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Concise list of misconceptions or blindspots detected."
                },
                "strengths": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional list of concepts explained accurately."
                },
                "summary": {
                    "type": "string",
                    "description": "Optional concise rubric debrief summary."
                },
                "source_kind": {
                    "type": "string",
                    "enum": ["teachback", "transfer"],
                    "description": "Optional evidence source kind: 'teachback' (default) or 'transfer' when evaluating a cross-KP transfer / Spot-the-Flaw defense."
                }
            },
            "required": ["kp_id", "score"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("record_teachback_evidence requires non-empty 'kp_id'")
        })?;
        let score = get_opt_f64(&args, &["score"]).ok_or_else(|| {
            AppError::invalid_input("record_teachback_evidence requires numeric 'score' in [0, 1]")
        })?;
        let confidence = get_opt_i64(&args, &["confidence"]).map(|c| c.clamp(1, 5));
        let coverage_score =
            get_opt_f64(&args, &["coverage_score", "coverageScore"]).map(|v| v.clamp(0.0, 1.0));
        let accuracy_score =
            get_opt_f64(&args, &["accuracy_score", "accuracyScore"]).map(|v| v.clamp(0.0, 1.0));
        let boundary_score =
            get_opt_f64(&args, &["boundary_score", "boundaryScore"]).map(|v| v.clamp(0.0, 1.0));
        let transfer_score =
            get_opt_f64(&args, &["transfer_score", "transferScore"]).map(|v| v.clamp(0.0, 1.0));
        let misconceptions = get_opt_string_vec(&args, &["misconceptions"]);
        let strengths = get_opt_string_vec(&args, &["strengths"]);
        let summary = get_opt_str(&args, &["summary"]).map(ToOwned::to_owned);
        let explicit_source = get_opt_str(&args, &["source_kind", "sourceKind"]).map(|s| {
            if s.eq_ignore_ascii_case("transfer") {
                LearningEvidenceSource::Transfer
            } else {
                LearningEvidenceSource::Teachback
            }
        });

        let metadata = json!({
            "agentId": ctx.agent_id,
            "sessionId": ctx.session_id,
            "coverage_score": coverage_score,
            "accuracy_score": accuracy_score,
            "boundary_score": boundary_score,
            "transfer_score": transfer_score,
            "misconceptions": misconceptions,
            "strengths": strengths,
            "summary": summary,
        });

        let (record, mastery_pct, mastery_tier) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let _ = load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;
            let source_kind = match explicit_source {
                Some(kind) => kind,
                None => {
                    let is_defense_session = ctx
                        .session_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .and_then(|sid| {
                            conn.query_row(
                                "SELECT state_json FROM tutor_session WHERE id = ?1",
                                [sid],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .ok()
                            .flatten()
                        })
                        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                        .and_then(|v| v.get("defenseMode").and_then(|b| b.as_bool()))
                        .unwrap_or(false);
                    if is_defense_session {
                        LearningEvidenceSource::Transfer
                    } else {
                        LearningEvidenceSource::Teachback
                    }
                }
            };
            let record = record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: kp_id.clone(),
                    source_kind,
                    score,
                    difficulty_weight: Some(1.0),
                    hints_used: Some(0),
                    confidence,
                    metadata_json: Some(metadata.to_string()),
                    created_at: None,
                },
            )?;
            let metrics = compute_kp_mastery_for_ids(&conn, &[kp_id], now_millis())?;
            let (pct, tier) = metrics
                .values()
                .next()
                .map(|m| (m.mastery_pct, m.tier.clone()))
                .unwrap_or((0, "weak".to_string()));
            (record, pct, tier)
        };

        let structured = json!({
            "tool": "record_teachback_evidence",
            "evidenceId": record.id,
            "kpId": record.kp_id,
            "sourceKind": record.source_kind.as_str(),
            "score": record.score,
            "confidence": record.confidence,
            "updatedMasteryPct": mastery_pct,
            "updatedTier": mastery_tier,
        });
        Ok(ToolOutput::ok(
            format!(
                "Recorded {} evidence {} for KP {} (score={:.2}, updated mastery={}% [{}]).",
                record.source_kind.as_str(),
                record.id,
                record.kp_id,
                record.score,
                mastery_pct,
                mastery_tier
            ),
            Some(structured),
        ))
    }
}

pub struct CreateGapFlashcardsTool;

#[async_trait]
impl AgentTool for CreateGapFlashcardsTool {
    fn name(&self) -> &'static str {
        "create_gap_flashcards"
    }

    fn description(&self) -> &'static str {
        "Create targeted spaced-repetition flashcards (plus review cards) for verified knowledge blindspots detected during teach-back (maximum 5 flashcards per session)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID to link the created flashcards to."
                },
                "cards": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 5,
                    "description": "List of targeted gap flashcards (max 5 per session).",
                    "items": {
                        "type": "object",
                        "properties": {
                            "front": {
                                "type": "string",
                                "description": "Prompt or question testing the blindspot."
                            },
                            "back": {
                                "type": "string",
                                "description": "Concise, accurate ground-truth answer."
                            },
                            "tags": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Optional tags."
                            }
                        },
                        "required": ["front", "back"]
                    }
                }
            },
            "required": ["kp_id", "cards"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("create_gap_flashcards requires non-empty 'kp_id'")
        })?;
        let raw_cards = args
            .get("cards")
            .and_then(|v| v.as_array())
            .ok_or_else(|| AppError::invalid_input("create_gap_flashcards requires array 'cards'"))?;
        if raw_cards.is_empty() {
            return Err(AppError::invalid_input(
                "create_gap_flashcards requires at least 1 card in 'cards'",
            ));
        }

        let mut parsed_cards: Vec<(String, String, Vec<String>)> = Vec::new();
        for (idx, item) in raw_cards.iter().enumerate() {
            let front = item
                .get("front")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::invalid_input(format!(
                        "create_gap_flashcards cards[{idx}] requires non-empty 'front'"
                    ))
                })?
                .to_string();
            let back = item
                .get("back")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::invalid_input(format!(
                        "create_gap_flashcards cards[{idx}] requires non-empty 'back'"
                    ))
                })?
                .to_string();
            let mut tags: Vec<String> = item
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let mut seen: HashSet<String> = tags.iter().cloned().collect();
            let default_tag = if ctx.agent_id == "misconception-diagnostician" {
                "misconception-repair"
            } else {
                "feynman-gap"
            };
            if seen.insert(default_tag.to_string()) {
                tags.push(default_tag.to_string());
            }
            parsed_cards.push((front, back, tags));
        }

        let (created_ids, skipped_due_to_cap) = {
            let mut conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let _ = load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;
            let already = count_session_created_gap_flashcards(&conn, ctx.session_id.as_deref())?;
            let remaining = MAX_GAP_FLASHCARDS_PER_SESSION.saturating_sub(already);
            if remaining == 0 {
                return Ok(ToolOutput::ok(
                    format!(
                        "Session gap flashcard cap ({MAX_GAP_FLASHCARDS_PER_SESSION}) already reached; no additional flashcards created."
                    ),
                    Some(json!({
                        "tool": "create_gap_flashcards",
                        "kpId": kp_id,
                        "createdCount": 0,
                        "flashcardIds": [],
                        "capped": true,
                    })),
                ));
            }
            let to_create_count = parsed_cards.len().min(remaining);
            let skipped = parsed_cards.len().saturating_sub(to_create_count);
            let mut ids = Vec::with_capacity(to_create_count);
            for (front, back, tags) in parsed_cards.into_iter().take(to_create_count) {
                let fc = create_flashcard(
                    &mut conn,
                    CreateFlashcardInput {
                        course_id: None,
                        material_id: None,
                        plan_id: None,
                        kp_id: Some(kp_id.clone()),
                        front,
                        back,
                        tags: Some(tags),
                    },
                )?;
                ids.push(fc.id);
            }
            (ids, skipped)
        };

        let structured = json!({
            "tool": "create_gap_flashcards",
            "kpId": kp_id,
            "createdCount": created_ids.len(),
            "flashcardIds": created_ids,
            "skippedDueToCap": skipped_due_to_cap,
        });
        let content = serde_json::to_string(&structured)
            .unwrap_or_else(|_| format!("Created {} gap flashcard(s).", created_ids.len()));
        Ok(ToolOutput::ok(content, Some(structured)))
    }
}

pub struct CreateMistakeRecordTool;

#[async_trait]
impl AgentTool for CreateMistakeRecordTool {
    fn name(&self) -> &'static str {
        "create_mistake_record"
    }

    fn description(&self) -> &'static str {
        "Insert an open mistake record capturing a diagnosed misconception, flawed mental rule, and corrected invariant rule for a knowledge point."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID where the misconception surfaced."
                },
                "stem": {
                    "type": "string",
                    "description": "Concise prompt or problem framing the blindspot/misconception."
                },
                "diagnosis": {
                    "type": "string",
                    "description": "Clear diagnosis of what was missed or confused."
                },
                "flawed_rule": {
                    "type": "string",
                    "description": "Optional flawed rule or incorrect mental model held by the learner."
                },
                "invariant_rule": {
                    "type": "string",
                    "description": "Optional corrected invariant rule or ground-truth principle."
                },
                "error_type": {
                    "type": "string",
                    "description": "Optional mistake error type (concept_unclear, knowledge_gap, method_unknown, calculation_error, misread_question)."
                },
                "notes": {
                    "type": "string",
                    "description": "Optional supplementary notes."
                }
            },
            "required": ["kp_id", "stem", "diagnosis"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("create_mistake_record requires non-empty 'kp_id'")
        })?;
        let stem = get_opt_str(&args, &["stem"])
            .ok_or_else(|| {
                AppError::invalid_input("create_mistake_record requires non-empty 'stem'")
            })?
            .to_string();
        let diagnosis = get_opt_str(&args, &["diagnosis"])
            .ok_or_else(|| {
                AppError::invalid_input("create_mistake_record requires non-empty 'diagnosis'")
            })?
            .to_string();
        let flawed_rule = get_opt_str(&args, &["flawed_rule", "flawedRule"]).map(ToOwned::to_owned);
        let invariant_rule =
            get_opt_str(&args, &["invariant_rule", "invariantRule"]).map(ToOwned::to_owned);
        let error_type = get_opt_str(&args, &["error_type", "errorType"])
            .and_then(normalize_error_type)
            .unwrap_or("concept_unclear");
        let notes = get_opt_str(&args, &["notes"]).map(ToOwned::to_owned);

        let (mistake_id, course_id) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (raw_course_id, _, _, _) =
                load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;
            let course_id = ensure_study_course_id(&conn, &raw_course_id)?;
            let mistake_id = Uuid::now_v7().to_string();
            let now = now_millis();

            conn.execute(
                "INSERT INTO mistake (
                    id, course_id, question_id, attempt_id, kp_id, status,
                    error_type, error_reason, diagnosis, source_image_path,
                    stem, notes, flawed_rule, invariant_rule, created_at, updated_at
                 ) VALUES (
                    ?1, ?2, NULL, NULL, ?3, 'open',
                    ?4, ?5, ?6, NULL,
                    ?7, ?8, ?9, ?10, ?11, ?11
                 )",
                params![
                    &mistake_id,
                    &course_id,
                    &kp_id,
                    error_type,
                    format!("Diagnosed by {}", ctx.agent_id),
                    &diagnosis,
                    &stem,
                    &notes,
                    &flawed_rule,
                    &invariant_rule,
                    now,
                ],
            )?;
            (mistake_id, course_id)
        };

        let structured = json!({
            "tool": "create_mistake_record",
            "mistakeId": mistake_id,
            "courseId": course_id,
            "kpId": kp_id,
            "status": "open",
            "errorType": error_type,
            "flawedRule": flawed_rule,
            "invariantRule": invariant_rule,
        });
        Ok(ToolOutput::ok(
            format!("Created open mistake record {mistake_id} for KP {kp_id} ({error_type})."),
            Some(structured),
        ))
    }
}

fn resolve_mistake_id_arg_scoped(ctx: &ToolContext, args: &Value) -> AppResult<Option<String>> {
    let scope_kind = ctx.scope_kind.trim().to_ascii_lowercase();
    let scope_id = ctx.scope_id.trim();
    if let Some(mid) = get_opt_str(args, &["mistake_id", "mistakeId"]) {
        if scope_kind == "mistake" && !scope_id.is_empty() && mid != scope_id {
            return Err(tool_access_denied(format!(
                "Cross-mistake access denied: active scope is mistake '{scope_id}', cannot target mistake '{mid}'"
            )));
        }
        return Ok(Some(mid.to_string()));
    }
    if scope_kind == "mistake" && !scope_id.is_empty() {
        return Ok(Some(scope_id.to_string()));
    }
    Ok(None)
}

pub struct ListPastMistakesForKpTool;

#[async_trait]
impl AgentTool for ListPastMistakesForKpTool {
    fn name(&self) -> &'static str {
        "list_past_mistakes_for_kp"
    }

    fn description(&self) -> &'static str {
        "List recent open, reviewed, and resolved mistakes for the same knowledge point (including error types, flawed_rule, invariant_rule, and dates) to detect recurring misconception patterns."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kp_id": {
                    "type": "string",
                    "description": "Knowledge point ID to inspect past mistakes for."
                },
                "exclude_mistake_id": {
                    "type": "string",
                    "description": "Optional mistake ID to omit from the historical list."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of past mistakes to return (1-20, default 10).",
                    "minimum": 1,
                    "maximum": 20
                }
            },
            "required": ["kp_id"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::ReadOnly
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let kp_id = resolve_kp_id_arg(ctx, &args).ok_or_else(|| {
            AppError::invalid_input("list_past_mistakes_for_kp requires non-empty 'kp_id'")
        })?;
        let exclude_mistake_id =
            get_opt_str(&args, &["exclude_mistake_id", "excludeMistakeId"]).map(ToOwned::to_owned);
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 20) as i64)
            .unwrap_or(10);

        let (content, structured) = {
            let conn = ctx.state.db_read()?;
            let (_, kp_title, _, _) = load_active_kp_meta_scoped(&conn, ctx, &args, &kp_id)?;

            let mut stmt = conn.prepare(
                "SELECT m.id, m.status, m.error_type, m.error_reason, m.diagnosis,
                        m.flawed_rule, m.invariant_rule, m.verified_by_attempt_id,
                        m.stem, m.created_at, m.updated_at
                 FROM mistake m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.deleted_at IS NULL
                   AND c.deleted_at IS NULL
                   AND (
                     m.kp_id = ?1
                     OR EXISTS (
                       SELECT 1 FROM question_kp qk
                       WHERE qk.question_id = m.question_id AND qk.kp_id = ?1
                     )
                   )
                   AND (?2 IS NULL OR m.id != ?2)
                 ORDER BY m.updated_at DESC, m.created_at DESC
                 LIMIT ?3",
            )?;

            let rows = stmt.query_map(params![&kp_id, &exclude_mistake_id, limit], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            })?;

            let mut items_json = Vec::new();
            let mut lines = Vec::new();
            let mut error_type_counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut flawed_rules: Vec<String> = Vec::new();

            for row in rows {
                let (
                    id,
                    status,
                    error_type,
                    error_reason,
                    diagnosis,
                    flawed_rule,
                    invariant_rule,
                    verified_by_attempt_id,
                    stem,
                    created_at,
                    updated_at,
                ) = row?;

                *error_type_counts.entry(error_type.clone()).or_insert(0) += 1;
                if let Some(ref fr) = flawed_rule
                    && !fr.trim().is_empty()
                {
                    flawed_rules.push(fr.trim().to_string());
                }

                let (stem_short, _) = truncate_chars(stem.trim(), 160);
                let mut line = format!(
                    "- [{status}] ({error_type}) id={id} updated_ms={updated_at} | stem: {stem_short}"
                );
                if let Some(ref fr) = flawed_rule
                    && !fr.trim().is_empty()
                {
                    line.push_str(&format!(" | flawed_rule: {}", fr.trim()));
                }
                if let Some(ref ir) = invariant_rule
                    && !ir.trim().is_empty()
                {
                    line.push_str(&format!(" | invariant_rule: {}", ir.trim()));
                }
                if let Some(ref diag) = diagnosis
                    && !diag.trim().is_empty()
                {
                    let (diag_short, _) = truncate_chars(diag.trim(), 120);
                    line.push_str(&format!(" | diagnosis: {diag_short}"));
                }
                lines.push(line);

                items_json.push(json!({
                    "mistakeId": id,
                    "status": status,
                    "errorType": error_type,
                    "errorReason": error_reason,
                    "diagnosis": diagnosis,
                    "flawedRule": flawed_rule,
                    "invariantRule": invariant_rule,
                    "verifiedByAttemptId": verified_by_attempt_id,
                    "stem": stem_short,
                    "createdAt": created_at,
                    "updatedAt": updated_at,
                }));
            }

            let content = if lines.is_empty() {
                format!("No past mistakes recorded for knowledge point '{kp_title}' ({kp_id}).")
            } else {
                let summary_counts: Vec<String> = error_type_counts
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                format!(
                    "Past mistakes for '{kp_title}' ({kp_id}) [total={}, errorTypes: {}]:\n{}",
                    items_json.len(),
                    summary_counts.join(", "),
                    lines.join("\n")
                )
            };

            let structured = json!({
                "tool": "list_past_mistakes_for_kp",
                "kpId": kp_id,
                "kpTitle": kp_title,
                "totalReturned": items_json.len(),
                "errorTypeCounts": error_type_counts,
                "observedFlawedRules": flawed_rules,
                "mistakes": items_json,
            });
            (content, structured)
        };

        Ok(ToolOutput::ok(content, Some(structured)))
    }
}

pub struct UpdateMistakeRootCauseTool;

#[async_trait]
impl AgentTool for UpdateMistakeRootCauseTool {
    fn name(&self) -> &'static str {
        "update_mistake_root_cause"
    }

    fn description(&self) -> &'static str {
        "Persist structured cognitive root-cause diagnosis on a mistake record: error_type, flawed_rule, invariant_rule, diagnosis, and optional error_reason. Never marks a mistake as resolved."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "mistake_id": {
                    "type": "string",
                    "description": "Target mistake ID to update."
                },
                "error_type": {
                    "type": "string",
                    "enum": ["concept_unclear", "misread_question", "calculation_error", "method_unknown", "knowledge_gap"],
                    "description": "Canonical mistake error category."
                },
                "flawed_rule": {
                    "type": "string",
                    "description": "Concise formulation of the flawed mental rule or overgeneralization the learner used."
                },
                "invariant_rule": {
                    "type": "string",
                    "description": "Precise, condition-bounded invariant principle that repairs the flawed rule."
                },
                "diagnosis": {
                    "type": "string",
                    "description": "Clinical root-cause explanation connecting the learner's reasoning to the conceptual breakdown."
                },
                "error_reason": {
                    "type": "string",
                    "description": "Optional concise summary of the immediate error reason."
                }
            },
            "required": ["mistake_id"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let mistake_id = resolve_mistake_id_arg_scoped(ctx, &args)?.ok_or_else(|| {
            AppError::invalid_input("update_mistake_root_cause requires non-empty 'mistake_id'")
        })?;
        let raw_error_type = get_opt_str(&args, &["error_type", "errorType"]);
        let error_type = match raw_error_type {
            Some(raw) => Some(normalize_error_type(raw).ok_or_else(|| {
                AppError::invalid_input(format!(
                    "update_mistake_root_cause unsupported error_type: '{raw}'"
                ))
            })?),
            None => None,
        };
        let flawed_rule = get_opt_str(&args, &["flawed_rule", "flawedRule"]).map(ToOwned::to_owned);
        let invariant_rule =
            get_opt_str(&args, &["invariant_rule", "invariantRule"]).map(ToOwned::to_owned);
        let diagnosis = get_opt_str(&args, &["diagnosis"]).map(ToOwned::to_owned);
        let error_reason =
            get_opt_str(&args, &["error_reason", "errorReason"]).map(ToOwned::to_owned);

        if error_type.is_none()
            && flawed_rule.is_none()
            && invariant_rule.is_none()
            && diagnosis.is_none()
            && error_reason.is_none()
        {
            return Err(AppError::invalid_input(
                "update_mistake_root_cause requires at least one of error_type, flawed_rule, invariant_rule, diagnosis, or error_reason",
            ));
        }

        let (status, final_error_type, final_flawed, final_invariant, final_diag, final_reason) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let existing: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                    [&mistake_id],
                    |r| r.get(0),
                )
                .optional()?;
            let course_id = existing.ok_or_else(|| {
                AppError::invalid_input(format!("Mistake not found: {mistake_id}"))
            })?;
            verify_args_and_entity_course_in_ctx(
                &conn,
                ctx,
                &args,
                Some(&course_id),
                &format!("mistake '{mistake_id}'"),
            )?;
            let _ = ensure_study_course_id(&conn, &course_id)?;
            let now = now_millis();

            conn.execute(
                "UPDATE mistake
                 SET error_type = COALESCE(?1, error_type),
                     flawed_rule = COALESCE(?2, flawed_rule),
                     invariant_rule = COALESCE(?3, invariant_rule),
                     diagnosis = COALESCE(?4, diagnosis),
                     error_reason = COALESCE(?5, error_reason),
                     updated_at = ?6
                 WHERE id = ?7 AND deleted_at IS NULL",
                params![
                    error_type,
                    &flawed_rule,
                    &invariant_rule,
                    &diagnosis,
                    &error_reason,
                    now,
                    &mistake_id,
                ],
            )?;

            conn.query_row(
                "SELECT status, error_type, flawed_rule, invariant_rule, diagnosis, error_reason
                 FROM mistake
                 WHERE id = ?1 AND deleted_at IS NULL",
                [&mistake_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                },
            )?
        };

        let structured = json!({
            "tool": "update_mistake_root_cause",
            "mistakeId": mistake_id,
            "status": status,
            "errorType": final_error_type,
            "flawedRule": final_flawed,
            "invariantRule": final_invariant,
            "diagnosis": final_diag,
            "errorReason": final_reason,
        });
        Ok(ToolOutput::ok(
            format!(
                "Updated root cause on mistake {mistake_id} (error_type={final_error_type}, status={status})."
            ),
            Some(structured),
        ))
    }
}

pub struct ResolveMistakeGuardedTool;

#[async_trait]
impl AgentTool for ResolveMistakeGuardedTool {
    fn name(&self) -> &'static str {
        "resolve_mistake_guarded"
    }

    fn description(&self) -> &'static str {
        "Deterministically resolve a mistake ONLY after verifying in SQLite that verified_by_attempt_id is a passing attempt (is_correct == 1 or score >= max_score * 0.6) on a question linked to mistake_id via mistake_variant."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "mistake_id": {
                    "type": "string",
                    "description": "Target mistake ID to resolve."
                },
                "verified_by_attempt_id": {
                    "type": "string",
                    "description": "Attempt ID proving the learner passed a linked mistake_variant question."
                }
            },
            "required": ["mistake_id", "verified_by_attempt_id"]
        })
    }

    fn access(&self) -> ToolAccess {
        ToolAccess::MutateState
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> AppResult<ToolOutput> {
        let mistake_id = resolve_mistake_id_arg_scoped(ctx, &args)?.ok_or_else(|| {
            AppError::invalid_input("resolve_mistake_guarded requires non-empty 'mistake_id'")
        })?;
        let attempt_id_opt = get_opt_str(
            &args,
            &[
                "verified_by_attempt_id",
                "verifiedByAttemptId",
                "attempt_id",
                "attemptId",
            ],
        )
        .map(ToOwned::to_owned);

        let guard_refusal = |reason: &str, attempt_id_val: Option<&str>| -> ToolOutput {
            ToolOutput {
                content: format!(
                    "variant_verification_required: learner must pass a linked mistake_variant attempt before resolving this mistake ({reason})"
                ),
                structured: Some(json!({
                    "tool": "resolve_mistake_guarded",
                    "code": "variant_verification_required",
                    "mistakeId": mistake_id,
                    "verifiedByAttemptId": attempt_id_val,
                    "verified": false,
                    "reason": reason,
                })),
                is_error: true,
            }
        };

        let Some(verified_by_attempt_id) = attempt_id_opt else {
            return Ok(guard_refusal("missing verified_by_attempt_id", None));
        };

        let verification_outcome = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let existing: Option<String> = conn
                .query_row(
                    "SELECT course_id FROM mistake WHERE id = ?1 AND deleted_at IS NULL",
                    [&mistake_id],
                    |r| r.get(0),
                )
                .optional()?;
            let course_id = existing.ok_or_else(|| {
                AppError::invalid_input(format!("Mistake not found: {mistake_id}"))
            })?;
            verify_args_and_entity_course_in_ctx(
                &conn,
                ctx,
                &args,
                Some(&course_id),
                &format!("mistake '{mistake_id}'"),
            )?;
            let _ = ensure_study_course_id(&conn, &course_id)?;

            let attempt_row: Option<(String, String, i64, f64, f64, Option<String>)> = conn
                .query_row(
                    "SELECT a.id, a.question_id, a.is_correct, a.score, a.max_score, mv.mistake_id
                     FROM attempt a
                     JOIN question q ON q.id = a.question_id AND q.deleted_at IS NULL
                     LEFT JOIN mistake_variant mv
                       ON mv.question_id = a.question_id AND mv.mistake_id = ?1
                     WHERE a.id = ?2 AND a.deleted_at IS NULL",
                    params![&mistake_id, &verified_by_attempt_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()?;

            match attempt_row {
                None => Err("attempt not found or deleted".to_string()),
                Some((_, question_id, is_correct, score, max_score, linked_mistake_id)) => {
                    if linked_mistake_id.as_deref() != Some(mistake_id.as_str()) {
                        Err(format!(
                            "attempt '{verified_by_attempt_id}' is on question '{question_id}', which is not linked to mistake '{mistake_id}' via mistake_variant"
                        ))
                    } else {
                        let passed = is_correct == 1
                            || (score.is_finite()
                                && max_score.is_finite()
                                && max_score > 0.0
                                && score + 1e-9 >= max_score * 0.6);
                        if !passed {
                            Err(format!(
                                "attempt '{verified_by_attempt_id}' did not pass (is_correct={is_correct}, score={score:.2}/{max_score:.2}, required >= 60%)"
                            ))
                        } else {
                            let now = now_millis();
                            conn.execute(
                                "UPDATE mistake
                                 SET status = 'resolved',
                                     verified_by_attempt_id = ?1,
                                     updated_at = ?2
                                 WHERE id = ?3 AND deleted_at IS NULL",
                                params![&verified_by_attempt_id, now, &mistake_id],
                            )?;
                            Ok((question_id, is_correct == 1, score, max_score))
                        }
                    }
                }
            }
        };

        match verification_outcome {
            Err(reason) => Ok(guard_refusal(&reason, Some(&verified_by_attempt_id))),
            Ok((variant_question_id, is_correct, score, max_score)) => {
                let structured = json!({
                    "tool": "resolve_mistake_guarded",
                    "mistakeId": mistake_id,
                    "verifiedByAttemptId": verified_by_attempt_id,
                    "variantQuestionId": variant_question_id,
                    "status": "resolved",
                    "verified": true,
                    "isCorrect": is_correct,
                    "score": score,
                    "maxScore": max_score,
                });
                Ok(ToolOutput::ok(
                    format!(
                        "Verified passing variant attempt {verified_by_attempt_id} (score={score:.2}/{max_score:.2}) on variant question {variant_question_id}; mistake {mistake_id} is now resolved."
                    ),
                    Some(structured),
                ))
            }
        }
    }
}

static LEARNING_TOOLS_REGISTRY: OnceLock<ToolRegistry> = OnceLock::new();

impl ToolRegistry {
    pub fn with_learning_tools() -> Self {
        LEARNING_TOOLS_REGISTRY
            .get_or_init(|| {
                let mut reg = Self::with_core_tools();
                reg.register(Arc::new(GetKpMasteryAndPrereqsTool));
                reg.register(Arc::new(GetKpGroundTruthChunksTool));
                reg.register(Arc::new(LogScaffoldingSessionTool));
                reg.register(Arc::new(QueueVariantDrillTool));
                reg.register(Arc::new(RecordTeachbackEvidenceTool));
                reg.register(Arc::new(CreateGapFlashcardsTool));
                reg.register(Arc::new(CreateMistakeRecordTool));
                reg.register(Arc::new(ListPastMistakesForKpTool));
                reg.register(Arc::new(UpdateMistakeRootCauseTool));
                reg.register(Arc::new(ResolveMistakeGuardedTool));
                reg
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use rusqlite::{Connection, params};
    use serde_json::json;
    use tempfile::tempdir;

    use crate::db::{now_millis, open_db};
    use crate::learning::evidence::list_learning_evidence_for_kp;
    use crate::learning::mastery::compute_kp_mastery_for_ids;
    use crate::learning::mistakes::mistake_get;
    use crate::learning::review::{flashcards_list, review_due_cards};
    use crate::llm::ToolCall;
    use crate::llm::gateway::{LlmGateway, RetryConfig};
    use crate::llm::transport::DirectHttpTransport;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use crate::state::AppState;
    use crate::tools::registry::{ToolAccess, ToolContext, ToolRegistry};

    fn test_state(conn: Connection, data_dir: &Path) -> Arc<AppState> {
        let http = crate::http_client();
        let llm = LlmGateway::with_transport(
            Arc::new(DirectHttpTransport::new(http.clone())),
            RetryConfig::no_retry(),
            2,
        );
        Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm: Arc::new(llm),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0-test".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn seed_learning_fixtures(conn: &Connection) -> (String, String, String, String, String) {
        let now = now_millis();
        let course = course_create(conn, "Linear Algebra", None).unwrap();
        let mat_id = "mat_la".to_string();
        let sec_id = "sec_la".to_string();
        let chunk_id = "ck_eigen_1".to_string();
        let prereq_kp_id = "kp_det".to_string();
        let kp_id = "kp_eigen".to_string();
        let q_id = "q_eigen_1".to_string();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'LA Notes.pdf', '/tmp/la.pdf', 'abc', 20, 'ready', ?3, ?3)",
            params![&mat_id, &course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
             VALUES (?1, ?2, 'Eigenvalues', 1, 1, 5, 10)",
            params![&sec_id, &mat_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
             VALUES (?1, ?2, ?3, 1, 7, 7, 'An eigenvalue satisfies A v = lambda v with nonzero eigenvector v, so det(A - lambda I) = 0.', 20)",
            params![&chunk_id, &mat_id, &sec_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Determinant', 'Scalar invariant detecting invertibility.', 2, 4, ?5, ?5)",
            params![&prereq_kp_id, &course.id, &mat_id, &sec_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, section_id, title, summary, difficulty, importance, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'Eigenvalues & Eigenvectors', 'Invariant directions scaled by lambda.', 3, 5, ?5, ?5)",
            params![&kp_id, &course.id, &mat_id, &sec_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_prereq (kp_id, prereq_kp_id, strength) VALUES (?1, ?2, 0.9)",
            params![&kp_id, &prereq_kp_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point_chunk (kp_id, chunk_id, relevance) VALUES (?1, ?2, 0.95)",
            params![&kp_id, &chunk_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question (id, course_id, material_id, section_id, source, kind, difficulty, stem, options_json, answer_key, explanation, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'ai', 'short_answer', 'intermediate', 'Find eigenvalues of [[2,0],[0,3]].', '[]', '2 and 3', 'Diagonal entries are eigenvalues.', ?5, ?5)",
            params![&q_id, &course.id, &mat_id, &sec_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO question_kp (question_id, kp_id, weight) VALUES (?1, ?2, 1.0)",
            params![&q_id, &kp_id],
        )
        .unwrap();

        (course.id, kp_id, prereq_kp_id, chunk_id, q_id)
    }

    #[tokio::test]
    async fn reserved_question_cannot_be_used_by_coach_tools() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("tools.db")).unwrap();
        let (course, kp, _, _, q) = seed_learning_fixtures(&conn);
        conn.execute(
            "INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,status,updated_at)
             VALUES('hidden','batch',?1,?2,?3,'reserved',1)",
            params![course, kp, q],
        ).unwrap();
        let state = test_state(conn, dir.path());
        let reg = ToolRegistry::with_learning_tools();
        for (scope, id, question) in [("kp", &kp, Some(&q)), ("question", &q, None)] {
            let ctx = ToolContext {
                state: state.clone(), scope_kind: scope.into(), scope_id: id.clone(),
                session_id: None, task_id: None, agent_id: "socratic-coach".into(),
            };
            for name in ["log_scaffolding_session", "queue_variant_drill"] {
                let args = json!({
                    "kp_id": kp, "question_id": question, "score": 0.5,
                    "focus_concept": "concept", "hints_used": 1
                });
                let result = reg.dispatch_allowed(
                    &[name.to_string()],
                    &ToolCall { id: "call".into(), name: name.into(), arguments_json: args.to_string() },
                    &ctx,
                ).await;
                assert_eq!(result.err().map(|e| e.code), Some("tool_access_denied"), "{scope} {name}");
            }
        }
        let conn = state.db.lock().unwrap();
        for table in ["learning_evidence", "mistake"] {
            let count: i64 = conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap();
            assert_eq!(count, 0);
        }
    }

    #[tokio::test]
    async fn reserved_question_cannot_be_reached_through_a_linked_mistake() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("tools.db")).unwrap();
        let (course, kp, _, _, q) = seed_learning_fixtures(&conn);
        conn.execute(
            "INSERT INTO rs_retest(id,batch_id,course_id,kp_id,question_id,status,updated_at)
             VALUES('hidden','batch',?1,?2,?3,'reserved',1)",
            params![course, kp, q],
        ).unwrap();
        conn.execute(
            "INSERT INTO mistake(id,course_id,kp_id,question_id,status,error_type,stem,created_at,updated_at)
             VALUES('wrong',?1,?2,?3,'open','concept_unclear','Hidden',1,1)",
            params![course, kp, q],
        ).unwrap();
        let ctx = ToolContext {
            state: test_state(conn, dir.path()), scope_kind: "kp".into(), scope_id: kp.clone(),
            session_id: None, task_id: None, agent_id: "socratic-coach".into(),
        };
        let reg = ToolRegistry::with_learning_tools();
        let name = "queue_variant_drill";
        for mid in [Some("wrong"), None] {
            let args = json!({"kp_id": kp, "mistake_id": mid, "focus_concept": "concept"});
            let result = reg.dispatch_allowed(
                &[name.to_string()],
                &ToolCall { id: "call".into(), name: name.into(), arguments_json: args.to_string() },
                &ctx,
            ).await;
            assert_eq!(result.err().map(|e| e.code), Some("tool_access_denied"));
        }
        let db = ctx.state.db.lock().unwrap();
        let unchanged: bool = db.query_row(
            "SELECT updated_at=1 FROM mistake WHERE id='wrong'", [], |r| r.get(0)
        ).unwrap();
        assert!(unchanged);
    }

    #[tokio::test]
    async fn learning_tools_read_ground_truth_and_update_mastery_end_to_end() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("test.db")).unwrap();
        let (course_id, kp_id, prereq_kp_id, chunk_id, q_id) = seed_learning_fixtures(&conn);
        let state = test_state(conn, dir.path());

        let reg = ToolRegistry::with_learning_tools();
        assert_eq!(reg.get("get_kp_mastery_and_prereqs").unwrap().access(), ToolAccess::ReadOnly);
        assert_eq!(reg.get("get_kp_ground_truth_chunks").unwrap().access(), ToolAccess::ReadOnly);
        assert_eq!(reg.get("log_scaffolding_session").unwrap().access(), ToolAccess::MutateState);
        assert_eq!(reg.get("record_teachback_evidence").unwrap().access(), ToolAccess::MutateState);

        let ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "kp".to_string(),
            scope_id: kp_id.clone(),
            session_id: None,
            task_id: None,
            agent_id: "feynman-examiner".to_string(),
        };

        // 1. Read mastery + prereqs
        let mastery_out = reg
            .dispatch_allowed(
                &["get_kp_mastery_and_prereqs".to_string()],
                &ToolCall {
                    id: "c1".into(),
                    name: "get_kp_mastery_and_prereqs".into(),
                    arguments_json: json!({ "kp_id": kp_id }).to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(mastery_out.content.contains("Determinant"));
        assert_eq!(
            mastery_out.structured.as_ref().unwrap()["prerequisites"][0]["kpId"],
            prereq_kp_id
        );

        // 2. Read ground truth chunks with exact [[cite:...|p.<page>]] locator
        let chunks_out = reg
            .dispatch_allowed(
                &["get_kp_ground_truth_chunks".to_string()],
                &ToolCall {
                    id: "c2".into(),
                    name: "get_kp_ground_truth_chunks".into(),
                    arguments_json: json!({ "kp_id": kp_id }).to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            chunks_out
                .content
                .contains(&format!("[[cite:{chunk_id}|p.7]]"))
        );

        // Baseline mastery before evidence
        let before_mastery = {
            let conn = state.db.lock().unwrap();
            compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp_id), now_millis())
                .unwrap()
                .get(&kp_id)
                .unwrap()
                .mastery_score
        };
        assert_eq!(before_mastery, 0.0);

        // 3. Log scaffolding session -> persists evidence & increases mastery
        let scaff_out = reg
            .dispatch_allowed(
                &["log_scaffolding_session".to_string()],
                &ToolCall {
                    id: "c3".into(),
                    name: "log_scaffolding_session".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "score": 0.9,
                        "hints_used": 2,
                        "breakpoint_step": "Forgot nonzero eigenvector requirement",
                        "invariant_rule": "det(A - lambda I) = 0 with v != 0"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!scaff_out.is_error);
        let after_scaff = {
            let conn = state.db.lock().unwrap();
            let evs = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
            assert_eq!(evs.len(), 1);
            assert_eq!(evs[0].hints_used, 2);
            compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp_id), now_millis())
                .unwrap()
                .get(&kp_id)
                .unwrap()
                .mastery_score
        };
        assert!(after_scaff > before_mastery);

        // 4. Record teachback evidence -> raises mastery further (teachback weight 1.2)
        // Also satisfy prereq mastery so gating does not cap at 0.75
        let _ = reg
            .dispatch_allowed(
                &["record_teachback_evidence".to_string()],
                &ToolCall {
                    id: "c4p".into(),
                    name: "record_teachback_evidence".into(),
                    arguments_json: json!({
                        "kp_id": prereq_kp_id,
                        "score": 0.95,
                        "confidence": 5
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();

        let tb_out = reg
            .dispatch_allowed(
                &["record_teachback_evidence".to_string()],
                &ToolCall {
                    id: "c4".into(),
                    name: "record_teachback_evidence".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "score": 0.95,
                        "confidence": 4,
                        "coverage_score": 0.9,
                        "accuracy_score": 0.95,
                        "boundary_score": 0.85,
                        "misconceptions": ["Initially omitted v != 0"]
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!tb_out.is_error);
        let after_tb = {
            let conn = state.db.lock().unwrap();
            compute_kp_mastery_for_ids(&conn, std::slice::from_ref(&kp_id), now_millis())
                .unwrap()
                .get(&kp_id)
                .unwrap()
                .mastery_score
        };
        assert!(
            after_tb > after_scaff,
            "expected teachback mastery ({after_tb}) > scaffolding-only mastery ({after_scaff})"
        );

        // 5. Create gap flashcards (capped at 5)
        let fc_out = reg
            .dispatch_allowed(
                &["create_gap_flashcards".to_string()],
                &ToolCall {
                    id: "c5".into(),
                    name: "create_gap_flashcards".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "cards": [
                            { "front": "Why must eigenvectors be nonzero?", "back": "Because A*0 = lambda*0 trivially holds for every scalar lambda." },
                            { "front": "Characteristic equation?", "back": "det(A - lambda I) = 0" },
                            { "front": "Card 3", "back": "Back 3" },
                            { "front": "Card 4", "back": "Back 4" },
                            { "front": "Card 5", "back": "Back 5" },
                            { "front": "Card 6 (should be capped)", "back": "Back 6" }
                        ]
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(fc_out.structured.as_ref().unwrap()["createdCount"], 5);
        assert_eq!(fc_out.structured.as_ref().unwrap()["skippedDueToCap"], 1);
        {
            let conn = state.db.lock().unwrap();
            let fcs = flashcards_list(&conn, Some(&course_id), None).unwrap();
            assert_eq!(fcs.len(), 5);
            let rcs = review_due_cards(&conn, Some(&course_id), None, Some(20), Some(true)).unwrap();
            assert_eq!(rcs.len(), 5);
        }

        // 6. Create mistake record & queue variant drill
        let mk_out = reg
            .dispatch_allowed(
                &["create_mistake_record".to_string()],
                &ToolCall {
                    id: "c6".into(),
                    name: "create_mistake_record".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "stem": "Zero vector as eigenvector?",
                        "diagnosis": "Treated zero vector as an eigenvector",
                        "flawed_rule": "Any v solving Av = lambda v is an eigenvector",
                        "invariant_rule": "Eigenvectors must be nonzero (v != 0)"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        let mistake_id = mk_out.structured.as_ref().unwrap()["mistakeId"]
            .as_str()
            .unwrap()
            .to_string();

        let drill_out = reg
            .dispatch_allowed(
                &["queue_variant_drill".to_string()],
                &ToolCall {
                    id: "c7".into(),
                    name: "queue_variant_drill".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "question_id": q_id,
                        "focus_concept": "Verify nonzero eigenvector constraint on triangular matrices"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        // Should attach to the existing open mistake for kp_id
        assert_eq!(
            drill_out.structured.as_ref().unwrap()["mistakeId"].as_str().unwrap(),
            mistake_id
        );
        assert_eq!(drill_out.structured.as_ref().unwrap()["created"], false);
        {
            let conn = state.db.lock().unwrap();
            let mv = mistake_get(&conn, &mistake_id).unwrap();
            assert_eq!(mv.status, "open");
            assert!(
                mv.notes
                    .as_deref()
                    .unwrap_or("")
                    .contains("[Variant Drill Queued]")
            );
        }

        // 7. RBAC blocks disallowed tool call
        let denied = reg
            .dispatch_allowed(
                &["get_kp_mastery_and_prereqs".to_string()],
                &ToolCall {
                    id: "c8".into(),
                    name: "create_gap_flashcards".into(),
                    arguments_json: json!({ "kp_id": kp_id, "cards": [{"front":"x","back":"y"}] })
                        .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(denied.code, "tool_access_denied");

        // 8. P0-12: Cross-course KP / mistake / courseId access is rejected with tool_access_denied
        let other_course_kp = "kp_other_course".to_string();
        let other_mistake_id = "mis_other_course".to_string();
        {
            let conn = state.db.lock().unwrap();
            let other_course = course_create(&conn, "Organic Chemistry", None).unwrap();
            let now = now_millis();
            conn.execute(
                "INSERT INTO knowledge_point (id, course_id, title, summary, difficulty, importance, tags_json, created_at, updated_at)
                 VALUES (?1, ?2, 'SN2 Reaction', 'Backside attack', 2, 3, '[]', ?3, ?3)",
                params![&other_course_kp, &other_course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO mistake (id, course_id, kp_id, status, error_type, stem, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'open', 'concept_unclear', 'Other course mistake', ?4, ?4)",
                params![&other_mistake_id, &other_course.id, &other_course_kp, now],
            )
            .unwrap();
        }
        let cross_kp_err = reg
            .dispatch_allowed(
                &["get_kp_mastery_and_prereqs".to_string()],
                &ToolCall {
                    id: "c9".into(),
                    name: "get_kp_mastery_and_prereqs".into(),
                    arguments_json: json!({ "kp_id": other_course_kp }).to_string(),
                },
                &ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(cross_kp_err.code, "tool_access_denied");

        let mistake_scoped_ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "mistake".to_string(),
            scope_id: mistake_id.clone(),
            session_id: None,
            task_id: None,
            agent_id: "misconception-diagnostician".to_string(),
        };
        let cross_mistake_err = reg
            .dispatch_allowed(
                &["update_mistake_root_cause".to_string()],
                &ToolCall {
                    id: "c10".into(),
                    name: "update_mistake_root_cause".into(),
                    arguments_json: json!({
                        "mistake_id": other_mistake_id,
                        "flawed_rule": "Cross-mistake tamper"
                    })
                    .to_string(),
                },
                &mistake_scoped_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(cross_mistake_err.code, "tool_access_denied");
    }

    #[tokio::test]
    async fn misconception_tools_enforce_deterministic_variant_pass_resolution_guard() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("guard.db")).unwrap();
        let (course_id, kp_id, _prereq_kp_id, _chunk_id, q_id) = seed_learning_fixtures(&conn);
        let now = now_millis();

        let mistake_open_id = "mis_target_1".to_string();
        let mistake_past_resolved_id = "mis_past_1".to_string();
        let variant_q_id = "q_variant_1".to_string();
        let orig_pass_attempt_id = "att_orig_pass".to_string();
        let var_fail_attempt_id = "att_var_fail".to_string();
        let var_pass_attempt_id = "att_var_pass".to_string();

        // Insert a historical resolved mistake and the current open mistake on the same KP
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, diagnosis, stem, flawed_rule, invariant_rule, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'resolved', 'concept_unclear', 'Past zero-vector confusion', 'Past stem', 'v=0 is an eigenvector', 'v must be nonzero', ?5, ?5)",
            params![&mistake_past_resolved_id, &course_id, &q_id, &kp_id, now - 10_000],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake (id, course_id, question_id, kp_id, status, error_type, stem, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 'open', 'knowledge_gap', 'Find eigenvalues of [[2,0],[0,3]].', ?5, ?5)",
            params![&mistake_open_id, &course_id, &q_id, &kp_id, now],
        )
        .unwrap();

        // Create a linked variant question via mistake_variant
        conn.execute(
            "INSERT INTO question (id, course_id, source, kind, difficulty, stem, options_json, answer_key, created_at, updated_at)
             VALUES (?1, ?2, 'variant', 'short_answer', 'intermediate', 'Variant: find eigenvalues of [[4,0],[0,5]].', '[]', '4 and 5', ?3, ?3)",
            params![&variant_q_id, &course_id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO mistake_variant (mistake_id, question_id, created_at) VALUES (?1, ?2, ?3)",
            params![&mistake_open_id, &variant_q_id, now],
        )
        .unwrap();

        // Attempts:
        // 1) Passing attempt on ORIGINAL question (NOT linked via mistake_variant)
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES (?1, ?2, '\"2 and 3\"', 1, 1.0, 1.0, ?3, ?3)",
            params![&orig_pass_attempt_id, &q_id, now],
        )
        .unwrap();
        // 2) Failing attempt on linked VARIANT question (score 0.4 < 0.6)
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES (?1, ?2, '\"0 and 5\"', 0, 0.4, 1.0, ?3, ?3)",
            params![&var_fail_attempt_id, &variant_q_id, now],
        )
        .unwrap();
        // 3) Passing subjective attempt on linked VARIANT question (score 0.75 / 1.0 >= 0.6)
        conn.execute(
            "INSERT INTO attempt (id, question_id, answer_json, is_correct, score, max_score, created_at, updated_at)
             VALUES (?1, ?2, '\"4 and 5\"', 0, 0.75, 1.0, ?3, ?3)",
            params![&var_pass_attempt_id, &variant_q_id, now],
        )
        .unwrap();

        let state = test_state(conn, dir.path());
        let reg = ToolRegistry::with_learning_tools();
        assert_eq!(
            reg.get("list_past_mistakes_for_kp").unwrap().access(),
            ToolAccess::ReadOnly
        );
        assert_eq!(
            reg.get("update_mistake_root_cause").unwrap().access(),
            ToolAccess::MutateState
        );
        assert_eq!(
            reg.get("resolve_mistake_guarded").unwrap().access(),
            ToolAccess::MutateState
        );

        let ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "mistake".to_string(),
            scope_id: mistake_open_id.clone(),
            session_id: None,
            task_id: None,
            agent_id: "misconception-diagnostician".to_string(),
        };
        let allowlist = vec![
            "list_past_mistakes_for_kp".to_string(),
            "update_mistake_root_cause".to_string(),
            "resolve_mistake_guarded".to_string(),
            "record_teachback_evidence".to_string(),
        ];

        // 1. list_past_mistakes_for_kp returns historical resolved & open mistakes
        let past = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "m1".into(),
                    name: "list_past_mistakes_for_kp".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "exclude_mistake_id": mistake_open_id
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!past.is_error);
        assert_eq!(past.structured.as_ref().unwrap()["totalReturned"], 1);
        assert!(past.content.contains("v=0 is an eigenvector"));

        // 2. update_mistake_root_cause updates columns without resolving status
        let upd = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "m2".into(),
                    name: "update_mistake_root_cause".into(),
                    arguments_json: json!({
                        "mistake_id": mistake_open_id,
                        "error_type": "concept_unclear",
                        "flawed_rule": "Zero vector satisfies Av=lambda v so 0 is always an eigenvector",
                        "invariant_rule": "Eigenvectors must be nonzero; eigenvalues solve det(A - lambda I) = 0",
                        "diagnosis": "Recurring confusion about trivial v=0 solution"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!upd.is_error);
        {
            let conn = state.db.lock().unwrap();
            let (st, et, fr, ir): (String, String, Option<String>, Option<String>) = conn
                .query_row(
                    "SELECT status, error_type, flawed_rule, invariant_rule FROM mistake WHERE id = ?1",
                    [&mistake_open_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
            assert_eq!(st, "open");
            assert_eq!(et, "concept_unclear");
            assert!(fr.unwrap().contains("Zero vector"));
            assert!(ir.unwrap().contains("det(A - lambda I) = 0"));
        }

        // 3. resolve_mistake_guarded PHYSICALLY BLOCKS unverified attempts:
        // (a) nonexistent attempt
        let bad_missing = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "g1".into(),
                    name: "resolve_mistake_guarded".into(),
                    arguments_json: json!({
                        "mistake_id": mistake_open_id,
                        "verified_by_attempt_id": "att_fake_999"
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(bad_missing.is_error);
        assert!(bad_missing.content.contains("variant_verification_required"));

        // (b) passing attempt on ORIGINAL (non-variant) question
        let bad_orig = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "g2".into(),
                    name: "resolve_mistake_guarded".into(),
                    arguments_json: json!({
                        "mistake_id": mistake_open_id,
                        "verified_by_attempt_id": orig_pass_attempt_id
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(bad_orig.is_error);
        assert!(bad_orig.content.contains("variant_verification_required"));

        // (c) failing attempt on linked mistake_variant question
        let bad_fail = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "g3".into(),
                    name: "resolve_mistake_guarded".into(),
                    arguments_json: json!({
                        "mistake_id": mistake_open_id,
                        "verified_by_attempt_id": var_fail_attempt_id
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(bad_fail.is_error);
        assert!(bad_fail.content.contains("variant_verification_required"));

        // Confirm mistake is STILL open after all 3 blocked attempts
        {
            let conn = state.db.lock().unwrap();
            let (st, ver): (String, Option<String>) = conn
                .query_row(
                    "SELECT status, verified_by_attempt_id FROM mistake WHERE id = ?1",
                    [&mistake_open_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(st, "open");
            assert!(ver.is_none());
        }

        // 4. resolve_mistake_guarded SUCCEEDS on a real passing linked mistake_variant attempt!
        let ok_res = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "g4".into(),
                    name: "resolve_mistake_guarded".into(),
                    arguments_json: json!({
                        "mistake_id": mistake_open_id,
                        "verified_by_attempt_id": var_pass_attempt_id
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!ok_res.is_error);
        assert_eq!(ok_res.structured.as_ref().unwrap()["verified"], true);
        assert_eq!(ok_res.structured.as_ref().unwrap()["status"], "resolved");
        {
            let conn = state.db.lock().unwrap();
            let (st, ver): (String, Option<String>) = conn
                .query_row(
                    "SELECT status, verified_by_attempt_id FROM mistake WHERE id = ?1",
                    [&mistake_open_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(st, "resolved");
            assert_eq!(ver.as_deref(), Some(var_pass_attempt_id.as_str()));
        }

        // 5. record_teachback_evidence supports source_kind = "transfer"
        let tr_out = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "t1".into(),
                    name: "record_teachback_evidence".into(),
                    arguments_json: json!({
                        "kp_id": kp_id,
                        "score": 0.92,
                        "source_kind": "transfer",
                        "transfer_score": 0.95
                    })
                    .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!tr_out.is_error);
        assert_eq!(tr_out.structured.as_ref().unwrap()["sourceKind"], "transfer");
        {
            let conn = state.db.lock().unwrap();
            let evs = list_learning_evidence_for_kp(&conn, &kp_id, None).unwrap();
            assert_eq!(evs.len(), 1);
            assert_eq!(evs[0].source_kind.as_str(), "transfer");
        }
    }

    #[tokio::test]
    async fn r2_03_log_scaffolding_session_resolves_material_kp_degrades_with_zero_kps_and_rejects_unscoped() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("r2_03_tools.db")).unwrap();
        let (course_id, kp_id, _prereq_kp_id, _chunk_id, _q_id) = seed_learning_fixtures(&conn);
        let now = now_millis();

        // Create a second course + material with 0 knowledge points
        let empty_course = course_create(&conn, "Empty Course", None).unwrap();
        let empty_mat_id = "mat_zero_kps".to_string();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES (?1, ?2, 'pdf', 'Empty Notes.pdf', '/tmp/empty.pdf', 'sha-empty', 5, 'ready', ?3, ?3)",
            params![&empty_mat_id, &empty_course.id, now],
        )
        .unwrap();

        let state = test_state(conn, dir.path());
        let reg = ToolRegistry::with_learning_tools();
        let allowlist = vec!["log_scaffolding_session".to_string()];

        // 1. Material-scoped context with empty kp_id and question_id -> resolves active linked kp_id from material
        let mat_ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "material".to_string(),
            scope_id: "mat_la".to_string(),
            session_id: None,
            task_id: None,
            agent_id: "socratic-coach".to_string(),
        };
        let resolved_out = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "r2_mat_1".into(),
                    name: "log_scaffolding_session".into(),
                    arguments_json: json!({
                        "score": 0.85,
                        "hints_used": 1,
                        "invariant_rule": "Av = lambda v with v != 0"
                    })
                    .to_string(),
                },
                &mat_ctx,
            )
            .await
            .unwrap();
        assert!(!resolved_out.is_error);
        let resolved_json = resolved_out.structured.unwrap();
        assert_eq!(resolved_json["logged"], true);
        assert_eq!(resolved_json["kpId"], kp_id);

        // 2. Valid material with 0 KPs -> returns non-error degraded JSON acknowledgment
        let empty_mat_ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "material".to_string(),
            scope_id: empty_mat_id.clone(),
            session_id: None,
            task_id: None,
            agent_id: "socratic-coach".to_string(),
        };
        let degraded_out = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "r2_mat_0kp".into(),
                    name: "log_scaffolding_session".into(),
                    arguments_json: json!({
                        "score": 0.8,
                        "hints_used": 2
                    })
                    .to_string(),
                },
                &empty_mat_ctx,
            )
            .await
            .unwrap();
        assert!(!degraded_out.is_error);
        let degraded_json = degraded_out.structured.unwrap();
        assert_eq!(degraded_json["logged"], false);
        assert_eq!(degraded_json["reason"], "no_knowledge_point_linked");
        assert_eq!(degraded_json["materialId"], empty_mat_id);
        assert_eq!(degraded_json["courseId"], empty_course.id);

        // 3. Global / unscoped without kp_id, question_id, or valid material/course -> AppError::invalid_input
        let global_ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "global".to_string(),
            scope_id: String::new(),
            session_id: None,
            task_id: None,
            agent_id: "socratic-coach".to_string(),
        };
        let err = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "r2_global_err".into(),
                    name: "log_scaffolding_session".into(),
                    arguments_json: json!({
                        "score": 0.7,
                        "hints_used": 1
                    })
                    .to_string(),
                },
                &global_ctx,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_input");

        // Verify valid course scope still resolves KP when material scope wasn't used
        let course_ctx = ToolContext {
            state: Arc::clone(&state),
            scope_kind: "course".to_string(),
            scope_id: course_id,
            session_id: None,
            task_id: None,
            agent_id: "socratic-coach".to_string(),
        };
        let course_out = reg
            .dispatch_allowed(
                &allowlist,
                &ToolCall {
                    id: "r2_course_ok".into(),
                    name: "log_scaffolding_session".into(),
                    arguments_json: json!({ "score": 0.9, "hints_used": 0 }).to_string(),
                },
                &course_ctx,
            )
            .await
            .unwrap();
        assert_eq!(course_out.structured.unwrap()["logged"], true);
    }

    #[test]
    fn with_learning_tools_cache_is_equivalent_and_clone_isolated() {
        use crate::error::AppResult;
        use crate::tools::registry::{AgentTool, ToolOutput};
        use serde_json::Value;

        let r1 = ToolRegistry::with_learning_tools();
        let mut r2 = ToolRegistry::with_learning_tools();
        assert_eq!(r1.len(), r2.len());
        assert_eq!(r1.registered_names(), r2.registered_names());

        // Clone-on-write mutation on r2 must not affect r1 or future with_learning_tools() calls
        struct ExtraDummyTool;
        #[async_trait::async_trait]
        impl AgentTool for ExtraDummyTool {
            fn name(&self) -> &'static str {
                "extra_dummy_learning_tool"
            }
            fn description(&self) -> &'static str {
                "dummy"
            }
            fn parameters_schema(&self) -> Value {
                json!({"type": "object"})
            }
            fn access(&self) -> ToolAccess {
                ToolAccess::ReadOnly
            }
            async fn execute(&self, _ctx: &ToolContext, _args: Value) -> AppResult<ToolOutput> {
                Ok(ToolOutput::text("ok"))
            }
        }

        r2.register(Arc::new(ExtraDummyTool));
        assert_eq!(r2.len(), r1.len() + 1);
        assert!(r2.get("extra_dummy_learning_tool").is_some());
        assert!(r1.get("extra_dummy_learning_tool").is_none());
        assert!(ToolRegistry::with_learning_tools().get("extra_dummy_learning_tool").is_none());
    }
}
