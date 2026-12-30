use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use minijinja::{Environment, UndefinedBehavior};

use crate::agents::manifest::{AgentDomain, AgentManifest, AgentMode};
use crate::error::{AppError, AppResult};

pub struct BuiltinAgentAsset {
    pub id: &'static str,
    pub yaml: &'static str,
    pub prompts: &'static [(&'static str, &'static str)],
}

pub const BUILTIN_AGENT_ASSETS: &[BuiltinAgentAsset] = &[
    BuiltinAgentAsset {
        id: "socratic-coach",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../agents/socratic-coach/agent.yaml"
        )),
        prompts: &[
            (
                "zh-CN",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/socratic-coach/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "en-US",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/socratic-coach/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    BuiltinAgentAsset {
        id: "feynman-examiner",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../agents/feynman-examiner/agent.yaml"
        )),
        prompts: &[
            (
                "zh-CN",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/feynman-examiner/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "en-US",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/feynman-examiner/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    // === P2 Learning Agent ===
    BuiltinAgentAsset {
        id: "misconception-diagnostician",
        yaml: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../agents/misconception-diagnostician/agent.yaml"
        )),
        prompts: &[
            (
                "zh-CN",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/misconception-diagnostician/prompts/zh-CN.md.j2"
                )),
            ),
            (
                "en-US",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../agents/misconception-diagnostician/prompts/en-US.md.j2"
                )),
            ),
        ],
    },
    // === End P2 Learning Agent ===
    BuiltinAgentAsset {
        id: "workspace-agent",
        yaml: include_str!("../../../../../agents/workspace-agent/agent.yaml"),
        prompts: &[
            ("zh-CN", include_str!("../../../../../agents/workspace-agent/prompts/zh-CN.md.j2")),
            ("en-US", include_str!("../../../../../agents/workspace-agent/prompts/en-US.md.j2")),
        ],
    },
];

static SHARED_BUILTIN_REGISTRY: OnceLock<AgentRegistry> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct AgentRegistry {
    order: Vec<String>,
    manifests: HashMap<String, AgentManifest>,
    compiled_prompts: Arc<Environment<'static>>,
}

impl Default for AgentRegistry {
    fn default() -> Self {
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Lenient);
        Self {
            order: Vec::new(),
            manifests: HashMap::new(),
            compiled_prompts: Arc::new(env),
        }
    }
}

impl AgentRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_builtin() -> AppResult<Self> {
        Self::from_assets(BUILTIN_AGENT_ASSETS)
    }

    pub fn shared() -> &'static Self {
        SHARED_BUILTIN_REGISTRY.get_or_init(|| {
            Self::try_builtin().expect("Built-in KnowStar agent manifests must be valid")
        })
    }

    pub fn builtin() -> Self {
        Self::shared().clone()
    }

    pub fn from_assets(assets: &[BuiltinAgentAsset]) -> AppResult<Self> {
        let mut registry = Self::new();
        for asset in assets {
            let prompts: HashMap<String, String> = asset
                .prompts
                .iter()
                .map(|&(locale, src)| (locale.to_string(), src.to_string()))
                .collect();
            let manifest = AgentManifest::parse_yaml_with_prompts(asset.yaml, prompts)?;
            if manifest.id != asset.id {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!(
                        "Embedded agent asset id '{}' does not match YAML id '{}'",
                        asset.id, manifest.id
                    ),
                ));
            }
            registry.register(manifest)?;
        }
        Ok(registry)
    }

    pub fn register(&mut self, manifest: AgentManifest) -> AppResult<()> {
        manifest.validate()?;
        let id = manifest.id.clone();
        if self.manifests.contains_key(&id) {
            return Err(AppError::new(
                "agent_manifest_duplicate",
                format!("Duplicate agent manifest id '{id}'"),
            ));
        }
        let env = Arc::make_mut(&mut self.compiled_prompts);
        for (locale, src) in &manifest.prompts {
            let tmpl_name = format!("{id}::{locale}");
            env.add_template_owned(tmpl_name, src.clone())
                .map_err(|e| {
                    AppError::new(
                        "agent_manifest_invalid",
                        format!("Agent '{id}' prompt '{locale}' failed Jinja parse: {e}"),
                    )
                })?;
        }
        self.order.push(id.clone());
        self.manifests.insert(id, manifest);
        Ok(())
    }

    pub fn render_prompt(
        &self,
        agent_id: &str,
        lang: &str,
        ctx: &serde_json::Value,
    ) -> AppResult<String> {
        let manifest = self.manifests.get(agent_id).ok_or_else(|| {
            AppError::new(
                "agent_not_found",
                format!("Unknown built-in agent '{agent_id}'"),
            )
        })?;
        let locale_key = if manifest.prompts.contains_key(lang) {
            Some(lang)
        } else {
            let normalized = if lang.to_ascii_lowercase().starts_with("zh") {
                "zh-CN"
            } else {
                "en-US"
            };
            if manifest.prompts.contains_key(normalized) {
                Some(normalized)
            } else if manifest.prompts.contains_key("en-US") {
                Some("en-US")
            } else if manifest.prompts.contains_key("zh-CN") {
                Some("zh-CN")
            } else {
                None
            }
        };
        if let Some(locale) = locale_key {
            let tmpl_name = format!("{}::{locale}", manifest.id);
            if let Ok(tmpl) = self.compiled_prompts.get_template(&tmpl_name) {
                return tmpl.render(ctx).map_err(|e| {
                    AppError::new(
                        "agent_prompt_render_failed",
                        format!(
                            "Failed to render prompt for agent '{}' ({lang}): {e}",
                            manifest.id
                        ),
                    )
                });
            }
        }
        manifest.render_prompt(lang, ctx)
    }

    pub fn get(&self, id: &str) -> Option<&AgentManifest> {
        self.manifests.get(id)
    }

    pub fn list(&self) -> Vec<&AgentManifest> {
        self.order
            .iter()
            .filter_map(|id| self.manifests.get(id))
            .collect()
    }

    pub fn list_by_domain(&self, domain: AgentDomain) -> Vec<&AgentManifest> {
        self.list()
            .into_iter()
            .filter(|m| m.domain == domain)
            .collect()
    }

    pub fn list_by_mode(&self, mode: AgentMode) -> Vec<&AgentManifest> {
        self.list()
            .into_iter()
            .filter(|m| m.mode == mode)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.manifests.len()
    }

    pub fn is_empty(&self) -> bool {
        self.manifests.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::settings::ModelRole;

    #[test]
    fn builtin_registry_parses_all_builtin_agents_and_prompts() {
        let registry = AgentRegistry::try_builtin().expect("builtin agents must parse");
        assert_eq!(registry.len(), 4);

        let ids: Vec<&str> = registry.list().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "socratic-coach",
                "feynman-examiner",
                // === P2 Learning Agent ===
                "misconception-diagnostician",
                "workspace-agent",
            ]
        );

        assert_eq!(registry.list_by_domain(AgentDomain::Learning).len(), 4);
        assert_eq!(registry.list_by_mode(AgentMode::Interactive).len(), 3);
        assert_eq!(registry.list_by_mode(AgentMode::Background).len(), 1);
        assert_eq!(registry.get("workspace-agent").unwrap().allowed_tools, ["workspace_propose"]);

        let ctx = json!({
            "state": { "phase": "diagnose", "hint_tier": 1, "attempts": 1, "probe_count": 1, "turn_count": 1 },
            "preHydratedContext": "Course context",
            "targetQuestion": "Derive backpropagation",
            "targetKnowledgePoint": "Chain Rule",
            "targetMistake": "Missed inner derivative of sin(x^2)",
            "learnerInput": "I think gradients multiply.",
        });

        for manifest in registry.list() {
            assert!(manifest.validate().is_ok(), "{}", manifest.id);
            assert!(manifest.budgets.max_turns > 0);
            assert!(manifest.budgets.max_tool_calls > 0);
            assert!(manifest.budgets.max_total_tokens > 0);
            for locale in ["zh-CN", "en-US"] {
                let rendered = manifest
                    .render_prompt(locale, &ctx)
                    .expect("prompt must render cleanly");
                assert!(
                    rendered.contains("<!-- SYSTEM -->") && rendered.contains("<!-- USER -->"),
                    "agent {} ({locale}) prompt must include SYSTEM and USER markers",
                    manifest.id
                );
            }
        }
    }

    #[test]
    fn builtin_agents_have_exact_expected_roles_modes_and_tool_allowlists() {
        let registry = AgentRegistry::builtin();

        let socratic = registry.get("socratic-coach").unwrap();
        assert_eq!(socratic.domain, AgentDomain::Learning);
        assert_eq!(socratic.mode, AgentMode::Interactive);
        assert_eq!(socratic.default_role, ModelRole::Main);
        assert_eq!(socratic.escalation_role, Some(ModelRole::Reasoner));
        assert_eq!(
            socratic.allowed_tools,
            vec![
                "rag_search_scope",
                "get_kp_mastery_and_prereqs",
                "log_scaffolding_session",
                "queue_variant_drill",
                "recall_agent_memories",
                "save_agent_memory",
            ]
        );
        assert!(socratic.state_machine.iter().any(|p| p.id == "hint_tier_4"));

        let feynman = registry.get("feynman-examiner").unwrap();
        assert_eq!(feynman.domain, AgentDomain::Learning);
        assert_eq!(feynman.mode, AgentMode::Interactive);
        assert_eq!(feynman.default_role, ModelRole::Main);
        assert_eq!(feynman.escalation_role, Some(ModelRole::Reasoner));
        assert_eq!(
            feynman.allowed_tools,
            vec![
                "rag_search_scope",
                "get_kp_ground_truth_chunks",
                "record_teachback_evidence",
                "create_gap_flashcards",
                "create_mistake_record",
                "recall_agent_memories",
                "save_agent_memory",
            ]
        );
    }

    #[test]
    fn feynman_examiner_renders_defense_mode_for_camel_and_snake_case_keys() {
        let feynman = AgentRegistry::builtin().get("feynman-examiner").unwrap().clone();
        for locale in ["zh-CN", "en-US"] {
            let camel = feynman
                .render_prompt(locale, &json!({ "state": { "defenseMode": true } }))
                .unwrap();
            let snake = feynman
                .render_prompt(locale, &json!({ "state": { "defense_mode": true } }))
                .unwrap();
            let disabled = feynman
                .render_prompt(locale, &json!({ "state": { "defenseMode": false } }))
                .unwrap();
            assert!(camel.contains("record_teachback_evidence") && camel.contains("defense_mode = true"));
            assert_eq!(camel, snake);
            assert!(!disabled.contains("defense_mode = true"));
        }
    }

    #[test]
    fn manifest_validation_rejects_empty_interactive_state_machine_and_zero_budget() {
        let mut manifest = AgentRegistry::builtin()
            .get("socratic-coach")
            .unwrap()
            .clone();
        manifest.state_machine.clear();
        assert_eq!(
            manifest.validate().unwrap_err().code,
            "agent_manifest_invalid"
        );

        let mut manifest2 = AgentRegistry::builtin()
            .get("socratic-coach")
            .unwrap()
            .clone();
        manifest2.budgets.max_tool_calls = 0;
        assert_eq!(
            manifest2.validate().unwrap_err().code,
            "agent_manifest_invalid"
        );
    }

    // === P2 Learning Agent ===
    #[test]
    fn misconception_diagnostician_manifest_has_expected_phases_roles_and_tools() {
        let registry = AgentRegistry::builtin();
        let diag = registry
            .get("misconception-diagnostician")
            .expect("misconception-diagnostician must be registered");
        assert_eq!(diag.domain, AgentDomain::Learning);
        assert_eq!(diag.mode, AgentMode::Interactive);
        assert_eq!(diag.default_role, ModelRole::Main);
        assert_eq!(diag.escalation_role, Some(ModelRole::Reasoner));
        assert_eq!(
            diag.allowed_tools,
            vec![
                "rag_search_scope",
                "get_kp_mastery_and_prereqs",
                "list_past_mistakes_for_kp",
                "update_mistake_root_cause",
                "queue_variant_drill",
                "create_gap_flashcards",
                "resolve_mistake_guarded",
                "recall_agent_memories",
                "save_agent_memory",
            ]
        );
        let phase_ids: Vec<&str> = diag.state_machine.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            phase_ids,
            vec![
                "elicit_reasoning",
                "diagnose_root_cause",
                "trace_prereq",
                "refutation_repair",
                "gate_with_variant",
                "conclude",
            ]
        );
        assert!(diag.state_machine.last().unwrap().terminal);
    }
    // === End P2 Learning Agent ===

    #[test]
    fn shared_registry_and_precompiled_prompts_match_try_builtin_with_speedup() {
        use std::time::Instant;

        // Warm shared OnceLock once
        let shared_a = AgentRegistry::shared();
        let shared_b = AgentRegistry::shared();
        assert!(std::ptr::eq(shared_a, shared_b));

        let fresh = AgentRegistry::try_builtin().expect("try_builtin");
        assert_eq!(shared_a.len(), fresh.len());
        assert_eq!(
            shared_a.list().iter().map(|m| &m.id).collect::<Vec<_>>(),
            fresh.list().iter().map(|m| &m.id).collect::<Vec<_>>()
        );

        let ctx = json!({
            "state": { "phase": "diagnose", "hint_tier": 1, "attempts": 1, "probe_count": 1, "turn_count": 1 },
            "preHydratedContext": "Course context",
            "targetQuestion": "Derive backpropagation",
            "targetKnowledgePoint": "Chain Rule",
            "targetMistake": "Missed inner derivative",
            "learnerInput": "I think gradients multiply.",
        });

        for manifest in fresh.list() {
            for locale in ["zh-CN", "en-US", "zh", "en", "fr-FR"] {
                let expected = manifest.render_prompt(locale, &ctx).unwrap();
                let actual = shared_a.render_prompt(&manifest.id, locale, &ctx).unwrap();
                assert_eq!(
                    actual, expected,
                    "precompiled render_prompt parity mismatch for {} ({locale})",
                    manifest.id
                );
            }
        }

        let t0 = Instant::now();
        for _ in 0..10 {
            let reg = AgentRegistry::try_builtin().unwrap();
            for m in reg.list() {
                let _ = m.render_prompt("en-US", &ctx).unwrap();
            }
        }
        let uncached_us = t0.elapsed().as_micros();

        let t1 = Instant::now();
        for _ in 0..10 {
            let reg = AgentRegistry::shared();
            for m in reg.list() {
                let _ = reg.render_prompt(&m.id, "en-US", &ctx).unwrap();
            }
        }
        let cached_us = t1.elapsed().as_micros();

        eprintln!(
            "[R2 AgentRegistry Bench] 10x uncached={}us cached={}us",
            uncached_us, cached_us
        );
        assert!(cached_us < uncached_us);
    }
}
