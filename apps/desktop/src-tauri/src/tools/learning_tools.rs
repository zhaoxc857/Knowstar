use std::collections::HashSet;
use std::sync::Arc;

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
use crate::research::RESEARCH_LIBRARY_COURSE_ID;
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
           AND visibility = 'internal'",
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
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (course_id, title, summary, _) = load_active_kp_meta(&conn, &kp_id)?;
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
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
            let (_, kp_title, kp_summary, _) = load_active_kp_meta(&conn, &kp_id)?;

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
                    "description": "Knowledge point ID for which scaffolding occurred."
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
            "required": ["kp_id", "score", "hints_used"]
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

        let (record, mastery_pct) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;

            let kp_id = match kp_id_opt {
                Some(kid) => kid,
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
                        linked.ok_or_else(|| {
                            AppError::invalid_input(
                                "log_scaffolding_session requires a valid 'kp_id'",
                            )
                        })?
                    } else {
                        return Err(AppError::invalid_input(
                            "log_scaffolding_session requires non-empty 'kp_id'",
                        ));
                    }
                }
            };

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
            (record, mastery_pct)
        };

        let structured = json!({
            "tool": "log_scaffolding_session",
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
        let mistake_id_arg =
            get_opt_str(&args, &["mistake_id", "mistakeId"]).map(ToOwned::to_owned);
        let flawed_rule = get_opt_str(&args, &["flawed_rule", "flawedRule"]).map(ToOwned::to_owned);
        let invariant_rule =
            get_opt_str(&args, &["invariant_rule", "invariantRule"]).map(ToOwned::to_owned);

        let (mistake_id, created, resolved_kp_id, resolved_question_id) = {
            let conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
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
            let record = record_learning_evidence(
                &conn,
                LearningEvidenceInput {
                    kp_id: kp_id.clone(),
                    source_kind: LearningEvidenceSource::Teachback,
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
            "score": record.score,
            "confidence": record.confidence,
            "updatedMasteryPct": mastery_pct,
            "updatedTier": mastery_tier,
        });
        Ok(ToolOutput::ok(
            format!(
                "Recorded teach-back evidence {} for KP {} (score={:.2}, updated mastery={}% [{}]).",
                record.id, record.kp_id, record.score, mastery_pct, mastery_tier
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
            if seen.insert("feynman-gap".to_string()) {
                tags.push("feynman-gap".to_string());
            }
            parsed_cards.push((front, back, tags));
        }

        let (created_ids, skipped_due_to_cap) = {
            let mut conn = ctx
                .state
                .db
                .lock()
                .map_err(|_| AppError::db("DB lock poisoned"))?;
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
            let (raw_course_id, _, _, _) = load_active_kp_meta(&conn, &kp_id)?;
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

impl ToolRegistry {
    pub fn with_learning_tools() -> Self {
        let mut reg = Self::with_core_tools();
        reg.register(Arc::new(GetKpMasteryAndPrereqsTool));
        reg.register(Arc::new(GetKpGroundTruthChunksTool));
        reg.register(Arc::new(LogScaffoldingSessionTool));
        reg.register(Arc::new(QueueVariantDrillTool));
        reg.register(Arc::new(RecordTeachbackEvidenceTool));
        reg.register(Arc::new(CreateGapFlashcardsTool));
        reg.register(Arc::new(CreateMistakeRecordTool));
        reg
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
        let http = reqwest::Client::new();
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
    }
}
