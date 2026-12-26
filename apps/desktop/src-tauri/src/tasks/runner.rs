mod study_history;

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::mistakes::mistake_get_scoped;
use crate::learning::preview::{PrereqContextSummary, build_prereq_context};
use study_history::StudyHistory;
use crate::research::{
    PaperNoteView, PaperTldrCard, PaperView, ReproChecklistItem,
    research_note_list, research_paper_get, research_paper_get_by_material,
};
use crate::settings;
use crate::skills::executor::{
    FlashcardsEnvelope, KnowledgePointsEnvelope, QuestionsEnvelope, ReduceInputs, ScopeContext,
    ScopeSectionItem, build_paper_map_items, execute_llm_step, execute_reduce_step,
    execute_render_step, execute_retrieve_step, execute_validate_step, execute_vision_step,
    persist_document_artifact_with_options, persist_flashcards_from_skill,
    persist_knowledge_points, persist_mistake_classification, persist_questions_from_skill,
    persist_questions_from_skill_returning_ids, plan_section_batches, resolve_ctx_ref,
    resolve_scope_context_with_options_and_papers,
};
use crate::skills::loader::{
    SkillDefinition, SkillStepDef, StepKind, extract_addon_ids_from_extra_params, get_skill_bundle,
    resolve_addon_skill_guidance,
};
use crate::skills::template::{
    build_jinja_env, eval_when, render_inline_template, resolve_detail_instructions,
    resolve_out_lang,
};
use crate::state::{AppState, WorkspaceLease};
use crate::tasks::estimator::estimate_skill_cost_with_addons_and_papers;
use crate::tasks::repo::{
    NewTaskStep, TaskStepRecord, approve_checkpoint_and_claim, checkpoint_step_awaiting_approval,
    checkpoint_step_completed, checkpoint_step_failed, checkpoint_step_running,
    checkpoint_step_skipped, claim_task_for_resume, create_task_with_steps,
    finalize_task_completed, finalize_task_failed, get_task_record, get_task_step_records,
    get_task_view, mark_task_cancelled_with_flag, reset_failed_steps_and_claim,
};
use crate::tasks::types::{
    RunSkillRequest, TaskEmitter, TaskEvent, TaskStatus, TaskStepStatus, TaskView,
};

const MAP_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTaskParams {
    pub request: RunSkillRequest,
    pub out_lang: String,
    pub detail: String,
    pub custom_prompt: Option<String>,
    pub title: String,
    // Older resumable tasks retain the original prompt and validation rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    practice_policy: Option<u8>,
    #[serde(default)]
    pub extra_params: serde_json::Value,
}

pub(crate) fn resolve_detail_param(def: &SkillDefinition, req: &RunSkillRequest) -> AppResult<String> {
    let raw = req
        .detail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            def.params
                .get("detail")
                .and_then(|p| p.default.as_ref())
                .and_then(|d| d.as_str())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "standard".to_string());

    if let Some(param_def) = def.params.get("detail")
        && !param_def.values.is_empty()
        && !param_def.values.iter().any(|v| v == &raw)
    {
        return Err(AppError::invalid_input(format!(
            "Invalid detail tier '{raw}' for skill '{}'",
            def.id
        )));
    }
    Ok(raw)
}

fn materialize_steps(
    conn: &rusqlite::Connection,
    def: &SkillDefinition,
    scope: &ScopeContext,
    detail: &str,
) -> AppResult<Vec<NewTaskStep>> {
    let mut out = Vec::new();
    let mut ord = 0i64;

    for step in &def.steps {
        if step.step_use == StepKind::Map {
            let over = step.over.as_deref().unwrap_or("sections");
            let items: Vec<ScopeSectionItem> = match over {
                "papers" => {
                    let paper_items = build_paper_map_items(conn, scope)?;
                    if paper_items.is_empty() {
                        return Err(AppError::invalid_input(
                            "No papers found in target scope for 'over: papers' map step",
                        ));
                    }
                    paper_items
                }
                "batches" => {
                    let max_tokens = step
                        .with
                        .get("max_batch_tokens")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(20_000) as usize;
                    plan_section_batches(&scope.sections, max_tokens)
                }
                _ => scope.sections.clone(),
            };
            let item_count = items.len();
            for (idx, item) in items.into_iter().enumerate() {
                for sub in &step.steps {
                    // For static `detail == 'deep'` checks in `brief`/`standard` we still materialize
                    // as pending so `eval_when` marks them skipped during execution cleanly.
                    let _ = detail;
                    let step_key = format!("{}:{}:{}", step.id, idx, sub.id);
                    let input_json = serde_json::to_string(&serde_json::json!({
                        "mapStepId": step.id,
                        "subStepId": sub.id,
                        "itemIndex": idx,
                        "itemCount": item_count,
                        "item": item,
                    }))?;
                    out.push(NewTaskStep {
                        id: Uuid::now_v7().to_string(),
                        step_key,
                        ord,
                        title: format!("{} ({}/{})", item.title, idx + 1, item_count),
                        step_kind: sub.step_use.as_str().to_string(),
                        input_json,
                    });
                    ord += 1;
                }
            }
        } else if step.step_use == StepKind::Parallel {
            let branch_count = step.steps.len();
            for (idx, branch) in step.steps.iter().enumerate() {
                let step_key = format!("{}:{}", step.id, branch.id);
                let input_json = serde_json::to_string(&serde_json::json!({
                    "parallelStepId": step.id,
                    "branchId": branch.id,
                    "branchIndex": idx,
                    "branchCount": branch_count,
                }))?;
                out.push(NewTaskStep {
                    id: Uuid::now_v7().to_string(),
                    step_key,
                    ord,
                    title: format!("{}: {}", step.id, branch.id),
                    step_kind: branch.step_use.as_str().to_string(),
                    input_json,
                });
                ord += 1;
            }
        } else {
            let input_json = serde_json::to_string(&serde_json::json!({
                "stepId": step.id,
            }))?;
            out.push(NewTaskStep {
                id: Uuid::now_v7().to_string(),
                step_key: step.id.clone(),
                ord,
                title: step.id.clone(),
                step_kind: step.step_use.as_str().to_string(),
                input_json,
            });
            ord += 1;
        }
    }

    Ok(out)
}

pub(crate) fn step_output_for_context(raw_output_json: &str) -> serde_json::Value {
    let val: serde_json::Value =
        serde_json::from_str(raw_output_json).unwrap_or_else(|_| serde_json::json!({}));
    if val.as_object().is_some_and(|m| m.len() == 1)
        && let Some(text) = val.get("text").and_then(|v| v.as_str())
    {
        serde_json::Value::String(text.to_string())
    } else {
        val
    }
}

fn extract_paper_ids_from_extra_params(extra: &serde_json::Value) -> Option<Vec<String>> {
    let arr = extra.get("paperIds")?.as_array()?;
    let ids: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if ids.is_empty() { None } else { Some(ids) }
}

fn truncate_context_str(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn format_paper_citation_label(p: &PaperView) -> String {
    let author_part = if let Some(first) = p.authors.first() {
        let surname = first
            .split(',')
            .next()
            .and_then(|part| part.split_whitespace().last())
            .unwrap_or(first.trim());
        match p.authors.len() {
            1 => surname.to_string(),
            2 => {
                let second = p.authors[1]
                    .split(',')
                    .next()
                    .and_then(|part| part.split_whitespace().last())
                    .unwrap_or(p.authors[1].trim());
                format!("{surname} & {second}")
            }
            _ => format!("{surname} et al."),
        }
    } else {
        truncate_context_str(&p.title, 40)
    };
    match p.year {
        Some(y) => format!("{author_part}, {y}"),
        None => author_part,
    }
}

fn format_tldr_summary(tldr_json: Option<&str>) -> Option<String> {
    let raw = tldr_json?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(card) = serde_json::from_str::<PaperTldrCard>(raw) {
        let mut parts = Vec::new();
        if !card.research_question.trim().is_empty() {
            parts.push(format!(
                "  - Research Question: {}",
                truncate_context_str(&card.research_question, 260)
            ));
        }
        if !card.core_hypothesis.trim().is_empty() {
            parts.push(format!(
                "  - Core Hypothesis: {}",
                truncate_context_str(&card.core_hypothesis, 260)
            ));
        }
        if !card.methodology.trim().is_empty() {
            parts.push(format!(
                "  - Methodology: {}",
                truncate_context_str(&card.methodology, 360)
            ));
        }
        if !card.datasets_and_baselines.is_empty() {
            parts.push(format!(
                "  - Datasets & Baselines: {}",
                truncate_context_str(&card.datasets_and_baselines.join("; "), 260)
            ));
        }
        if !card.key_findings.is_empty() {
            parts.push(format!(
                "  - Key Findings: {}",
                truncate_context_str(&card.key_findings.join("; "), 360)
            ));
        }
        if !card.novelty.is_empty() {
            parts.push(format!(
                "  - Novelty: {}",
                truncate_context_str(&card.novelty.join("; "), 260)
            ));
        }
        if !card.limitations.is_empty() {
            parts.push(format!(
                "  - Limitations: {}",
                truncate_context_str(&card.limitations.join("; "), 300)
            ));
        }
        if !card.code_and_data_links.is_empty() {
            parts.push(format!(
                "  - Code/Data: {}",
                truncate_context_str(&card.code_and_data_links.join(", "), 200)
            ));
        }
        if parts.is_empty() {
            return None;
        }
        return Some(format!("Saved Quick-Card (TL;DR):\n{}", parts.join("\n")));
    }
    Some(format!(
        "Saved Quick-Card (TL;DR): {}",
        truncate_context_str(raw, 600)
    ))
}

fn format_repro_checklist_summary(
    repro_json: Option<&str>,
    max_items: usize,
) -> Option<String> {
    let raw = repro_json?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(items) = serde_json::from_str::<Vec<ReproChecklistItem>>(raw)
        && !items.is_empty()
    {
        let present = items
            .iter()
            .filter(|i| i.checked || i.status.eq_ignore_ascii_case("present"))
            .count();
        let mut lines = vec![format!(
            "Saved Reproducibility Checklist ({present}/{} present):",
            items.len()
        )];
        for item in items.iter().take(max_items) {
            let status = if !item.status.trim().is_empty() {
                item.status.trim()
            } else if item.checked {
                "present"
            } else {
                "missing"
            };
            let cat = if item.category.trim().is_empty() {
                "General"
            } else {
                item.category.trim()
            };
            let cite = item
                .evidence_citation
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|c| format!(" {c}"))
                .unwrap_or_default();
            lines.push(format!(
                "  - [{status}] ({cat}) {}{cite}",
                truncate_context_str(&item.item, 180)
            ));
        }
        if items.len() > max_items {
            lines.push(format!("  - ... ({} more items)", items.len() - max_items));
        }
        return Some(lines.join("\n"));
    }
    Some(format!(
        "Saved Reproducibility Checklist: {}",
        truncate_context_str(raw, 600)
    ))
}

fn format_paper_notes_summary(notes: &[PaperNoteView], max_notes: usize) -> Option<String> {
    if notes.is_empty() {
        return None;
    }
    let mut lines = vec![format!("Saved Paper Notes ({}):", notes.len())];
    for note in notes.iter().take(max_notes) {
        let kind = note.note_kind.as_str();
        let quote_seg = note
            .quote_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|q| format!(" Quote: \"{}\" |", truncate_context_str(q, 160)))
            .unwrap_or_default();
        lines.push(format!(
            "  - [p.{} | {kind}]{quote_seg} Note: {}",
            note.page_number.max(1),
            truncate_context_str(&note.content_md, 320)
        ));
    }
    if notes.len() > max_notes {
        lines.push(format!("  - ... ({} more notes)", notes.len() - max_notes));
    }
    Some(lines.join("\n"))
}

fn format_single_paper_context_with_limits(
    p: &PaperView,
    notes: &[PaperNoteView],
    max_notes: usize,
    max_repro_items: usize,
) -> String {
    let mut lines = vec![format!("Title: {}", p.title)];
    if !p.authors.is_empty() {
        lines.push(format!("Authors: {}", p.authors.join(", ")));
    }
    if let Some(y) = p.year {
        lines.push(format!("Year: {y}"));
    }
    if let Some(ref v) = p.venue {
        lines.push(format!("Venue: {v}"));
    }
    if let Some(ref d) = p.doi {
        lines.push(format!("DOI: {d}"));
    }
    if let Some(ref a) = p.arxiv_id {
        lines.push(format!("arXiv: {a}"));
    }
    lines.push(format!(
        "PDF Indexed: {}",
        if p.material_id.is_some() {
            "yes"
        } else {
            "no (metadata-only)"
        }
    ));
    if let Some(ref ab) = p.abstract_text
        && !ab.trim().is_empty()
    {
        lines.push(format!("Abstract: {}", ab.trim()));
    }
    if let Some(tldr) = format_tldr_summary(p.tldr_json.as_deref()) {
        lines.push(tldr);
    }
    if let Some(repro) =
        format_repro_checklist_summary(p.repro_checklist_json.as_deref(), max_repro_items)
    {
        lines.push(repro);
    }
    if let Some(notes_block) = format_paper_notes_summary(notes, max_notes) {
        lines.push(notes_block);
    }
    lines.join("\n")
}

pub(crate) fn format_single_paper_context(p: &PaperView, notes: &[PaperNoteView]) -> String {
    format_single_paper_context_with_limits(p, notes, 12, 16)
}

pub(crate) fn format_multi_papers_context(papers: &[(PaperView, Vec<PaperNoteView>)]) -> String {
    let (max_notes, max_repro) = if papers.len() > 12 { (3, 6) } else { (6, 10) };
    papers
        .iter()
        .enumerate()
        .map(|(idx, (p, notes))| {
            format!(
                "[P{}]\n{}",
                idx + 1,
                format_single_paper_context_with_limits(p, notes, max_notes, max_repro)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}

fn extract_last_fenced_json(md: &str) -> Option<String> {
    let mut blocks = Vec::new();
    let mut rest = md;
    while let Some(pos) = rest.find("```") {
        let after = &rest[pos + 3..];
        let Some(nl) = after.find('\n') else {
            break;
        };
        let lang = after[..nl].trim().to_ascii_lowercase();
        let body_start = &after[nl + 1..];
        let Some(end_pos) = body_start.find("```") else {
            break;
        };
        let body = body_start[..end_pos].trim();
        if (lang == "json" || lang.is_empty()) && (body.starts_with('{') || body.starts_with('[')) {
            blocks.push(body.to_string());
        }
        rest = &body_start[end_pos + 3..];
    }
    blocks.pop()
}

fn parse_quick_card_from_md(md: &str, now: i64) -> Option<PaperTldrCard> {
    if let Some(json_str) = extract_last_fenced_json(md)
        && let Ok(mut card) = serde_json::from_str::<PaperTldrCard>(&json_str)
    {
        if card.generated_at == 0 {
            card.generated_at = now;
        }
        return Some(card);
    }

    // Fallback: parse Markdown `##` sections
    let mut sections: HashMap<String, String> = HashMap::new();
    let mut cur_heading = String::new();
    let mut cur_buf = Vec::new();
    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed.strip_prefix("## ") {
            if !cur_heading.is_empty() {
                sections.insert(cur_heading.clone(), cur_buf.join("\n").trim().to_string());
            }
            cur_heading = h.trim().to_lowercase();
            cur_buf.clear();
        } else if !cur_heading.is_empty() {
            cur_buf.push(line);
        }
    }
    if !cur_heading.is_empty() {
        sections.insert(cur_heading, cur_buf.join("\n").trim().to_string());
    }
    if sections.is_empty() {
        return None;
    }

    let get_sec = |keys: &[&str]| -> String {
        for (h, body) in &sections {
            if keys.iter().any(|k| h.contains(k)) {
                return body.clone();
            }
        }
        String::new()
    };
    let to_list = |body: String| -> Vec<String> {
        if body.trim().is_empty() {
            return Vec::new();
        }
        let bullets: Vec<String> = body
            .lines()
            .map(str::trim)
            .filter_map(|l| {
                l.strip_prefix("- ")
                    .or_else(|| l.strip_prefix("* "))
                    .map(str::trim)
            })
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        if bullets.is_empty() {
            vec![body]
        } else {
            bullets
        }
    };

    Some(PaperTldrCard {
        research_question: get_sec(&["research question", "研究问题"]),
        core_hypothesis: get_sec(&["core hypothesis", "核心假设"]),
        methodology: get_sec(&["methodology", "研究方法", "方法"]),
        datasets_and_baselines: to_list(get_sec(&["datasets", "baselines", "数据集", "基线"])),
        key_findings: to_list(get_sec(&["key findings", "findings", "核心结论", "主要发现"])),
        novelty: to_list(get_sec(&["novelty", "创新点"])),
        limitations: to_list(get_sec(&["limitations", "局限性"])),
        code_and_data_links: to_list(get_sec(&["code", "data links", "代码", "数据链接"])),
        generated_at: now,
    })
}

fn parse_repro_checklist_from_md(md: &str) -> Option<Vec<ReproChecklistItem>> {
    if let Some(json_str) = extract_last_fenced_json(md)
        && let Ok(mut items) = serde_json::from_str::<Vec<ReproChecklistItem>>(&json_str)
        && !items.is_empty()
    {
        for (idx, item) in items.iter_mut().enumerate() {
            if item.id.trim().is_empty() {
                item.id = format!("repro-{}", idx + 1);
            }
            if item.status.trim().is_empty() {
                item.status = if item.checked {
                    "present".to_string()
                } else {
                    "missing".to_string()
                };
            }
            if item.status == "present" {
                item.checked = true;
            }
        }
        return Some(items);
    }

    // Fallback: parse `- [x]` / `- [ ]` lines grouped by headings
    let mut category = "General".to_string();
    let mut items = Vec::new();
    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(h) = trimmed.strip_prefix("### ").or_else(|| trimmed.strip_prefix("## ")) {
            let clean = h.trim();
            if !clean.is_empty() {
                category = clean.to_string();
            }
            continue;
        }
        let (checked, text) = if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            (true, rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            (false, rest.trim())
        } else {
            continue;
        };
        if !text.is_empty() {
            items.push(ReproChecklistItem {
                id: format!("repro-{}", items.len() + 1),
                category: category.clone(),
                item: text.to_string(),
                status: if checked {
                    "present".to_string()
                } else {
                    "missing".to_string()
                },
                checked,
                evidence_citation: None,
            });
        }
    }
    if items.is_empty() { None } else { Some(items) }
}

fn create_and_prepare_task(
    state: &Arc<AppState>,
    req: &RunSkillRequest,
    mut extra_params: serde_json::Value,
) -> AppResult<(TaskView, CancellationToken, WorkspaceLease)> {
    let lease = state.begin_workspace_lease()?;
    let (task_view, cancel) = {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        let skill = get_skill_bundle(&conn, &req.skill_id)?;
        if !skill.definition.scope.iter().any(|s| s == &req.scope_kind) {
            return Err(AppError::invalid_input(format!(
                "Skill '{}' does not support scopeKind '{}'",
                skill.definition.id, req.scope_kind
            )));
        }

        let raw_addon_ids = extract_addon_ids_from_extra_params(&extra_params);
        let resolved_addons =
            resolve_addon_skill_guidance(&conn, Some(&skill.definition.id), &raw_addon_ids)?;
        if let Some(obj) = extra_params.as_object_mut() {
            if resolved_addons.skill_ids.is_empty() {
                obj.remove("addonSkillIds");
            } else {
                obj.insert(
                    "addonSkillIds".to_string(),
                    serde_json::json!(resolved_addons.skill_ids),
                );
            }
        }

        let app_settings = settings::get_settings(&conn)?;
        let out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
        let detail = resolve_detail_param(&skill.definition, req)?;
        let custom_prompt = req
            .custom_prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let paper_ids_param = extract_paper_ids_from_extra_params(&extra_params);
        let allow_empty_materials =
            matches!(skill.definition.stage.as_str(), "mistakes" | "review" | "research")
                && skill.definition.id != "ks.review.study-guide";
        let scope = resolve_scope_context_with_options_and_papers(
            &conn,
            &req.scope_kind,
            &req.scope_id,
            req.section_ids.as_deref(),
            allow_empty_materials,
            paper_ids_param.as_deref(),
        )?;

        let estimate = estimate_skill_cost_with_addons_and_papers(
            &conn,
            state.secrets.as_ref(),
            req,
            if resolved_addons.skill_ids.is_empty() {
                None
            } else {
                Some(resolved_addons.skill_ids.as_slice())
            },
            paper_ids_param.as_deref(),
        )?;
        let skill_display = skill
            .definition
            .name
            .get(&out_lang)
            .or_else(|| skill.definition.name.get("en-US"))
            .cloned()
            .unwrap_or_else(|| skill.definition.id.clone());
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("{} — {}", scope.default_title, skill_display));

        let persisted_params = PersistedTaskParams {
            request: req.clone(),
            practice_policy: (skill.definition.id == "ks.practice.generate").then_some(1),
            out_lang,
            detail: detail.clone(),
            custom_prompt,
            title: title.clone(),
            extra_params,
        };
        let params_json = serde_json::to_string(&persisted_params)?;
        let steps = materialize_steps(&conn, &skill.definition, &scope, &detail)?;
        let task_id = Uuid::now_v7().to_string();

        let view = create_task_with_steps(
            &mut conn,
            &task_id,
            "skill",
            Some(&skill.definition.id),
            &req.scope_kind,
            &req.scope_id,
            &title,
            &params_json,
            estimate.prompt_tokens as i64,
            estimate.completion_tokens as i64,
            estimate.estimated_cost_cny,
            &steps,
        )?;
        (view, CancellationToken::new())
    };

    {
        let mut tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::unknown("Tasks registry lock poisoned"))?;
        tasks.insert(task_view.id.clone(), cancel.clone());
    }

    Ok((task_view, cancel, lease))
}

pub(crate) fn register_resume_token(
    state: &Arc<AppState>,
    task_id: &str,
) -> AppResult<CancellationToken> {
    let mut tasks = state
        .tasks
        .lock()
        .map_err(|_| AppError::unknown("Tasks registry lock poisoned"))?;
    if tasks.contains_key(task_id) {
        return Err(AppError::task_invalid_state(format!(
            "Task '{task_id}' is already running"
        )));
    }
    let cancel = CancellationToken::new();
    tasks.insert(task_id.to_string(), cancel.clone());
    Ok(cancel)
}

fn register_resume_token_with_lease(
    state: &Arc<AppState>,
    task_id: &str,
) -> AppResult<(CancellationToken, WorkspaceLease)> {
    let lease = state.begin_workspace_lease()?;
    let cancel = register_resume_token(state, task_id)?;
    Ok((cancel, lease))
}

pub(crate) fn unregister_task_token(state: &Arc<AppState>, task_id: &str) {
    if let Ok(mut tasks) = state.tasks.lock() {
        tasks.remove(task_id);
    }
}

pub async fn start_skill_task_bg(
    state: Arc<AppState>,
    req: RunSkillRequest,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    start_skill_task_bg_with_params(state, req, serde_json::Value::Null, emit).await
}

pub async fn start_skill_task_bg_with_params(
    state: Arc<AppState>,
    req: RunSkillRequest,
    extra_params: serde_json::Value,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (task_view, cancel, lease) = create_and_prepare_task(&state, &req, extra_params)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    let task_id = task_view.id.clone();
    let state_bg = Arc::clone(&state);
    tokio::spawn(async move {
        let _ = execute_task_loop(&state_bg, &task_id, cancel, &lease, emit).await;
        unregister_task_token(&state_bg, &task_id);
        drop(lease);
    });

    Ok(task_view)
}

pub async fn run_skill_task_to_completion(
    state: Arc<AppState>,
    req: RunSkillRequest,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    run_skill_task_to_completion_with_params(state, req, serde_json::Value::Null, emit).await
}

pub async fn run_skill_task_to_completion_with_params(
    state: Arc<AppState>,
    req: RunSkillRequest,
    extra_params: serde_json::Value,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (task_view, cancel, lease) = create_and_prepare_task(&state, &req, extra_params)?;
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    let task_id = task_view.id.clone();
    let res = execute_task_loop(&state, &task_id, cancel, &lease, emit).await;
    unregister_task_token(&state, &task_id);
    drop(lease);
    res
}

fn ensure_task_skill_enabled(conn: &rusqlite::Connection, task_id: &str) -> AppResult<()> {
    let rec = get_task_record(conn, task_id)?;
    if rec.view.kind == "agent" {
        return Ok(());
    }
    if let Some(ref skill_id) = rec.view.skill_id {
        let _ = get_skill_bundle(conn, skill_id)?;
    }
    if let Ok(persisted) = serde_json::from_str::<PersistedTaskParams>(&rec.params_json) {
        let raw_addons = extract_addon_ids_from_extra_params(&persisted.extra_params);
        if !raw_addons.is_empty() {
            let _ =
                resolve_addon_skill_guidance(conn, rec.view.skill_id.as_deref(), &raw_addons)?;
        }
    }
    Ok(())
}

pub async fn resume_task_bg(
    state: Arc<AppState>,
    task_id: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(&state, &task_id)?;
    let claim_res = {
        let conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, &task_id)
            .and_then(|()| claim_task_for_resume(&conn, &task_id))
    };
    let task_view = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(&state, &task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    let state_bg = Arc::clone(&state);
    let tid = task_id.clone();
    tokio::spawn(async move {
        let _ = execute_task_loop(&state_bg, &tid, cancel, &lease, emit).await;
        unregister_task_token(&state_bg, &tid);
        drop(lease);
    });

    Ok(task_view)
}

pub async fn resume_task_to_completion(
    state: Arc<AppState>,
    task_id: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(&state, &task_id)?;
    let claim_res = {
        let conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, &task_id)
            .and_then(|()| claim_task_for_resume(&conn, &task_id))
    };
    let task_view = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(&state, &task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::Started { task: task_view });
    let res = execute_task_loop(&state, &task_id, cancel, &lease, emit).await;
    unregister_task_token(&state, &task_id);
    drop(lease);
    res
}

pub async fn retry_failed_task_bg(
    state: Arc<AppState>,
    task_id: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(&state, &task_id)?;
    let claim_res = {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, &task_id)
            .and_then(|()| reset_failed_steps_and_claim(&mut conn, &task_id))
    };
    let task_view = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(&state, &task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    let state_bg = Arc::clone(&state);
    let tid = task_id.clone();
    tokio::spawn(async move {
        let _ = execute_task_loop(&state_bg, &tid, cancel, &lease, emit).await;
        unregister_task_token(&state_bg, &tid);
        drop(lease);
    });

    Ok(task_view)
}

pub async fn retry_failed_task_to_completion(
    state: Arc<AppState>,
    task_id: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(&state, &task_id)?;
    let claim_res = {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, &task_id)
            .and_then(|()| reset_failed_steps_and_claim(&mut conn, &task_id))
    };
    let task_view = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(&state, &task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::Started { task: task_view });
    let res = execute_task_loop(&state, &task_id, cancel, &lease, emit).await;
    unregister_task_token(&state, &task_id);
    drop(lease);
    res
}

pub async fn task_approve_checkpoint(
    state: &Arc<AppState>,
    task_id: &str,
    decision_json: &str,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(state, task_id)?;
    let claim_res = {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, task_id)
            .and_then(|()| approve_checkpoint_and_claim(&mut conn, task_id, decision_json))
    };
    let (task_view, approved_step, done_cnt, total_cnt) = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(state, task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.to_string(),
        step_id: approved_step.view.id,
        step_key: approved_step.view.step_key,
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Started { task: task_view });

    let res = execute_task_loop(state, task_id, cancel, &lease, emit).await;
    unregister_task_token(state, task_id);
    drop(lease);
    res
}

pub async fn task_approve_checkpoint_bg(
    state: Arc<AppState>,
    task_id: String,
    decision_json: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    approve_checkpoint_bg(state, task_id, decision_json, None, emit).await
}

pub async fn approve_skill_checkpoint_bg(
    state: Arc<AppState>,
    task_id: String,
    step_id: String,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    approve_checkpoint_bg(state, task_id, r#"{"approved":true}"#.into(), Some(step_id), emit).await
}

async fn approve_checkpoint_bg(
    state: Arc<AppState>,
    task_id: String,
    decision_json: String,
    skill_step_id: Option<String>,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let (cancel, lease) = register_resume_token_with_lease(&state, &task_id)?;
    let claim_res = {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        ensure_task_skill_enabled(&conn, &task_id).and_then(|()| {
            // Match the step the user reviewed under the same lock as the claim.
            // Agent tasks have dedicated approval flows and decision schemas.
            if let Some(expected) = skill_step_id {
                let detail = super::repo::task_get(&conn, &task_id)?;
                if detail.task.kind != "skill"
                    || !detail.steps.iter().any(|s| {
                        s.id == expected
                            && s.step_kind == "checkpoint"
                            && s.status == TaskStepStatus::Paused
                            && s.checkpoint_payload_json.is_some()
                    })
                {
                    return Err(AppError::task_invalid_state("Skill checkpoint changed"));
                }
            }
            approve_checkpoint_and_claim(&mut conn, &task_id, &decision_json)
        })
    };
    let (task_view, approved_step, done_cnt, total_cnt) = match claim_res {
        Ok(v) => v,
        Err(e) => {
            unregister_task_token(&state, &task_id);
            return Err(e);
        }
    };

    emit(TaskEvent::StepCompleted {
        task_id: task_id.clone(),
        step_id: approved_step.view.id,
        step_key: approved_step.view.step_key,
        completed_steps: done_cnt,
        total_steps: total_cnt,
    });
    emit(TaskEvent::Started {
        task: task_view.clone(),
    });

    let state_bg = Arc::clone(&state);
    let tid = task_id.clone();
    tokio::spawn(async move {
        let _ = execute_task_loop(&state_bg, &tid, cancel, &lease, emit).await;
        unregister_task_token(&state_bg, &tid);
        drop(lease);
    });

    Ok(task_view)
}

fn render_checkpoint_payload_value(
    val: &serde_json::Value,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> serde_json::Value {
    match val {
        serde_json::Value::String(s) => {
            if let Some(resolved) = resolve_ctx_ref(s, ctx_val) {
                resolved
            } else if s.contains("{{") || s.contains("{%") {
                match render_inline_template(env, s, ctx_val) {
                    Ok(rendered) => serde_json::Value::String(rendered),
                    Err(_) => serde_json::Value::String(s.clone()),
                }
            } else {
                serde_json::Value::String(s.clone())
            }
        }
        serde_json::Value::Array(arr) => serde_json::Value::Array(
            arr.iter()
                .map(|item| render_checkpoint_payload_value(item, env, ctx_val))
                .collect(),
        ),
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), render_checkpoint_payload_value(v, env, ctx_val));
            }
            serde_json::Value::Object(out)
        }
        other => other.clone(),
    }
}

fn build_checkpoint_payload_json(
    step_def: &SkillStepDef,
    env: &minijinja::Environment<'_>,
    ctx_val: &serde_json::Value,
) -> AppResult<String> {
    let mut rendered = render_checkpoint_payload_value(&step_def.with, env, ctx_val);
    match &mut rendered {
        serde_json::Value::Object(map) => {
            map.entry("stepId".to_string())
                .or_insert_with(|| serde_json::Value::String(step_def.id.clone()));
        }
        serde_json::Value::Null => {
            rendered = serde_json::json!({ "stepId": step_def.id });
        }
        other => {
            let payload = other.clone();
            rendered = serde_json::json!({
                "stepId": step_def.id,
                "payload": payload,
            });
        }
    }
    Ok(serde_json::to_string(&rendered)?)
}

pub fn cancel_task(state: &Arc<AppState>, task_id: &str, emit: &TaskEmitter) -> AppResult<TaskView> {
    let token = {
        let mut tasks = state
            .tasks
            .lock()
            .map_err(|_| AppError::unknown("Tasks registry lock poisoned"))?;
        tasks.remove(task_id)
    };
    if let Some(cancel) = token {
        cancel.cancel();
    }

    let (view, transitioned) = {
        let mut conn = state.db_write()?;
        mark_task_cancelled_with_flag(&mut conn, task_id)?
    };
    if transitioned {
        emit(TaskEvent::Cancelled { task: view.clone() });
    }
    Ok(view)
}

struct StepExecArgs<'a> {
    task_id: &'a str,
    step_rec: &'a TaskStepRecord,
    step_def: &'a SkillStepDef,
    scope: &'a ScopeContext,
    item: Option<&'a ScopeSectionItem>,
    env: &'a minijinja::Environment<'a>,
    ctx_val: &'a serde_json::Value,
    cancel: &'a CancellationToken,
    emit: &'a TaskEmitter,
}

async fn execute_single_step_record(
    state: &Arc<AppState>,
    args: StepExecArgs<'_>,
) -> AppResult<Option<serde_json::Value>> {
    let StepExecArgs {
        task_id,
        step_rec,
        step_def,
        scope,
        item,
        env,
        ctx_val,
        cancel,
        emit,
    } = args;
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("Task cancelled"));
    }

    if step_rec.view.status == TaskStepStatus::Completed {
        let raw = step_rec.output_json.as_deref().unwrap_or("{}");
        return Ok(Some(step_output_for_context(raw)));
    }
    if step_rec.view.status == TaskStepStatus::Skipped {
        return Ok(None);
    }

    if let Some(ref when_expr) = step_def.when {
        let should_run = eval_when(env, when_expr, ctx_val)?;
        if !should_run {
            let mut conn = state.db_write()?;
            checkpoint_step_skipped(&mut conn, task_id, &step_rec.view.id)?;
            return Ok(None);
        }
    }

    let total_steps = {
        let conn = state.db_write()?;
        checkpoint_step_running(&conn, task_id, &step_rec.view.id)?;
        get_task_view(&conn, task_id)?
    };
    emit(TaskEvent::StepStarted {
        task_id: task_id.to_string(),
        step_id: step_rec.view.id.clone(),
        step_key: step_rec.view.step_key.clone(),
        title: step_rec.view.title.clone(),
        completed_steps: total_steps.completed_steps,
        total_steps: total_steps.total_steps,
    });

    let exec_result: AppResult<(serde_json::Value, u64, u64, f64)> = match step_def.step_use {
        StepKind::Retrieve => execute_retrieve_step(state, scope, step_def, item, env, ctx_val)
            .await
            .map(|out| (out, 0, 0, 0.0)),
        StepKind::Llm => execute_llm_step(
            state,
            task_id,
            &step_rec.view.id,
            step_def,
            env,
            ctx_val,
            cancel,
        )
        .await
        .map(|(out, usage, cost)| (out, usage.prompt_tokens, usage.completion_tokens, cost)),
        StepKind::Validate => {
            execute_validate_step(step_def, env, ctx_val).map(|out| (out, 0, 0, 0.0))
        }
        StepKind::Render => execute_render_step(step_def, env, ctx_val).map(|out| (out, 0, 0, 0.0)),
        StepKind::Vision => execute_vision_step(
            state,
            task_id,
            &step_rec.view.id,
            step_def,
            env,
            ctx_val,
            cancel,
        )
        .await
        .map(|(out, usage, cost)| (out, usage.prompt_tokens, usage.completion_tokens, cost)),
        StepKind::Map | StepKind::Reduce | StepKind::Parallel | StepKind::Checkpoint => {
            Err(AppError::skill_invalid(format!(
                "Unexpected nested step kind '{}' in single step runner",
                step_def.step_use.as_str()
            )))
        }
        StepKind::AgentLoop => {
            crate::tasks::agent_loop::execute_agent_loop_step(
                state,
                task_id,
                &step_rec.view.id,
                step_def,
                scope,
                env,
                ctx_val,
                cancel,
            )
            .await
        }
    };

    match exec_result {
        Ok((out_val, pt, ct, cost)) => {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Task cancelled"));
            }
            let out_json = serde_json::to_string(&out_val)?;
            let (done_cnt, total_cnt) = {
                let mut conn = state.db_write()?;
                checkpoint_step_completed(
                    &mut conn,
                    task_id,
                    &step_rec.view.id,
                    &out_json,
                    pt,
                    ct,
                    cost,
                )?
            };
            emit(TaskEvent::StepCompleted {
                task_id: task_id.to_string(),
                step_id: step_rec.view.id.clone(),
                step_key: step_rec.view.step_key.clone(),
                completed_steps: done_cnt,
                total_steps: total_cnt,
            });
            Ok(Some(step_output_for_context(&out_json)))
        }
        Err(err) => {
            if err.code != "cancelled" {
                if let Ok(mut conn) = state.db_write() {
                    let _ = checkpoint_step_failed(
                        &mut conn,
                        task_id,
                        &step_rec.view.id,
                        err.code,
                        &err.message,
                    );
                }
                emit(TaskEvent::StepFailed {
                    task_id: task_id.to_string(),
                    step_id: step_rec.view.id.clone(),
                    step_key: step_rec.view.step_key.clone(),
                    code: err.code.to_string(),
                    message: err.message.clone(),
                });
            }
            Err(err)
        }
    }
}

async fn execute_task_loop(
    state: &Arc<AppState>,
    task_id: &str,
    cancel: CancellationToken,
    lease: &WorkspaceLease,
    emit: TaskEmitter,
) -> AppResult<TaskView> {
    let generation = lease.generation();
    lease
        .scope(async {
            let run_res: AppResult<TaskView> = async {
                // Standalone agent workflow tasks (e.g. LiteratureScoutAgent HITL checkpoint resume)
                let is_agent_task = {
                    let conn = state.db_read()?;
                    let rec = get_task_record(&conn, task_id)?;
                    rec.view.kind == "agent"
                };
                if is_agent_task {
                    let step_recs = {
                        let conn = state.db_read()?;
                        get_task_step_records(&conn, task_id)?
                    };
                    let has_remaining = step_recs.iter().any(|s| {
                        !matches!(
                            s.view.status,
                            TaskStepStatus::Completed | TaskStepStatus::Skipped
                        )
                    });
                    if has_remaining {
                        return Err(AppError::task_invalid_state(format!(
                            "Agent task '{task_id}' still has unfinished non-checkpoint steps"
                        )));
                    }
                    let completed_view = {
                        let conn = state.db_write_in_generation(generation)?;
                        finalize_task_completed(&conn, task_id, None)?
                    };
                    return Ok(completed_view);
                }

                let (
                    task_rec,
                    step_recs,
                    skill_bundle,
                    persisted,
                    scope,
                    prereq_ctx,
                    map_history,
                    extra_ctx,
                    resolved_addon_ids,
                ) = {
                    let conn = state.db_read()?;
                    let task_rec = get_task_record(&conn, task_id)?;
            let step_recs = get_task_step_records(&conn, task_id)?;
            let skill_slug = task_rec
                .view
                .skill_id
                .clone()
                .ok_or_else(|| AppError::skill_invalid("Task missing skill_id"))?;
            let skill_bundle = get_skill_bundle(&conn, &skill_slug)?;
            let persisted: PersistedTaskParams = serde_json::from_str(&task_rec.params_json)?;
            let paper_ids_param = extract_paper_ids_from_extra_params(&persisted.extra_params);
            let allow_empty_materials = matches!(
                skill_bundle.definition.stage.as_str(),
                "mistakes" | "review" | "research"
            ) && skill_bundle.definition.id != "ks.review.study-guide";
            let scope = resolve_scope_context_with_options_and_papers(
                &conn,
                &persisted.request.scope_kind,
                &persisted.request.scope_id,
                persisted.request.section_ids.as_deref(),
                allow_empty_materials,
                paper_ids_param.as_deref(),
            )?;
            let mut extra_map = serde_json::Map::new();
            extra_map.insert(
                "skillId".to_string(),
                serde_json::Value::String(skill_bundle.definition.id.clone()),
            );
            extra_map.insert(
                "skillStage".to_string(),
                serde_json::Value::String(skill_bundle.definition.stage.clone()),
            );
            let raw_addon_ids = extract_addon_ids_from_extra_params(&persisted.extra_params);
            let resolved_addons = resolve_addon_skill_guidance(
                &conn,
                Some(&skill_bundle.definition.id),
                &raw_addon_ids,
            )?;
            let resolved_addon_ids = resolved_addons.skill_ids.clone();
            if !resolved_addons.skill_ids.is_empty() {
                extra_map.insert(
                    "addonSkills".to_string(),
                    serde_json::json!(resolved_addons.skill_ids),
                );
                extra_map.insert(
                    "addonSkillIds".to_string(),
                    serde_json::json!(resolved_addons.skill_ids),
                );
                if !resolved_addons.guidance.is_empty() {
                    extra_map.insert(
                        "addonGuidance".to_string(),
                        serde_json::Value::String(resolved_addons.guidance),
                    );
                }
            }
            let mistake_id_opt = if persisted.request.scope_kind == "mistake" {
                Some(persisted.request.scope_id.clone())
            } else {
                persisted
                    .extra_params
                    .get("mistakeId")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| {
                        persisted
                            .custom_prompt
                            .as_deref()
                            .and_then(|cp| cp.strip_prefix("mistake_id:"))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                    })
            };

            if let Some(ref mid) = mistake_id_opt
                && let Ok(mv) = mistake_get_scoped(&conn, mid, scope.material_id.as_deref())
            {
                let user_answer: Option<String> = mv.attempt_id.as_deref().and_then(|aid| {
                    conn.query_row(
                        "SELECT answer_json FROM attempt WHERE id = ?1 AND deleted_at IS NULL",
                        [aid],
                        |r| r.get::<_, String>(0),
                    )
                    .ok()
                });
                let mut m_val = serde_json::to_value(&mv).unwrap_or_default();
                if let Some(obj) = m_val.as_object_mut() {
                    obj.insert(
                        "userAnswer".to_string(),
                        user_answer.map(serde_json::Value::String).unwrap_or(serde_json::Value::Null),
                    );
                }
                extra_map.insert("mistake".to_string(), m_val);
                extra_map.insert(
                    "resolvedMistakeId".to_string(),
                    serde_json::Value::String(mid.clone()),
                );
            }

            let mut map_history = None;
            let mut prereq_ctx = PrereqContextSummary {
                knowledge_points: Vec::new(),
                prereq_summary: String::new(),
            };
            if matches!(
                skill_bundle.definition.stage.as_str(),
                "learn" | "practice" | "review" | "mistakes"
            ) {
                let history = StudyHistory::load(&conn, &scope, &persisted)?;
                prereq_ctx = history.attach(&conn, &mut extra_map, None)?;
                if skill_bundle.definition.id == "ks.practice.generate"
                    && persisted.practice_policy == Some(1)
                {
                    crate::learning::practice::apply_practice_plan(
                        &conn,
                        &persisted.request,
                        &persisted.extra_params,
                        &persisted.out_lang,
                        history.practice_recommendation(),
                        &mut extra_map,
                    )?;
                }
                if history.needs_unit_filter(&scope)
                    && skill_bundle.definition.steps.iter().any(|s| s.step_use == StepKind::Map)
                {
                    map_history = Some(history);
                }
            } else if let Ok(ctx) = build_prereq_context(&conn, &scope) {
                prereq_ctx = ctx;
            }

            if skill_bundle.definition.stage == "research"
                || matches!(
                    persisted.request.scope_kind.as_str(),
                    "paper" | "research_project"
                )
            {
                let explicit_paper_id = persisted
                    .extra_params
                    .get("paperId")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);

                let resolved_single_paper_id = if persisted.request.scope_kind == "paper" {
                    Some(persisted.request.scope_id.clone())
                } else if let Some(pid) = explicit_paper_id {
                    Some(pid)
                } else if let Some(ref mid) = scope.material_id {
                    research_paper_get_by_material(&conn, mid)
                        .ok()
                        .flatten()
                        .map(|p| p.id)
                } else {
                    None
                };

                if let Some(ref pid) = resolved_single_paper_id
                    && let Ok(paper) = research_paper_get(&conn, pid)
                {
                    let notes = research_note_list(&conn, &paper.id, None).unwrap_or_default();
                    extra_map.insert(
                        "resolvedPaperId".to_string(),
                        serde_json::Value::String(paper.id.clone()),
                    );
                    extra_map.insert(
                        "paperContext".to_string(),
                        serde_json::Value::String(format_single_paper_context(&paper, &notes)),
                    );
                    extra_map.insert(
                        "paperNotes".to_string(),
                        serde_json::to_value(&notes).unwrap_or_default(),
                    );
                }

                if persisted.request.scope_kind == "research_project" {
                    let mut proj_papers: Vec<(PaperView, Vec<PaperNoteView>)> = Vec::new();
                    for pid in &scope.paper_ids {
                        if let Ok(p) = research_paper_get(&conn, pid) {
                            let notes = research_note_list(&conn, &p.id, None).unwrap_or_default();
                            proj_papers.push((p, notes));
                        }
                    }
                    extra_map.insert(
                        "paperCount".to_string(),
                        serde_json::Value::from(proj_papers.len()),
                    );
                    extra_map.insert(
                        "papersContext".to_string(),
                        serde_json::Value::String(format_multi_papers_context(&proj_papers)),
                    );
                }
            }

            (
                task_rec,
                step_recs,
                skill_bundle,
                persisted,
                scope,
                prereq_ctx,
                map_history,
                extra_map,
                resolved_addon_ids,
            )
        };

        let _ = task_rec;
        let env = Arc::new(build_jinja_env(&skill_bundle.templates)?);
        let step_by_key: HashMap<String, TaskStepRecord> = step_recs
            .into_iter()
            .map(|r| (r.view.step_key.clone(), r))
            .collect();

        let default_difficulty = match persisted.detail.as_str() {
            "basic" | "intermediate" | "challenge" => persisted.detail.as_str(),
            "deep" => "challenge",
            "brief" => "basic",
            _ => "intermediate",
        };
        let detail_instructions =
            resolve_detail_instructions(&persisted.detail, &persisted.out_lang);
        let mut root_ctx = serde_json::json!({
            "scope": persisted.request.scope_kind,
            "scopeId": persisted.request.scope_id,
            "out_lang": persisted.out_lang,
            "detail": persisted.detail,
            "detail_instructions": detail_instructions,
            "custom_prompt": persisted.custom_prompt,
            "knowledgePoints": prereq_ctx.knowledge_points,
            "prereqSummary": prereq_ctx.prereq_summary,
            "difficulty": default_difficulty,
            "count": 5,
            "questionTypes": [],
            "kpIds": [],
            "step_outputs": {},
        });
        if let Some(extra_obj) = persisted.extra_params.as_object()
            && let Some(root_obj) = root_ctx.as_object_mut()
        {
            for (k, v) in extra_obj {
                // Only the scoped practice policy may opt in to stricter repair.
                if k != "adaptivePracticeTargets" {
                    root_obj.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(root_obj) = root_ctx.as_object_mut() {
            for (k, v) in &extra_ctx {
                root_obj.insert(k.clone(), v.clone());
            }
        }

        let mut map_results: HashMap<String, Vec<serde_json::Value>> = HashMap::new();

        for step_def in &skill_bundle.definition.steps {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("Task cancelled"));
            }

            if let Some(ref when_expr) = step_def.when
                && !eval_when(&env, when_expr, &root_ctx)?
            {
                if step_def.step_use == StepKind::Map {
                    let prefix = format!("{}:", step_def.id);
                    let mut to_skip: Vec<&TaskStepRecord> = step_by_key
                        .iter()
                        .filter(|(k, rec)| {
                            k.strip_prefix(&prefix)
                                .and_then(|rest| rest.split_once(':'))
                                .is_some_and(|(idx_str, _)| idx_str.parse::<usize>().is_ok())
                                && rec.view.status != TaskStepStatus::Completed
                                && rec.view.status != TaskStepStatus::Skipped
                        })
                        .map(|(_, rec)| rec)
                        .collect();
                    to_skip.sort_by_key(|rec| rec.view.ord);
                    if !to_skip.is_empty() {
                        let mut conn = state.db_write_in_generation(generation)?;
                        for rec in to_skip {
                            checkpoint_step_skipped(&mut conn, task_id, &rec.view.id)?;
                        }
                    }
                } else if step_def.step_use == StepKind::Parallel {
                    let mut to_skip: Vec<&TaskStepRecord> = step_def
                        .steps
                        .iter()
                        .filter_map(|branch| {
                            let key = format!("{}:{}", step_def.id, branch.id);
                            step_by_key.get(&key)
                        })
                        .filter(|rec| {
                            rec.view.status != TaskStepStatus::Completed
                                && rec.view.status != TaskStepStatus::Skipped
                        })
                        .collect();
                    to_skip.sort_by_key(|rec| rec.view.ord);
                    if !to_skip.is_empty() {
                        let mut conn = state.db_write_in_generation(generation)?;
                        for rec in to_skip {
                            checkpoint_step_skipped(&mut conn, task_id, &rec.view.id)?;
                        }
                    }
                } else if let Some(rec) = step_by_key.get(&step_def.id)
                    && rec.view.status != TaskStepStatus::Completed
                    && rec.view.status != TaskStepStatus::Skipped
                {
                    let mut conn = state.db_write_in_generation(generation)?;
                    checkpoint_step_skipped(&mut conn, task_id, &rec.view.id)?;
                }
                continue;
            }

            match step_def.step_use {
                StepKind::Map => {
                    // Collect all items belonging to this map step from materialized `step_by_key`
                    // grouped by `itemIndex`, preserving `0..itemCount` canonical order.
                    let prefix = format!("{}:", step_def.id);
                    let mut by_idx: HashMap<usize, (ScopeSectionItem, HashMap<String, TaskStepRecord>)> =
                        HashMap::new();

                    for (key, rec) in &step_by_key {
                        if let Some(rest) = key.strip_prefix(&prefix)
                            && let Some((idx_str, sub_id)) = rest.split_once(':')
                            && let Ok(idx) = idx_str.parse::<usize>()
                        {
                            let input_val: serde_json::Value =
                                serde_json::from_str(&rec.input_json)?;
                            let item: ScopeSectionItem = serde_json::from_value(
                                input_val.get("item").cloned().unwrap_or_default(),
                            )?;
                            by_idx
                                .entry(idx)
                                .or_insert_with(|| (item, HashMap::new()))
                                .1
                                .insert(sub_id.to_string(), rec.clone());
                        }
                    }

                    let mut sorted_items: Vec<(usize, ScopeSectionItem, HashMap<String, TaskStepRecord>)> =
                        by_idx
                            .into_iter()
                            .map(|(idx, (item, subs))| (idx, item, subs))
                            .collect();
                    sorted_items.sort_by_key(|(idx, _, _)| *idx);

                    let history = map_history.as_ref().filter(|_| step_def.over.as_deref() != Some("papers"));
                    let mut base_ctx = root_ctx.clone();
                    if history.is_some()
                        && let Some(obj) = base_ctx.as_object_mut()
                    {
                        // Do not clone the entire course history for each concurrent batch.
                        for key in ["masterySummary", "openMistakes", "knowledgePoints", "prereqSummary"] {
                            obj.remove(key);
                        }
                    }
                    let base_ctx_arc = Arc::new(base_ctx);
                    let scope_arc = Arc::new(scope.clone());
                    let sub_defs = Arc::new(step_def.steps.clone());
                    let map_cancel = cancel.child_token();

                    let item_outcomes: Vec<(usize, AppResult<serde_json::Value>)> =
                        stream::iter(sorted_items)
                            .map(|(idx, item, subs)| {
                                let state = Arc::clone(state);
                                let env = Arc::clone(&env);
                                let base_ctx = Arc::clone(&base_ctx_arc);
                                let scope_ref = Arc::clone(&scope_arc);
                                let sub_defs = Arc::clone(&sub_defs);
                                let branch_cancel = map_cancel.clone();
                                let emit = Arc::clone(&emit);
                                let tid = task_id.to_string();

                                async move {
                                    if branch_cancel.is_cancelled() {
                                        return (idx, Err(AppError::cancelled("Task cancelled")));
                                    }
                                    let mut item_ctx = (*base_ctx).clone();
                                    if let Some(obj) = item_ctx.as_object_mut() {
                                        if let Some(history) = history {
                                            let local = state.db_read().and_then(|conn| {
                                                history.attach(&conn, obj, Some(&item))
                                            });
                                            let prereqs = match local {
                                                Ok(ctx) => ctx,
                                                Err(e) => return (idx, Err(e)),
                                            };
                                            obj.insert("knowledgePoints".into(), serde_json::json!(prereqs.knowledge_points));
                                            obj.insert("prereqSummary".into(), serde_json::Value::String(prereqs.prereq_summary));
                                        }
                                        obj.insert(
                                            "item".to_string(),
                                            serde_json::to_value(&item).unwrap_or_default(),
                                        );
                                        obj.insert(
                                            "itemIndex".to_string(),
                                            serde_json::Value::from(idx),
                                        );
                                    }

                                    // For `over: "papers"`, inject this paper's metadata, TLDR,
                                    // reproducibility checklist, and saved paper notes.
                                    if let Some(ref pid) = item.paper_id {
                                        let loaded = {
                                            let conn = state.db_read();
                                            match conn {
                                                Ok(guard) => research_paper_get(&guard, pid).map(|p| {
                                                    let notes = research_note_list(&guard, &p.id, None)
                                                        .unwrap_or_default();
                                                    (p, notes)
                                                }),
                                                Err(e) => Err(e),
                                            }
                                        };
                                        match loaded {
                                            Ok((paper, notes)) => {
                                                let paper_ctx_str =
                                                    format_single_paper_context(&paper, &notes);
                                                let cite_label =
                                                    format_paper_citation_label(&paper);
                                                let tldr_val = paper
                                                    .tldr_json
                                                    .as_deref()
                                                    .and_then(|s| {
                                                        serde_json::from_str::<PaperTldrCard>(s).ok()
                                                    })
                                                    .and_then(|c| serde_json::to_value(c).ok())
                                                    .unwrap_or(serde_json::Value::Null);
                                                let repro_val = paper
                                                    .repro_checklist_json
                                                    .as_deref()
                                                    .and_then(|s| {
                                                        serde_json::from_str::<
                                                            Vec<ReproChecklistItem>,
                                                        >(s)
                                                        .ok()
                                                    })
                                                    .and_then(|c| serde_json::to_value(c).ok())
                                                    .unwrap_or(serde_json::Value::Null);
                                                if let Some(obj) = item_ctx.as_object_mut() {
                                                    obj.insert(
                                                        "paper".to_string(),
                                                        serde_json::to_value(&paper)
                                                            .unwrap_or_default(),
                                                    );
                                                    obj.insert(
                                                        "paperId".to_string(),
                                                        serde_json::Value::String(paper.id.clone()),
                                                    );
                                                    obj.insert(
                                                        "paperIndex".to_string(),
                                                        serde_json::Value::from(idx + 1),
                                                    );
                                                    obj.insert(
                                                        "paperCitationLabel".to_string(),
                                                        serde_json::Value::String(cite_label),
                                                    );
                                                    obj.insert(
                                                        "paperHasPdf".to_string(),
                                                        serde_json::Value::Bool(
                                                            !item.material_id.trim().is_empty(),
                                                        ),
                                                    );
                                                    obj.insert(
                                                        "paperContext".to_string(),
                                                        serde_json::Value::String(paper_ctx_str),
                                                    );
                                                    obj.insert(
                                                        "paperNotes".to_string(),
                                                        serde_json::to_value(&notes)
                                                            .unwrap_or_default(),
                                                    );
                                                    obj.insert("paperTldr".to_string(), tldr_val);
                                                    obj.insert(
                                                        "paperReproChecklist".to_string(),
                                                        repro_val,
                                                    );
                                                }
                                            }
                                            Err(e) => {
                                                branch_cancel.cancel();
                                                return (idx, Err(e));
                                            }
                                        }
                                    }

                                    let mut last_output: Option<serde_json::Value> = None;
                                    for sub_def in sub_defs.iter() {
                                        let Some(sub_rec) = subs.get(&sub_def.id) else {
                                            branch_cancel.cancel();
                                            return (
                                                idx,
                                                Err(AppError::db(format!(
                                                    "Missing materialized task_step for {}:{}:{}",
                                                    tid, idx, sub_def.id
                                                ))),
                                            );
                                        };
                                        match execute_single_step_record(
                                            &state,
                                            StepExecArgs {
                                                task_id: &tid,
                                                step_rec: sub_rec,
                                                step_def: sub_def,
                                                scope: &scope_ref,
                                                item: Some(&item),
                                                env: &env,
                                                ctx_val: &item_ctx,
                                                cancel: &branch_cancel,
                                                emit: &emit,
                                            },
                                        )
                                        .await
                                        {
                                            Ok(Some(val)) => {
                                                last_output = Some(val.clone());
                                                if let Some(obj) = item_ctx.as_object_mut() {
                                                    obj.insert(
                                                        sub_def.id.clone(),
                                                        serde_json::json!({ "output": val }),
                                                    );
                                                }
                                            }
                                            Ok(None) => {}
                                            Err(e) => {
                                                if matches!(
                                                    e.code,
                                                    "auth" | "provider_not_configured" | "cancelled"
                                                ) {
                                                    branch_cancel.cancel();
                                                }
                                                return (idx, Err(e));
                                            }
                                        }
                                    }

                                    (
                                        idx,
                                        Ok(serde_json::json!({
                                            "itemIndex": idx,
                                            "itemTitle": item.title,
                                            "paperId": item.paper_id,
                                            "output": last_output.unwrap_or(serde_json::Value::Null),
                                        })),
                                    )
                                }
                            })
                            .buffer_unordered(MAP_CONCURRENCY)
                            .collect()
                            .await;

                    if cancel.is_cancelled() {
                        return Err(AppError::cancelled("Task cancelled"));
                    }

                    let mut sorted_outcomes = item_outcomes;
                    sorted_outcomes.sort_by_key(|(idx, _)| *idx);

                    let mut first_non_cancel_err: Option<AppError> = None;
                    let mut fallback_err: Option<AppError> = None;
                    let mut collected = Vec::with_capacity(sorted_outcomes.len());
                    for (_idx, res) in sorted_outcomes {
                        match res {
                            Ok(v) => collected.push(v),
                            Err(e) => {
                                if e.code != "cancelled" && first_non_cancel_err.is_none() {
                                    first_non_cancel_err = Some(e);
                                } else if fallback_err.is_none() {
                                    fallback_err = Some(e);
                                }
                            }
                        }
                    }
                    if let Some(e) = first_non_cancel_err.or(fallback_err) {
                        return Err(e);
                    }
                    let formatted_map_text = collected
                        .iter()
                        .enumerate()
                        .filter_map(|(i, entry)| {
                            let title = entry
                                .get("itemTitle")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Item");
                            let body = match entry.get("output").unwrap_or(entry) {
                                serde_json::Value::String(s) => s.trim().to_string(),
                                serde_json::Value::Null => String::new(),
                                other => serde_json::to_string_pretty(other).unwrap_or_default(),
                            };
                            if body.is_empty() {
                                None
                            } else {
                                Some(format!("### [P{}] {title}\n{body}", i + 1))
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n---\n\n");
                    if let Some(obj) = root_ctx.as_object_mut() {
                        obj.insert(
                            step_def.id.clone(),
                            serde_json::json!({
                                "output": collected,
                                "text": formatted_map_text,
                            }),
                        );
                        if let Some(step_outputs) =
                            obj.get_mut("step_outputs").and_then(|v| v.as_object_mut())
                        {
                            step_outputs.insert(
                                step_def.id.clone(),
                                serde_json::Value::Array(collected.clone()),
                            );
                        }
                    }
                    map_results.insert(step_def.id.clone(), collected);
                }
                StepKind::Parallel => {
                    let concurrency = step_def
                        .with
                        .get("max_concurrency")
                        .and_then(|v| v.as_u64())
                        .map(|n| (n as usize).clamp(1, 8))
                        .unwrap_or(MAP_CONCURRENCY);

                    let mut branches: Vec<(usize, SkillStepDef, TaskStepRecord)> =
                        Vec::with_capacity(step_def.steps.len());
                    for (idx, branch_def) in step_def.steps.iter().enumerate() {
                        let key = format!("{}:{}", step_def.id, branch_def.id);
                        let rec = step_by_key.get(&key).cloned().ok_or_else(|| {
                            AppError::db(format!(
                                "Missing materialized parallel branch task_step '{key}'"
                            ))
                        })?;
                        branches.push((idx, branch_def.clone(), rec));
                    }

                    let base_ctx_arc = Arc::new(root_ctx.clone());
                    let scope_arc = Arc::new(scope.clone());
                    let parallel_cancel = cancel.child_token();

                    let branch_outcomes: Vec<(usize, String, AppResult<Option<serde_json::Value>>)> =
                        stream::iter(branches)
                            .map(|(idx, branch_def, branch_rec)| {
                                let state = Arc::clone(state);
                                let env = Arc::clone(&env);
                                let base_ctx = Arc::clone(&base_ctx_arc);
                                let scope_ref = Arc::clone(&scope_arc);
                                let branch_cancel = parallel_cancel.clone();
                                let emit = Arc::clone(&emit);
                                let tid = task_id.to_string();
                                let branch_id = branch_def.id.clone();

                                async move {
                                    let res = execute_single_step_record(
                                        &state,
                                        StepExecArgs {
                                            task_id: &tid,
                                            step_rec: &branch_rec,
                                            step_def: &branch_def,
                                            scope: &scope_ref,
                                            item: None,
                                            env: &env,
                                            ctx_val: &base_ctx,
                                            cancel: &branch_cancel,
                                            emit: &emit,
                                        },
                                    )
                                    .await;
                                    if res.is_err() {
                                        branch_cancel.cancel();
                                    }
                                    (idx, branch_id, res)
                                }
                            })
                            .buffer_unordered(concurrency)
                            .collect()
                            .await;

                    if cancel.is_cancelled() {
                        return Err(AppError::cancelled("Task cancelled"));
                    }

                    let mut sorted_outcomes = branch_outcomes;
                    sorted_outcomes.sort_by_key(|(idx, _, _)| *idx);

                    let mut first_non_cancel_err: Option<AppError> = None;
                    let mut fallback_err: Option<AppError> = None;
                    let mut branch_outputs = serde_json::Map::new();
                    let mut parallel_entry = serde_json::Map::new();
                    for (_idx, branch_id, res) in sorted_outcomes {
                        match res {
                            Ok(Some(val)) => {
                                branch_outputs.insert(branch_id.clone(), val.clone());
                                parallel_entry.insert(
                                    branch_id,
                                    serde_json::json!({ "output": val }),
                                );
                            }
                            Ok(None) => {}
                            Err(e) => {
                                if e.code != "cancelled" && first_non_cancel_err.is_none() {
                                    first_non_cancel_err = Some(e);
                                } else if fallback_err.is_none() {
                                    fallback_err = Some(e);
                                }
                            }
                        }
                    }
                    if let Some(e) = first_non_cancel_err.or(fallback_err) {
                        return Err(e);
                    }

                    parallel_entry.insert(
                        "output".to_string(),
                        serde_json::Value::Object(branch_outputs.clone()),
                    );
                    if let Some(obj) = root_ctx.as_object_mut() {
                        obj.insert(
                            step_def.id.clone(),
                            serde_json::Value::Object(parallel_entry),
                        );
                        if let Some(step_outputs) =
                            obj.get_mut("step_outputs").and_then(|v| v.as_object_mut())
                        {
                            for (bid, val) in &branch_outputs {
                                step_outputs.insert(bid.clone(), val.clone());
                                step_outputs
                                    .insert(format!("{}:{bid}", step_def.id), val.clone());
                            }
                            step_outputs.insert(
                                step_def.id.clone(),
                                serde_json::Value::Object(branch_outputs.clone()),
                            );
                        }
                        for (bid, val) in branch_outputs {
                            if !obj.contains_key(&bid) {
                                obj.insert(bid, serde_json::json!({ "output": val }));
                            }
                        }
                    }
                }
                StepKind::Reduce => {
                    let rec = step_by_key.get(&step_def.id).ok_or_else(|| {
                        AppError::db(format!("Missing reduce step '{}'", step_def.id))
                    })?;
                    let out_ctx = if rec.view.status == TaskStepStatus::Completed {
                        step_output_for_context(rec.output_json.as_deref().unwrap_or("{}"))
                    } else {
                        let from_id = step_def
                            .with
                            .get("from")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| {
                                AppError::skill_invalid(format!(
                                    "Reduce step '{}' missing 'with.from'",
                                    step_def.id
                                ))
                            })?;
                        let source_items = map_results
                            .get(from_id)
                            .cloned()
                            .unwrap_or_default();

                        let cur_task = {
                            let conn = state.db_write_in_generation(generation)?;
                            checkpoint_step_running(&conn, task_id, &rec.view.id)?;
                            get_task_view(&conn, task_id)?
                        };
                        emit(TaskEvent::StepStarted {
                            task_id: task_id.to_string(),
                            step_id: rec.view.id.clone(),
                            step_key: rec.view.step_key.clone(),
                            title: rec.view.title.clone(),
                            completed_steps: cur_task.completed_steps,
                            total_steps: cur_task.total_steps,
                        });

                        let (out_val, usage, cost) = match execute_reduce_step(
                            state,
                            ReduceInputs {
                                task_id,
                                step_id: &rec.view.id,
                                step: step_def,
                                map_outputs: &source_items,
                                env: &env,
                                base_ctx: &root_ctx,
                            },
                            &cancel,
                        )
                        .await
                        {
                            Ok(res) => res,
                            Err(e) => {
                                if e.code != "cancelled" {
                                    if let Ok(mut conn) = state.db_write_in_generation(generation) {
                                        let _ = checkpoint_step_failed(
                                            &mut conn,
                                            task_id,
                                            &rec.view.id,
                                            e.code,
                                            &e.message,
                                        );
                                    }
                                    emit(TaskEvent::StepFailed {
                                        task_id: task_id.to_string(),
                                        step_id: rec.view.id.clone(),
                                        step_key: rec.view.step_key.clone(),
                                        code: e.code.to_string(),
                                        message: e.message.clone(),
                                    });
                                }
                                return Err(e);
                            }
                        };

                        if cancel.is_cancelled() {
                            return Err(AppError::cancelled("Task cancelled"));
                        }
                        let out_json = serde_json::to_string(&out_val)?;
                        let (done_cnt, total_cnt) = {
                            let mut conn = state.db_write_in_generation(generation)?;
                            checkpoint_step_completed(
                                &mut conn,
                                task_id,
                                &rec.view.id,
                                &out_json,
                                usage.prompt_tokens,
                                usage.completion_tokens,
                                cost,
                            )?
                        };
                        emit(TaskEvent::StepCompleted {
                            task_id: task_id.to_string(),
                            step_id: rec.view.id.clone(),
                            step_key: rec.view.step_key.clone(),
                            completed_steps: done_cnt,
                            total_steps: total_cnt,
                        });
                        step_output_for_context(&out_json)
                    };

                    if let Some(obj) = root_ctx.as_object_mut() {
                        obj.insert(
                            step_def.id.clone(),
                            serde_json::json!({ "output": out_ctx }),
                        );
                        if let Some(step_outputs) =
                            obj.get_mut("step_outputs").and_then(|v| v.as_object_mut())
                        {
                            step_outputs.insert(step_def.id.clone(), out_ctx);
                        }
                    }
                }
                StepKind::Checkpoint => {
                    let rec = step_by_key.get(&step_def.id).ok_or_else(|| {
                        AppError::db(format!("Missing checkpoint step '{}'", step_def.id))
                    })?;
                    if rec.view.status == TaskStepStatus::Completed {
                        let raw_decision = rec
                            .view
                            .checkpoint_decision_json
                            .as_deref()
                            .or(rec.output_json.as_deref())
                            .unwrap_or("{}");
                        let decision_val = step_output_for_context(raw_decision);
                        if let Some(obj) = root_ctx.as_object_mut() {
                            obj.insert(
                                step_def.id.clone(),
                                serde_json::json!({
                                    "output": decision_val,
                                    "decision": decision_val,
                                }),
                            );
                            if let Some(step_outputs) =
                                obj.get_mut("step_outputs").and_then(|v| v.as_object_mut())
                            {
                                step_outputs.insert(step_def.id.clone(), decision_val);
                            }
                        }
                    } else if rec.view.status == TaskStepStatus::Skipped {
                        continue;
                    } else {
                        if cancel.is_cancelled() {
                            return Err(AppError::cancelled("Task cancelled"));
                        }
                        let payload_json = build_checkpoint_payload_json(step_def, &env, &root_ctx)?;
                        let awaiting_view = {
                            let mut conn = state.db_write_in_generation(generation)?;
                            checkpoint_step_awaiting_approval(
                                &mut conn,
                                task_id,
                                &rec.view.id,
                                &payload_json,
                            )?
                        };
                        emit(TaskEvent::StepStarted {
                            task_id: task_id.to_string(),
                            step_id: rec.view.id.clone(),
                            step_key: rec.view.step_key.clone(),
                            title: rec.view.title.clone(),
                            completed_steps: awaiting_view.completed_steps,
                            total_steps: awaiting_view.total_steps,
                        });
                        return Ok(awaiting_view);
                    }
                }
                _ => {
                    let rec = step_by_key.get(&step_def.id).ok_or_else(|| {
                        AppError::db(format!("Missing task_step '{}'", step_def.id))
                    })?;
                    if let Some(val) = execute_single_step_record(
                        state,
                        StepExecArgs {
                            task_id,
                            step_rec: rec,
                            step_def,
                            scope: &scope,
                            item: None,
                            env: &env,
                            ctx_val: &root_ctx,
                            cancel: &cancel,
                            emit: &emit,
                        },
                    )
                    .await?
                        && let Some(obj) = root_ctx.as_object_mut()
                    {
                        obj.insert(
                            step_def.id.clone(),
                            serde_json::json!({ "output": val }),
                        );
                        if let Some(step_outputs) =
                            obj.get_mut("step_outputs").and_then(|v| v.as_object_mut())
                        {
                            step_outputs.insert(step_def.id.clone(), val);
                        }
                    }
                }
            }
        }

        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Task cancelled"));
        }

        // Persist final output artifact / knowledge points
        let final_val = resolve_ctx_ref(&skill_bundle.definition.output.from, &root_ctx)
            .unwrap_or_else(|| {
                let s = render_inline_template(&env, &skill_bundle.definition.output.from, &root_ctx)
                    .unwrap_or_default();
                serde_json::Value::String(s)
            });

        let mut artifact_id_opt: Option<String> = None;
        if skill_bundle.definition.output.output_type == "knowledge_points" {
            let kps: KnowledgePointsEnvelope = serde_json::from_value(final_val)?;
            let mut conn = state.db_write_in_generation(generation)?;
            persist_knowledge_points(&mut conn, task_id, &scope, &kps)?;
        } else if matches!(
            skill_bundle.definition.output.output_type.as_str(),
            "questions" | "quiz"
        ) {
            let envelope: QuestionsEnvelope = serde_json::from_value(final_val)?;
            let mut conn = state.db_write_in_generation(generation)?;
            persist_questions_from_skill(
                &mut conn,
                task_id,
                &skill_bundle.definition.id,
                &scope,
                &envelope,
            )?;
        } else if skill_bundle.definition.output.output_type == "mistake_classification" {
            let resolved_mid = extra_ctx
                .get("resolvedMistakeId")
                .and_then(|v| v.as_str());
            let mut conn = state.db_write_in_generation(generation)?;
            persist_mistake_classification(&mut conn, &scope, resolved_mid, &final_val)?;
        } else if skill_bundle.definition.output.output_type == "mistake_variants" {
            let envelope: QuestionsEnvelope = serde_json::from_value(final_val)?;
            let resolved_mid = extra_ctx
                .get("resolvedMistakeId")
                .and_then(|v| v.as_str());
            let mut conn = state.db_write_in_generation(generation)?;
            let q_ids = persist_questions_from_skill_returning_ids(
                &mut conn,
                task_id,
                &skill_bundle.definition.id,
                &scope,
                &envelope,
            )?;
            if let Some(mid) = resolved_mid {
                let now = crate::db::now_millis();
                for q_id in q_ids {
                    conn.execute(
                        "INSERT INTO mistake_variant (mistake_id, question_id, created_at)
                         VALUES (?1, ?2, ?3)
                         ON CONFLICT(mistake_id, question_id) DO NOTHING",
                        rusqlite::params![mid, q_id, now],
                    )?;
                }
            }
        } else if skill_bundle.definition.output.output_type == "flashcards" {
            let envelope: FlashcardsEnvelope = serde_json::from_value(final_val)?;
            let mut conn = state.db_write_in_generation(generation)?;
            persist_flashcards_from_skill(
                &mut conn,
                task_id,
                &scope,
                &persisted.out_lang,
                &envelope,
            )?;
        } else {
            let content_md = match final_val {
                serde_json::Value::String(s) => s,
                other => serde_json::to_string_pretty(&other)?,
            };
            let detail_tier = if skill_bundle.definition.params.contains_key("detail") {
                Some(persisted.detail.as_str())
            } else {
                None
            };
            let mut conn = state.db_write_in_generation(generation)?;
            let resolved_paper_id = extra_ctx
                .get("resolvedPaperId")
                .and_then(|v| v.as_str())
                .map(ToOwned::to_owned);
            let aid = persist_document_artifact_with_options(
                &mut conn,
                task_id,
                &skill_bundle.definition.id,
                &skill_bundle.definition.stage,
                &skill_bundle.definition.output.output_type,
                &persisted.title,
                &content_md,
                &persisted.out_lang,
                detail_tier,
                &scope,
                if resolved_addon_ids.is_empty() {
                    None
                } else {
                    Some(resolved_addon_ids.as_slice())
                },
                scope.research_project_id.as_deref(),
                resolved_paper_id.as_deref(),
                if scope.paper_ids.is_empty() {
                    None
                } else {
                    Some(scope.paper_ids.as_slice())
                },
            )?;
            if let Some(ref pid) = resolved_paper_id {
                let now = now_millis();
                if skill_bundle.definition.id == "ks.research.quick-card" {
                    if let Some(card) = parse_quick_card_from_md(&content_md, now)
                        && let Ok(card_json) = serde_json::to_string(&card)
                    {
                        let _ = conn.execute(
                            "UPDATE paper SET tldr_json = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
                            rusqlite::params![card_json, now, pid],
                        );
                    }
                } else if skill_bundle.definition.id == "ks.research.repro-checklist"
                    && let Some(items) = parse_repro_checklist_from_md(&content_md)
                    && let Ok(items_json) = serde_json::to_string(&items)
                {
                    let _ = conn.execute(
                        "UPDATE paper SET repro_checklist_json = ?1, updated_at = ?2 WHERE id = ?3 AND deleted_at IS NULL",
                        rusqlite::params![items_json, now, pid],
                    );
                }
            }
            artifact_id_opt = Some(aid);
        }

        if cancel.is_cancelled() {
            return Err(AppError::cancelled("Task cancelled"));
        }
        let completed_view = {
            let conn = state.db_write_in_generation(generation)?;
            finalize_task_completed(&conn, task_id, artifact_id_opt.as_deref())?
        };
        Ok(completed_view)
    }
    .await;

    match run_res {
        Ok(view) => {
            if view.status == TaskStatus::Cancelled {
                emit(TaskEvent::Cancelled { task: view.clone() });
            } else if view.status == TaskStatus::AwaitingApproval {
                // Task paused cleanly at HITL checkpoint; progress event already emitted.
            } else {
                let aid = view.artifact_id.clone();
                emit(TaskEvent::Completed {
                    task: view.clone(),
                    artifact_id: aid,
                });
            }
            Ok(view)
        }
        Err(err) => {
            if err.code == "cancelled" || cancel.is_cancelled() {
                let cancelled_view = {
                    if let Ok(mut conn) = state.db_write_in_generation(generation) {
                        Some(mark_task_cancelled_with_flag(&mut conn, task_id)?)
                    } else {
                        None
                    }
                };
                if let Some((view, true)) = cancelled_view {
                    emit(TaskEvent::Cancelled { task: view });
                }
                Err(err)
            } else {
                let failed_view = {
                    if let Ok(conn) = state.db_write_in_generation(generation) {
                        Some(finalize_task_failed(&conn, task_id, err.code, &err.message)?)
                    } else {
                        None
                    }
                };
                if let Some(view) = failed_view {
                    emit(TaskEvent::Failed {
                        task: view,
                        code: err.code.to_string(),
                        message: err.message.clone(),
                    });
                }
                Err(err)
            }
        }
    }
        })
        .await
}
