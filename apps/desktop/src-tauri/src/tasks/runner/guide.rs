//! Guide checkpoints, source validation and local inspection. No model calls.
use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{PersistedTaskParams, materialize_steps, step_output_for_context};
use crate::error::{AppError, AppResult};
use crate::learning::mastery::collect_scoped_kp_ids;
use crate::skills::executor::{
    RetrievedChunk, ScopeContext, ScopeOrder, ScopeSectionItem, expand_section_subtree,
    resolve_scope_context_with_options, sanitize_source_chunk_for_prompt,
};
use crate::skills::loader::{
    SkillDefinition, extract_addon_ids_from_extra_params, get_skill_bundle,
};
use crate::tasks::estimator::estimate_with_rewrite;
use crate::tasks::repo::{self, TaskStepRecord};
use crate::tasks::types::{
    ArtifactDetail, CostEstimate, GuideUnit, RunSkillRequest, TaskStatus, TaskStepStatus,
};

pub(crate) const ID: &str = "ks.review.study-guide";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewriteUnit {
    pub artifact_id: String,
    pub unit_index: usize,
}

pub(super) struct RewritePlan {
    pub request: RunSkillRequest,
    pub scope_order: ScopeOrder,
    pub extra_params: Value,
    pub index: usize,
    pub reused: HashMap<String, TaskStepRecord>,
}

fn changed() -> AppError {
    AppError::task_invalid_state(
        "Guide sources or original checkpoints changed. Create a new guide from the current selection.",
    )
}

fn unit_index(key: &str) -> Option<usize> {
    key.strip_prefix("units:")?.split_once(':')?.0.parse().ok()
}

fn completed_text(step: &TaskStepRecord) -> Option<String> {
    if step.view.status != TaskStepStatus::Completed {
        return None;
    }
    let val = step_output_for_context(step.output_json.as_deref()?);
    val.as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

pub(crate) fn preview_units(records: &[TaskStepRecord]) -> Vec<GuideUnit> {
    let by_key: HashMap<_, _> = records
        .iter()
        .map(|r| (r.view.step_key.as_str(), r))
        .collect();
    records
        .iter()
        .filter_map(|r| {
            let index = unit_index(&r.view.step_key)?;
            if !r.view.step_key.ends_with(":ctx") {
                return None;
            }
            let input: Value = serde_json::from_str(&r.input_json).ok()?;
            // A draft awaiting its mandatory deep check must not be presented as final.
            let check = by_key.get(format!("units:{index}:check").as_str())?;
            let final_step = if check.view.status == TaskStepStatus::Skipped {
                by_key.get(format!("units:{index}:draft").as_str())?
            } else {
                check
            };
            Some(GuideUnit {
                index,
                title: input["item"]["title"].as_str()?.to_owned(),
                material_title: input["item"]["materialTitle"].as_str()?.to_owned(),
                content_md: completed_text(final_step),
            })
        })
        .collect()
}

pub(super) fn validate_text(output: &Value) -> AppResult<()> {
    if output["text"].as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err(AppError::invalid_input(
            "The model returned empty or corrupted guide content. Check the model before retrying.",
        ));
    }
    Ok(())
}

pub(super) fn validate_retrieval(
    conn: &Connection,
    item: Option<&ScopeSectionItem>,
    output: &Value,
) -> AppResult<HashSet<String>> {
    let item = item.ok_or_else(changed)?;
    let sections: HashSet<_> = expand_section_subtree(conn, &item.section_ids)?
        .into_iter()
        .collect();
    let chunks: Vec<RetrievedChunk> = serde_json::from_value(output["chunks"].clone())?;
    if chunks.is_empty() {
        return Err(AppError::invalid_input(
            "No readable source text in this guide unit. Check its material and selected sections.",
        ));
    }
    let mut check = conn.prepare_cached(
        "SELECT c.text FROM chunk c
         JOIN section s ON s.id=c.section_id AND s.material_id=c.material_id
         JOIN material m ON m.id=c.material_id
         JOIN course co ON co.id=m.course_id
         WHERE c.id=?1 AND c.material_id=?2 AND c.section_id=?3
           AND c.page_start=?4 AND c.page_end=?5 AND co.id=?6
           AND m.deleted_at IS NULL AND m.parse_status='ready'
           AND co.deleted_at IS NULL AND co.is_implicit<>2",
    )?;
    let mut ids = HashSet::new();
    let mut formatted = Vec::new();
    for chunk in chunks {
        if chunk.material_id != item.material_id
            || (!item.is_virtual && !sections.contains(&chunk.section_id))
        {
            return Err(changed());
        }
        let text: Option<String> = check
            .query_row(
                params![
                    chunk.id,
                    chunk.material_id,
                    chunk.section_id,
                    chunk.page_start,
                    chunk.page_end,
                    item.course_id
                ],
                |row| row.get(0),
            )
            .optional()?;
        if chunk.text.trim().is_empty()
            || text
                .as_deref()
                .map(sanitize_source_chunk_for_prompt)
                .as_ref()
                != Some(&chunk.text)
        {
            return Err(changed());
        }
        formatted.push(format!(
            "[chunk:{}|p.{}] {}",
            chunk.id, chunk.page_start, chunk.text
        ));
        ids.insert(chunk.id);
    }
    if output["formattedContext"] != formatted.join("\n\n") {
        return Err(changed());
    }
    Ok(ids)
}

/// Re-resolve the request before reading saved prompt context. Never associate an
/// old unit index with another material after a deletion or a plan edit.
pub(super) fn validate_plan(
    conn: &Connection,
    scope: &ScopeContext,
    def: &SkillDefinition,
    detail: &str,
    records: &[TaskStepRecord],
) -> AppResult<HashSet<String>> {
    let expected = materialize_steps(def, scope, detail)?;
    if records.len() != expected.len() {
        return Err(changed());
    }
    let mut retrieved = HashSet::new();
    for (step, record) in expected.iter().zip(records) {
        if step.step_key != record.view.step_key || step.input_json != record.input_json {
            return Err(changed());
        }
        if record.view.status == TaskStepStatus::Completed && step.step_key.ends_with(":ctx") {
            let input: Value = serde_json::from_str(&record.input_json)?;
            let item: ScopeSectionItem = serde_json::from_value(input["item"].clone())?;
            let output: Value =
                serde_json::from_str(record.output_json.as_deref().ok_or_else(changed)?)?;
            retrieved.extend(validate_retrieval(conn, Some(&item), &output)?);
        }
    }
    Ok(retrieved)
}

/// Recheck visibility between network calls too. A user can change a plan or
/// delete a material while the preceding model request is in flight.
pub(super) fn check_visible(
    conn: &Connection,
    task_id: &str,
    scope: &ScopeContext,
) -> AppResult<()> {
    let task = repo::get_task_record(conn, task_id)?;
    let params: PersistedTaskParams = serde_json::from_str(&task.params_json)?;
    let current = params.resolve_scope(conn, false)?;
    if current.materials != scope.materials
        || current.section_ranks != scope.section_ranks
        || serde_json::to_value(&current.sections)? != serde_json::to_value(&scope.sections)?
    {
        return Err(changed());
    }
    Ok(())
}

struct OriginalGuide {
    params: PersistedTaskParams,
    records: Vec<TaskStepRecord>,
    scope: ScopeContext,
    retrieved: HashSet<String>,
}

fn original_guide(conn: &Connection, artifact: &ArtifactDetail) -> AppResult<OriginalGuide> {
    let task_id = artifact.summary.task_id.as_deref().ok_or_else(changed)?;
    let task = repo::get_task_record(conn, task_id)?;
    let params: PersistedTaskParams = serde_json::from_str(&task.params_json)?;
    if task.view.skill_id.as_deref() != Some(ID)
        || artifact.summary.skill_id != ID
        || task.view.status != TaskStatus::Completed
        || task.view.artifact_id.as_deref() != Some(artifact.summary.id.as_str())
        || params.request.skill_id != ID
        || params.request.scope_kind != task.view.scope_kind
        || params.request.scope_id != task.view.scope_id
    {
        return Err(changed());
    }
    let scope = params.resolve_scope(conn, false)?;
    let records = repo::get_task_step_records(conn, task_id)?;
    let def = get_skill_bundle(conn, ID)?.definition;
    let retrieved = validate_plan(conn, &scope, &def, &params.detail, &records)?;
    for r in &records {
        let expected = if r.view.step_key.ends_with(":check") && params.detail != "deep" {
            TaskStepStatus::Skipped
        } else {
            TaskStepStatus::Completed
        };
        if r.view.status != expected
            || (expected == TaskStepStatus::Completed
                && !r.view.step_key.ends_with(":ctx")
                && completed_text(r).is_none())
        {
            return Err(changed());
        }
    }
    let assembled = records
        .iter()
        .find(|r| r.view.step_key == "assemble")
        .and_then(completed_text)
        .ok_or_else(changed)?;
    if crate::export::preprocess::normalize_knowstar_markdown(&assembled) != artifact.content_md {
        return Err(changed());
    }
    Ok(OriginalGuide {
        params,
        records,
        scope,
        retrieved,
    })
}

pub(super) fn prepare_rewrite(
    conn: &Connection,
    req: &RunSkillRequest,
    target: RewriteUnit,
) -> AppResult<RewritePlan> {
    if req.skill_id != ID {
        return Err(changed());
    }
    let artifact = repo::artifact_get(conn, &target.artifact_id)?;
    let OriginalGuide {
        params, records, ..
    } = original_guide(conn, &artifact)?;
    let mut request = params.request;
    let index = target.unit_index;
    if req.scope_kind != request.scope_kind
        || req.scope_id != request.scope_id
        || !records
            .iter()
            .any(|r| unit_index(&r.view.step_key) == Some(index))
    {
        return Err(changed());
    }
    let suffix = if params.out_lang.starts_with("zh") {
        "修订版"
    } else {
        "Revised"
    };
    request.title = Some(format!(
        "{} · {suffix} {}",
        artifact.summary.title,
        index + 1
    ));
    request.detail = Some(params.detail);
    request.out_lang = Some(params.out_lang);
    request.custom_prompt = params.custom_prompt;
    let mut reused = HashMap::new();
    for record in records {
        // Keep the exact original context for the selected unit as well.
        let key = &record.view.step_key;
        if let Some(i) = unit_index(key)
            && (i != index || key.ends_with(":ctx"))
        {
            reused.insert(key.clone(), record);
        }
    }
    Ok(RewritePlan {
        request,
        scope_order: params.scope_order,
        extra_params: params.extra_params,
        index,
        reused,
    })
}

pub(crate) fn estimate_rewrite(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    req: &RunSkillRequest,
    target: RewriteUnit,
) -> AppResult<CostEstimate> {
    let plan = prepare_rewrite(conn, req, target)?;
    let addons = extract_addon_ids_from_extra_params(&plan.extra_params);
    estimate_with_rewrite(
        conn,
        secrets,
        &plan.request,
        Some(&addons),
        Some(plan.index),
        plan.scope_order,
    )
}

/// Counts only *references* to an objective's linked sources. A model naming
/// an arbitrary but existing chunk does not establish that it read that chunk.
fn coverage(
    conn: &Connection,
    guide: &OriginalGuide,
    artifact: &ArtifactDetail,
) -> AppResult<Vec<Value>> {
    let scope = &guide.scope;
    let ids = collect_scoped_kp_ids(
        conn,
        scope.course_id.as_deref(),
        scope.material_id.as_deref(),
        scope.plan_id.as_deref(),
    )?;
    let selected = scope.scope_kind == "section"
        || guide
            .params
            .request
            .section_ids
            .as_ref()
            .is_some_and(|ids| !ids.is_empty());
    let roots: Vec<_> = scope
        .sections
        .iter()
        .flat_map(|s| s.section_ids.iter().cloned())
        .collect();
    let sections: HashSet<_> = expand_section_subtree(conn, &roots)?.into_iter().collect();
    let materials: HashSet<_> = scope.sections.iter().map(|s| &s.material_id).collect();
    let virtuals: HashSet<_> = scope
        .sections
        .iter()
        .filter(|s| s.is_virtual)
        .map(|s| &s.material_id)
        .collect();
    let mut topic =
        conn.prepare("SELECT title, section_id, material_id FROM knowledge_point WHERE id=?1")?;
    let mut links = conn.prepare(
        "SELECT c.id, c.section_id, c.material_id FROM knowledge_point_chunk k
         JOIN chunk c ON c.id=k.chunk_id
         JOIN section s ON s.id=c.section_id AND s.material_id=c.material_id
         WHERE k.kp_id=?1 AND length(trim(c.text))>0
         ORDER BY k.relevance DESC, c.ord ASC, c.id ASC",
    )?;
    let mut points = Vec::new();
    let mut sources = Vec::new();
    for id in ids {
        let (title, section_id, material_id): (String, Option<String>, Option<String>) =
            topic.query_row([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if material_id.as_ref().is_some_and(|m| !materials.contains(m)) {
            continue;
        }
        let mut cited = false;
        let mut source = None;
        let mut rows = links.query([&id])?;
        while let Some(row) = rows.next()? {
            let chunk: String = row.get(0)?;
            let section: String = row.get(1)?;
            let material: String = row.get(2)?;
            if !materials.contains(&material)
                || !(virtuals.contains(&material) || sections.contains(&section))
            {
                continue;
            }
            if guide.retrieved.contains(&chunk) && artifact.citations.contains_key(&chunk) {
                source = Some(chunk);
                cited = true;
                break;
            }
            if source.is_none() {
                source = Some(chunk);
            }
        }
        if selected && source.is_none() && !section_id.is_some_and(|s| sections.contains(&s)) {
            continue;
        }
        if let Some(chunk) = &source {
            sources.push(chunk.clone());
        }
        points.push((id, title, cited, source));
    }
    let resolved: HashMap<_, _> = repo::chunks_resolve(conn, &sources)?
        .into_iter()
        .map(|source| (source.chunk_id.clone(), source))
        .collect();
    Ok(points.into_iter().map(|(id,title,cited,source)| {
        let source = source.and_then(|chunk| resolved.get(&chunk));
        json!({ "id": id, "title": title, "cited": cited && source.is_some(), "source": source })
    }).collect())
}

/// Older guides may have no task history. Keep reader links inside their
/// original sections if the materials are still in the current scope. Such
/// links are not evidence that a passage was actually retrieved.
fn retain_readable_links(conn: &Connection, artifact: &mut ArtifactDetail) -> AppResult<()> {
    let summary = &artifact.summary;
    let (kind, id) = if let Some(plan) = &summary.plan_id {
        ("plan", plan)
    } else if let Some(material) = &summary.material_id {
        ("material", material)
    } else {
        ("course", summary.course_id.as_ref().ok_or_else(changed)?)
    };
    let current =
        resolve_scope_context_with_options(conn, kind, id, Some(&artifact.section_ids), false)?;
    let materials: HashSet<_> = current.materials.iter().map(|m| &m.0).collect();
    let sections: HashSet<_> = expand_section_subtree(conn, &artifact.section_ids)?
        .into_iter()
        .collect();
    artifact.citations.retain(|_, link| {
        materials.contains(&link.material_id) && sections.contains(&link.section_id)
    });
    Ok(())
}

/// A read-only overlay for artifact_get. Never write this derived snapshot to
/// the document. Legacy guides without intact checkpoints remain readable.
pub(crate) fn attach_inspection(conn: &Connection, artifact: &mut ArtifactDetail) {
    if artifact.summary.skill_id != ID {
        return;
    }
    let mut meta = serde_json::from_str::<Value>(&artifact.metadata_json)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    meta["guideCoverage"] = Value::Null;
    meta["guideCanRewrite"] = Value::Bool(false);
    if let Ok(guide) = original_guide(conn, artifact) {
        artifact
            .citations
            .retain(|id, _| guide.retrieved.contains(id));
        meta["guideCanRewrite"] = Value::Bool(true);
        if let Ok(points) = coverage(conn, &guide, artifact) {
            meta["guideCoverage"] = Value::Array(points);
        }
    } else if retain_readable_links(conn, artifact).is_err() {
        artifact.citations.clear();
    }
    artifact.metadata_json = meta.to_string();
}
