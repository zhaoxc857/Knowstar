use std::collections::HashMap;

use rusqlite::Connection;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::providers;
use crate::settings::{self, ModelRole};
use crate::skills::executor::{
    ResolvedRoleTarget, build_paper_map_items, parse_model_role, plan_section_batches,
    resolve_role_target, resolve_scope_context_with_options_and_papers,
};
use crate::skills::loader::{SkillStepDef, StepKind, get_skill_bundle, resolve_addon_skill_guidance};
use crate::skills::template::{eval_when, resolve_out_lang};
use crate::tasks::types::{CostEstimate, RunSkillRequest};

fn is_fact_check_step_id(id: &str) -> bool {
    matches!(id, "check" | "fact_check")
}

fn skill_has_fact_check_step(steps: &[SkillStepDef]) -> bool {
    steps.iter().any(|s| {
        is_fact_check_step_id(&s.id)
            || (matches!(s.step_use, StepKind::Map | StepKind::Parallel)
                && skill_has_fact_check_step(&s.steps))
    })
}

fn step_is_active_for_detail(
    env: &minijinja::Environment<'_>,
    when_expr: Option<&str>,
    detail_ctx: &serde_json::Value,
) -> bool {
    match when_expr {
        Some(expr) => eval_when(env, expr, detail_ctx).unwrap_or(true),
        None => true,
    }
}

fn is_deepseek_target(target: &ResolvedRoleTarget) -> bool {
    target.config.kind.as_str() == "deepseek"
        || target.model.to_ascii_lowercase().contains("deepseek")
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
        matches!(skill.definition.stage.as_str(), "mistakes" | "review" | "research")
            && skill.definition.id != "ks.review.study-guide";
    let scope = resolve_scope_context_with_options_and_papers(
        conn,
        &req.scope_kind,
        &req.scope_id,
        req.section_ids.as_deref(),
        allow_empty_materials,
        paper_ids,
    )?;
    if skill.definition.id == "ks.research.compare-matrix"
        && !(2..=50).contains(&scope.paper_ids.len())
    {
        return Err(AppError::invalid_input(format!(
            "ks.research.compare-matrix requires 2 to 50 selected papers (got {})",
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

    let uses_v2_dag = skill.definition.steps.iter().any(|s| {
        matches!(
            s.step_use,
            StepKind::Parallel | StepKind::Checkpoint | StepKind::AgentLoop
        ) || (s.step_use == StepKind::Map && s.over.as_deref() == Some("papers"))
            || (s.step_use == StepKind::Reduce
                && s.with.get("mode").and_then(|v| v.as_str()) == Some("llm_synthesize"))
    });

    if uses_v2_dag {
        let now = now_millis();
        let when_env = minijinja::Environment::new();
        let detail_ctx = serde_json::json!({ "detail": detail });

        let mut step_count = 0usize;
        let mut total_prompt = 0u64;
        let mut total_completion = 0u64;
        let mut total_cost = 0.0f64;
        let mut used_roles: Vec<String> = Vec::new();
        let mut used_models: Vec<String> = Vec::new();
        let mut is_deepseek = false;
        let mut map_out_tokens: HashMap<String, u64> = HashMap::new();
        let mut parallel_out_tokens: HashMap<String, u64> = HashMap::new();

        let mut record_call = |role_raw: Option<&str>,
                               step_id: &str,
                               base_prompt: u64,
                               completion: u64|
         -> AppResult<()> {
            let role_req = parse_model_role(role_raw).unwrap_or(ModelRole::Main);
            let target = resolve_role_target(conn, secrets, role_req)?;
            let addon_extra = if is_fact_check_step_id(step_id) {
                0
            } else {
                addon_tokens_per_call
            };
            let prompt = base_prompt + addon_extra;
            total_prompt += prompt;
            total_completion += completion;
            total_cost += providers::estimate_usage_cost_cny(
                Some(target.config.kind.as_str()),
                &target.model,
                prompt,
                completion,
                now,
            );
            if is_deepseek_target(&target) {
                is_deepseek = true;
            }
            let r_str = target.role.as_str().to_string();
            if !used_roles.contains(&r_str) {
                used_roles.push(r_str);
            }
            if !used_models.contains(&target.model) {
                used_models.push(target.model);
            }
            Ok(())
        };

        for step in &skill.definition.steps {
            if !step_is_active_for_detail(&when_env, step.when.as_deref(), &detail_ctx) {
                continue;
            }
            match step.step_use {
                StepKind::Map => {
                    let over = step.over.as_deref().unwrap_or("sections");
                    let items = if over == "papers" {
                        build_paper_map_items(conn, &scope)?
                    } else if over == "batches" {
                        let max_tokens = step
                            .with
                            .get("max_batch_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(20_000) as usize;
                        plan_section_batches(&scope.sections, max_tokens)
                    } else {
                        scope.sections.clone()
                    };
                    let mut out_sum = 0u64;
                    for item in &items {
                        let item_ctx = (item.est_tokens as u64).clamp(350, 6_000);
                        for sub in &step.steps {
                            if !step_is_active_for_detail(&when_env, sub.when.as_deref(), &detail_ctx) {
                                continue;
                            }
                            step_count += 1;
                            if sub.step_use == StepKind::Llm {
                                let p = item_ctx + 400;
                                let c = ((item_ctx as f64) * 0.25).ceil().clamp(280.0, 900.0) as u64;
                                record_call(sub.role.as_deref(), &sub.id, p, c)?;
                                out_sum += c;
                            }
                        }
                    }
                    map_out_tokens.insert(step.id.clone(), out_sum);
                }
                StepKind::Reduce => {
                    step_count += 1;
                    let mode = step
                        .with
                        .get("mode")
                        .and_then(|v| v.as_str())
                        .unwrap_or("concat");
                    if mode == "llm_synthesize" {
                        let from_id = step.with.get("from").and_then(|v| v.as_str()).unwrap_or("");
                        let mapped_in = map_out_tokens
                            .get(from_id)
                            .copied()
                            .unwrap_or(content_tokens);
                        let item_count = scope
                            .paper_ids
                            .len()
                            .max(scope.sections.len())
                            .max(1) as u64;
                        let p = mapped_in + 600;
                        let c = match detail.as_str() {
                            "brief" => (item_count * 180).max(500),
                            "deep" => (item_count * 450).max(1_400),
                            _ => (item_count * 300).max(900),
                        };
                        record_call(step.role.as_deref(), &step.id, p, c)?;
                    }
                }
                StepKind::Parallel => {
                    let mut branch_out_sum = 0u64;
                    for branch in &step.steps {
                        if !step_is_active_for_detail(&when_env, branch.when.as_deref(), &detail_ctx) {
                            continue;
                        }
                        step_count += 1;
                        if branch.step_use == StepKind::Llm {
                            let p = content_tokens + 450;
                            let c = ((content_tokens as f64) * 0.45)
                                .ceil()
                                .clamp(450.0, 1_800.0) as u64;
                            record_call(branch.role.as_deref(), &branch.id, p, c)?;
                            branch_out_sum += c;
                        }
                    }
                    parallel_out_tokens.insert(step.id.clone(), branch_out_sum);
                }
                StepKind::Llm => {
                    step_count += 1;
                    let (p, c) = if is_fact_check_step_id(&step.id) {
                        let evidence = map_out_tokens
                            .values()
                            .sum::<u64>()
                            .max(content_tokens);
                        let draft_est = (evidence / 2).max(600);
                        (evidence + draft_est + 500, draft_est.max(800))
                    } else if !parallel_out_tokens.is_empty() {
                        let branch_sum: u64 = parallel_out_tokens.values().sum();
                        let p = content_tokens.min(8_000) + branch_sum + 550;
                        let c = ((branch_sum as f64) * 0.65).ceil().max(900.0) as u64;
                        (p, c)
                    } else {
                        let (out_ratio, min_out) = match detail.as_str() {
                            "brief" => (0.35, 350u64),
                            "deep" => (0.95, 900u64),
                            _ => (0.65, 600u64),
                        };
                        (
                            content_tokens + 450,
                            ((content_tokens as f64) * out_ratio).ceil() as u64 + min_out,
                        )
                    };
                    record_call(step.role.as_deref(), &step.id, p, c)?;
                }
                StepKind::Retrieve
                | StepKind::Validate
                | StepKind::Render
                | StepKind::Vision
                | StepKind::Checkpoint => {
                    step_count += 1;
                }
                StepKind::AgentLoop => {
                    step_count += 1;
                    let agent_manifest = step
                        .with
                        .get("agent")
                        .or_else(|| step.with.get("agentId"))
                        .or_else(|| step.with.get("agent_id"))
                        .and_then(|v| v.as_str())
                        .and_then(|id| {
                            crate::agents::AgentRegistry::builtin()
                                .get(id.trim())
                                .cloned()
                        });
                    let effective_role = step.role.as_deref().or_else(|| {
                        agent_manifest
                            .as_ref()
                            .map(|m| m.default_role.as_str())
                    });
                    let max_turns = step
                        .with
                        .get("maxTurns")
                        .or_else(|| step.with.get("max_turns"))
                        .and_then(|v| v.as_u64())
                        .or_else(|| {
                            agent_manifest
                                .as_ref()
                                .map(|m| m.budgets.max_turns as u64)
                        })
                        .unwrap_or(3)
                        .clamp(1, 4);
                    record_call(
                        effective_role,
                        &step.id,
                        content_tokens.min(12_000) + 600 * max_turns,
                        450 * max_turns,
                    )?;
                }
            }
        }

        let role_used = if used_roles.is_empty() {
            main_target.role.as_str().to_string()
        } else {
            used_roles.join("+")
        };
        let model_used = if used_models.is_empty() {
            main_target.model
        } else {
            used_models.join("+")
        };

        return Ok(CostEstimate {
            prompt_tokens: total_prompt,
            completion_tokens: total_completion,
            estimated_cost_cny: total_cost,
            currency: "CNY".to_string(),
            step_count,
            role_used,
            model_used,
            is_deepseek_pricing: is_deepseek,
        });
    }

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

    #[test]
    fn estimator_recognizes_check_step_alias_and_estimates_parallel_and_map_papers_dags() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        crate::skills::seed_research_skills(&conn).unwrap();
        crate::skills::seed_community_skills(&conn).unwrap();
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
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Fast,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "gpt-4o-mini".to_string(),
            },
        );
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "gpt-4o".to_string(),
            },
        );
        roles.insert(
            ModelRole::Reasoner,
            ModelRef {
                provider_id: prov.id,
                model: "o4-mini".to_string(),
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

        // 1. Verify lecture-notes `id: check` is recognized as a fact-check step
        let ln_bundle = get_skill_bundle(&conn, "ks.learn.lecture-notes").unwrap();
        assert!(
            skill_has_fact_check_step(&ln_bundle.definition.steps),
            "expected lecture-notes 'check' step to be recognized as fact-check"
        );

        // 2. Peer-review standard (single-pass reasoner) vs deep (3-persona parallel + meta-review)
        let paper = crate::research::research_paper_create(
            &conn,
            crate::research::PaperCreateInput {
                title: "Scaling Laws for Neural Language Models".to_string(),
                authors: Some(vec!["Jared Kaplan".to_string()]),
                year: Some(2020),
                abstract_text: Some("We study empirical scaling laws for language model performance.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let std_est = estimate_skill_cost(
            &conn,
            &secrets,
            &RunSkillRequest {
                skill_id: "ks.research.peer-review".to_string(),
                scope_kind: "paper".to_string(),
                scope_id: paper.id.clone(),
                section_ids: None,
                detail: Some("standard".to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();
        let deep_est = estimate_skill_cost(
            &conn,
            &secrets,
            &RunSkillRequest {
                skill_id: "ks.research.peer-review".to_string(),
                scope_kind: "paper".to_string(),
                scope_id: paper.id.clone(),
                section_ids: None,
                detail: Some("deep".to_string()),
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
        )
        .unwrap();

        assert_eq!(std_est.step_count, 2); // ctx + review
        assert_eq!(std_est.role_used, "reasoner");
        assert!(std_est.estimated_cost_cny > 0.0, "OpenAI o4-mini cost should be non-zero");

        assert_eq!(deep_est.step_count, 5); // ctx + 3 parallel critics + meta_review
        assert_eq!(deep_est.role_used, "main+reasoner");
        assert!(deep_est.prompt_tokens > std_est.prompt_tokens * 2);
        assert!(deep_est.estimated_cost_cny > std_est.estimated_cost_cny * 2.0);

        // 3. Compare-matrix supports up to 50 papers (lifted from 12) and uses fast+main Map-Reduce
        let proj = crate::research::research_project_upsert(
            &conn,
            crate::research::ResearchProjectInput {
                id: None,
                title: "LLM Scaling Survey".to_string(),
                description: None,
                field: None,
                tags: None,
                status: None,
            },
        )
        .unwrap();
        let mut paper_ids = Vec::new();
        for i in 0..15 {
            let p = crate::research::research_paper_create(
                &conn,
                crate::research::PaperCreateInput {
                    project_id: Some(proj.id.clone()),
                    title: format!("Paper {i}"),
                    year: Some(2024),
                    abstract_text: Some(format!("Abstract for paper {i}.")),
                    ..Default::default()
                },
            )
            .unwrap();
            paper_ids.push(p.id);
        }

        let cm_est = estimate_skill_cost_with_addons_and_papers(
            &conn,
            &secrets,
            &RunSkillRequest {
                skill_id: "ks.research.compare-matrix".to_string(),
                scope_kind: "research_project".to_string(),
                scope_id: proj.id,
                section_ids: None,
                detail: None,
                out_lang: Some("en-US".to_string()),
                custom_prompt: None,
                title: None,
            },
            None,
            Some(&paper_ids),
        )
        .unwrap();
        // 15 papers * (ctx + extract) + 1 reduce = 31 steps
        assert_eq!(cm_est.step_count, 31);
        assert_eq!(cm_est.role_used, "fast+main");
        assert!(cm_est.estimated_cost_cny > 0.0);
    }
}
