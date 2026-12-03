use rusqlite::Connection;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::{
    plan_section_batches, resolve_role_target, resolve_scope_context_with_options,
};
use crate::skills::loader::{StepKind, get_skill_bundle};
use crate::skills::template::resolve_out_lang;
use crate::tasks::types::{CostEstimate, RunSkillRequest};

pub fn estimate_skill_cost(conn: &Connection, secrets: &dyn crate::secrets::SecretStore, req: &RunSkillRequest) -> AppResult<CostEstimate> {
    let skill = get_skill_bundle(conn, &req.skill_id)?;
    if !skill.definition.scope.iter().any(|s| s == &req.scope_kind) {
        return Err(AppError::invalid_input(format!(
            "Skill '{}' does not support scopeKind '{}'",
            skill.definition.id, req.scope_kind
        )));
    }

    let app_settings = settings::get_settings(conn)?;
    let _out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
    let detail = crate::tasks::runner::resolve_detail_param(&skill.definition, req)?;

    let allow_empty_materials = matches!(skill.definition.stage.as_str(), "mistakes" | "review");
    let scope = resolve_scope_context_with_options(
        conn,
        &req.scope_kind,
        &req.scope_id,
        req.section_ids.as_deref(),
        allow_empty_materials,
    )?;

    let main_target = resolve_role_target(conn, secrets, ModelRole::Main)?;
    let reasoner_target = if detail == "deep" {
        resolve_role_target(conn, secrets, ModelRole::Reasoner).ok()
    } else {
        None
    };

    let raw_content_tokens: u64 = scope.sections.iter().map(|s| s.est_tokens as u64).sum();
    let content_tokens = if raw_content_tokens == 0 {
        600
    } else {
        raw_content_tokens
    };

    let (step_count, prompt_tokens, completion_tokens) = if skill.definition.id == "ks.learn.extract-kp" {
        let batches = plan_section_batches(&scope.sections, 20_000);
        let batch_count = batches.len().max(1);
        let reduce_calls = usize::from(batch_count > 1);
        let llm_calls = batch_count + reduce_calls;
        let prompt = content_tokens + (llm_calls as u64) * 350;
        let completion = ((content_tokens as f64) * 0.30).ceil() as u64 + (batch_count as u64) * 200;
        (batch_count * 2 + 2, prompt, completion)
    } else {
        let has_map = skill.definition.steps.iter().any(|s| s.step_use == StepKind::Map);
        let chapters = if has_map { scope.sections.len().max(1) } else { 1 };
        let is_deep = detail == "deep";
        let (out_ratio, min_per_ch, passes): (f64, u64, u64) = match detail.as_str() {
            "brief" => (0.35, 250, 1),
            "deep" => (1.50, 900, 2),
            _ => (0.75, 500, 1),
        };
        let prompt = content_tokens * passes
            + (chapters as u64) * 450 * passes
            + if is_deep {
                ((content_tokens as f64) * 0.75).ceil() as u64
            } else {
                0
            };
        let completion = ((content_tokens as f64) * out_ratio).ceil() as u64
            + (chapters as u64) * min_per_ch;
        let step_count = chapters * (if is_deep { 3 } else { 2 }) + 1;
        (step_count, prompt, completion)
    };

    let now = now_millis();
    let main_cost = providers::estimate_usage_cost_cny(
        Some(main_target.config.kind.as_str()),
        &main_target.model,
        prompt_tokens,
        completion_tokens,
        now,
    );

    let (role_used, model_used, total_cost, is_deepseek) = if let Some(rt) = reasoner_target
        && detail == "deep"
    {
        let half_p = prompt_tokens / 2;
        let half_c = completion_tokens / 2;
        let main_half = providers::estimate_usage_cost_cny(
            Some(main_target.config.kind.as_str()),
            &main_target.model,
            half_p,
            half_c,
            now,
        );
        let reasoner_half = providers::estimate_usage_cost_cny(
            Some(rt.config.kind.as_str()),
            &rt.model,
            prompt_tokens - half_p,
            completion_tokens - half_c,
            now,
        );
        let ds = main_target.config.kind.as_str() == "deepseek"
            || rt.config.kind.as_str() == "deepseek"
            || main_target.model.to_ascii_lowercase().contains("deepseek")
            || rt.model.to_ascii_lowercase().contains("deepseek");
        (
            format!("{}+{}", main_target.role.as_str(), rt.role.as_str()),
            format!("{}+{}", main_target.model, rt.model),
            main_half + reasoner_half,
            ds,
        )
    } else {
        let ds = main_target.config.kind.as_str() == "deepseek"
            || main_target.model.to_ascii_lowercase().contains("deepseek");
        (
            main_target.role.as_str().to_string(),
            main_target.model,
            main_cost,
            ds,
        )
    };

    Ok(CostEstimate {
        prompt_tokens,
        completion_tokens,
        estimated_cost_cny: total_cost,
        currency: "CNY".to_string(),
        step_count,
        role_used,
        model_used,
        is_deepseek_pricing: is_deepseek,
    })
}
