use rusqlite::Connection;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::{
    plan_section_batches, resolve_role_target, resolve_scope_context_with_options_and_papers,
};
use crate::skills::loader::{SkillStepDef, StepKind, get_skill_bundle, resolve_addon_skill_guidance};
use crate::skills::template::resolve_out_lang;
use crate::tasks::types::{CostEstimate, RunSkillRequest};

fn skill_has_fact_check_step(steps: &[SkillStepDef]) -> bool {
    steps.iter().any(|s| {
        s.id == "fact_check" || (s.step_use == StepKind::Map && skill_has_fact_check_step(&s.steps))
    })
}

pub fn estimate_skill_cost(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    req: &RunSkillRequest,
) -> AppResult<CostEstimate> {
    estimate_skill_cost_with_addons(conn, secrets, req, None)
}

pub fn estimate_skill_cost_with_addons(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    req: &RunSkillRequest,
    addon_skill_ids: Option<&[String]>,
) -> AppResult<CostEstimate> {
    estimate_skill_cost_with_addons_and_papers(conn, secrets, req, addon_skill_ids, None)
}

pub fn estimate_skill_cost_with_addons_and_papers(
    conn: &Connection,
    secrets: &dyn crate::secrets::SecretStore,
    req: &RunSkillRequest,
    addon_skill_ids: Option<&[String]>,
    paper_ids: Option<&[String]>,
) -> AppResult<CostEstimate> {
    let skill = get_skill_bundle(conn, &req.skill_id)?;
    if !skill.definition.scope.iter().any(|s| s == &req.scope_kind) {
        return Err(AppError::invalid_input(format!(
            "Skill '{}' does not support scopeKind '{}'",
            skill.definition.id, req.scope_kind
        )));
    }

    let addon_tokens_per_call: u64 = match addon_skill_ids {
        Some(ids) if !ids.is_empty() => {
            let resolved =
                resolve_addon_skill_guidance(conn, Some(&skill.definition.id), ids)?;
            if resolved.est_tokens == 0
                || skill.definition.id == "ks.practice.grade-subjective"
            {
                0
            } else {
                // Include ~80 tokens for the system wrapper header & precedence rules.
                resolved.est_tokens + 80
            }
        }
        _ => 0,
    };

    let app_settings = settings::get_settings(conn)?;
    let _out_lang = resolve_out_lang(req.out_lang.as_deref(), &app_settings)?;
    let detail = crate::tasks::runner::resolve_detail_param(&skill.definition, req)?;

    let allow_empty_materials =
        matches!(skill.definition.stage.as_str(), "mistakes" | "review" | "research");
    let scope = resolve_scope_context_with_options_and_papers(
        conn,
        &req.scope_kind,
        &req.scope_id,
        req.section_ids.as_deref(),
        allow_empty_materials,
        paper_ids,
    )?;
    if skill.definition.id == "ks.research.compare-matrix"
        && !(2..=12).contains(&scope.paper_ids.len())
    {
        return Err(AppError::invalid_input(format!(
            "ks.research.compare-matrix requires 2 to 12 selected papers (got {})",
            scope.paper_ids.len()
        )));
    }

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
        let max_batch_tokens = skill
            .definition
            .steps
            .iter()
            .find(|s| s.step_use == StepKind::Map && s.over.as_deref() == Some("batches"))
            .and_then(|s| s.with.get("max_batch_tokens"))
            .and_then(|v| v.as_u64())
            .unwrap_or(20_000) as usize;
        let batches = plan_section_batches(&scope.sections, max_batch_tokens);
        let batch_count = batches.len().max(1);
        let reduce_calls = usize::from(batch_count > 1);
        let llm_calls = batch_count + reduce_calls;
        let prompt = content_tokens
            + (llm_calls as u64) * 350
            + (batch_count as u64) * addon_tokens_per_call;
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
        let addon_passes = if is_deep && skill_has_fact_check_step(&skill.definition.steps) {
            1
        } else {
            passes
        };
        let prompt = content_tokens * passes
            + (chapters as u64) * 450 * passes
            + (chapters as u64) * addon_passes * addon_tokens_per_call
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::db::open_memory;
    use crate::llm::ModelCaps;
    use crate::materials::course_create;
    use crate::providers::{ProviderInput, ProviderKind, set_model_caps, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::skills::seed_builtin_skills;

    #[test]
    fn extract_kp_cost_estimate_matches_skill_yaml_4500_batch_limit() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let secrets = MemoryStore::new();
        let prov = upsert_provider(
            &conn,
            &secrets,
            ProviderInput {
                id: None,
                name: "DeepSeek".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "http://127.0.0.1:9".to_string(),
                api_key: Some("sk-test".to_string()),
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "deepseek-chat",
            &ModelCaps {
                vision: false,
                json: true,
                tools: false,
                reasoning: false,
                context_window: Some(64_000),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id,
                model: "deepseek-chat".to_string(),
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

        let course = course_create(&conn, "Estimator Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m_est', ?1, 'pdf', 'Book', '/tmp/b.pdf', 'sha-est', 20, 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        for i in 0..4 {
            let sid = format!("sec_est_{i}");
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, 'm_est', NULL, ?2, 1, ?3, 1, 5)",
                rusqlite::params![sid, i, format!("Chapter {i}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
                 VALUES (?1, ?2, 'm_est', ?3, 'content', 1, 1, NULL, 4000)",
                rusqlite::params![format!("chk_est_{i}"), sid, i],
            )
            .unwrap();
        }

        // 4 sections * 4000 tokens = 16000 tokens -> 4 batches at 4500 limit -> 4*2 + 2 = 10 steps (not 1 batch / 4 steps at 20000!)
        let est = estimate_skill_cost(
            &conn,
            &secrets,
            &RunSkillRequest {
                skill_id: "ks.learn.extract-kp".to_string(),
                scope_kind: "material".to_string(),
                scope_id: "m_est".to_string(),
                section_ids: None,
                detail: None,
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        assert_eq!(est.step_count, 10);

        // Verify addon tokens are counted once enabled, and disabled addons are rejected fast
        crate::skills::seed_community_skills(&conn).unwrap();
        let req = RunSkillRequest {
            skill_id: "ks.learn.lecture-notes".to_string(),
            scope_kind: "material".to_string(),
            scope_id: "m_est".to_string(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        };
        let addons = vec!["community.obsidian-markdown".to_string()];
        let err = estimate_skill_cost_with_addons(&conn, &secrets, &req, Some(&addons)).unwrap_err();
        assert_eq!(err.code, "skill_invalid");

        crate::skills::skill_toggle(&conn, "community.obsidian-markdown", true).unwrap();
        let base_est = estimate_skill_cost(&conn, &secrets, &req).unwrap();
        let addon_est =
            estimate_skill_cost_with_addons(&conn, &secrets, &req, Some(&addons)).unwrap();
        assert!(
            addon_est.prompt_tokens > base_est.prompt_tokens,
            "expected addon prompt tokens ({}) > base ({})",
            addon_est.prompt_tokens,
            base_est.prompt_tokens
        );
    }
}
