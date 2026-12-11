use std::collections::{HashMap, HashSet};

use minijinja::{Environment, UndefinedBehavior};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::settings::ModelRole;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentDomain {
    Learning,
    Research,
}

impl AgentDomain {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Learning => "learning",
            Self::Research => "research",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    Interactive,
    Background,
}

impl AgentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Background => "background",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    #[serde(rename = "zh-CN")]
    pub zh_cn: String,
    #[serde(rename = "en-US")]
    pub en_us: String,
}

impl LocalizedText {
    pub fn resolve(&self, lang: &str) -> &str {
        if lang.to_ascii_lowercase().starts_with("zh") {
            &self.zh_cn
        } else {
            &self.en_us
        }
    }

    pub fn is_valid(&self) -> bool {
        !self.zh_cn.trim().is_empty() && !self.en_us.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPhaseSpec {
    pub id: String,
    pub title: LocalizedText,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub allowed_transitions: Vec<String>,
    #[serde(default)]
    pub requires_hitl_checkpoint: bool,
    #[serde(default)]
    pub terminal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBudgets {
    pub max_turns: u32,
    pub max_tool_calls: u32,
    pub max_total_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentManifest {
    pub id: String,
    pub version: String,
    pub domain: AgentDomain,
    pub mode: AgentMode,
    pub name: LocalizedText,
    pub description: LocalizedText,
    pub default_role: ModelRole,
    #[serde(default)]
    pub escalation_role: Option<ModelRole>,
    #[serde(default)]
    pub pre_hydrators: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub state_machine: Vec<AgentPhaseSpec>,
    pub budgets: AgentBudgets,
    #[serde(default)]
    pub prompts: HashMap<String, String>,
}

/// Returns true if a tool name denotes a manuscript/prose writing or editing capability.
/// Used to enforce adversarial isolation on read/verify-only agents such as `claim-citation-auditor`.
pub fn is_prose_write_tool(tool_name: &str) -> bool {
    let lower = tool_name.trim().to_ascii_lowercase();
    const FORBIDDEN_EXACT: &[&str] = &[
        "propose_section_draft",
        "upsert_manuscript_section",
        "update_manuscript_section",
        "delete_manuscript_section",
    ];
    const FORBIDDEN_PREFIXES: &[&str] = &[
        "write_",
        "edit_",
        "rewrite_",
        "draft_",
        "patch_manuscript",
        "update_manuscript",
        "save_manuscript",
        "upsert_manuscript",
        "modify_manuscript",
        "append_manuscript",
        "delete_manuscript",
    ];
    FORBIDDEN_EXACT.contains(&lower.as_str())
        || FORBIDDEN_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        || lower.contains("write_prose")
        || lower.contains("edit_prose")
        || lower.contains("manuscript_write")
        || lower.contains("manuscript_edit")
}

/// Returns true if a tool mutates agent memory or research/learning blackboard state
/// beyond the isolated auditor's sole allowed structured audit sink (`record_claim_audit`).
pub fn is_auditor_forbidden_tool(tool_name: &str) -> bool {
    if is_prose_write_tool(tool_name) {
        return true;
    }
    let lower = tool_name.trim().to_ascii_lowercase();
    const FORBIDDEN_STATE_MUTATION_EXACT: &[&str] = &[
        "propose_section_draft",
        "save_agent_memory",
        "upsert_agent_memory",
        "update_agent_memory",
        "delete_agent_memory",
        "propose_charter_patch",
        "upsert_dataset_spec",
        "upsert_experiment_plan",
        "record_screening_candidate",
    ];
    FORBIDDEN_STATE_MUTATION_EXACT.contains(&lower.as_str())
        || lower.starts_with("propose_section")
        || lower.contains("section_draft")
        || lower.starts_with("save_memory")
        || lower.starts_with("write_memory")
        || lower.starts_with("upsert_memory")
        || lower.starts_with("delete_memory")
        || lower.contains("agent_memory_write")
}

impl AgentManifest {
    pub fn parse_yaml_with_prompts(
        yaml_src: &str,
        prompts: HashMap<String, String>,
    ) -> AppResult<Self> {
        let mut manifest: Self = serde_yaml_ng::from_str(yaml_src).map_err(|e| {
            AppError::new(
                "agent_manifest_invalid",
                format!("Failed to parse agent manifest YAML: {e}"),
            )
        })?;
        for (k, v) in prompts {
            manifest.prompts.insert(k, v);
        }
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> AppResult<()> {
        let id = self.id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Invalid agent id '{}': expected lowercase slug", self.id),
            ));
        }

        if self.version.trim().is_empty() {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' has empty version"),
            ));
        }

        if !self.name.is_valid() {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' must specify non-empty zh-CN and en-US name"),
            ));
        }

        if !self.description.is_valid() {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' must specify non-empty zh-CN and en-US description"),
            ));
        }

        if self.budgets.max_turns == 0
            || self.budgets.max_tool_calls == 0
            || self.budgets.max_total_tokens == 0
        {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' budgets must all be > 0"),
            ));
        }

        let mut seen_tools = HashSet::new();
        for tool in &self.allowed_tools {
            let trimmed = tool.trim();
            if trimmed.is_empty() {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' contains an empty allowed_tools entry"),
                ));
            }
            if !seen_tools.insert(trimmed) {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' contains duplicate allowed tool '{trimmed}'"),
                ));
            }
        }

        if id == "claim-citation-auditor"
            && let Some(forbidden) = self
                .allowed_tools
                .iter()
                .find(|tool| is_auditor_forbidden_tool(tool))
        {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!(
                    "Isolated auditor agent '{id}' must not hold prose/memory-write tool '{forbidden}'"
                ),
            ));
        }

        if self.state_machine.is_empty() {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' must define at least one state_machine phase"),
            ));
        }

        let mut phase_ids = HashSet::new();
        let mut has_terminal = false;
        for phase in &self.state_machine {
            let pid = phase.id.trim();
            if pid.is_empty() {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' has a state_machine phase with empty id"),
                ));
            }
            if !phase.title.is_valid() {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' phase '{pid}' must have zh-CN and en-US titles"),
                ));
            }
            if !phase_ids.insert(pid) {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' has duplicate phase id '{pid}'"),
                ));
            }
            if phase.terminal {
                has_terminal = true;
            }
        }

        if !has_terminal {
            return Err(AppError::new(
                "agent_manifest_invalid",
                format!("Agent '{id}' must declare at least one terminal phase"),
            ));
        }

        for phase in &self.state_machine {
            for target in &phase.allowed_transitions {
                if !phase_ids.contains(target.as_str()) {
                    return Err(AppError::new(
                        "agent_manifest_invalid",
                        format!(
                            "Agent '{id}' phase '{}' references unknown transition target '{target}'",
                            phase.id
                        ),
                    ));
                }
            }
        }

        for required_locale in ["zh-CN", "en-US"] {
            let src = self.prompts.get(required_locale).ok_or_else(|| {
                AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' is missing required prompt '{required_locale}'"),
                )
            })?;
            if src.trim().is_empty() {
                return Err(AppError::new(
                    "agent_manifest_invalid",
                    format!("Agent '{id}' prompt '{required_locale}' is empty"),
                ));
            }
        }

        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Lenient);
        for (name, src) in &self.prompts {
            env.add_template_owned(name.clone(), src.clone())
                .map_err(|e| {
                    AppError::new(
                        "agent_manifest_invalid",
                        format!("Agent '{id}' prompt '{name}' failed Jinja parse: {e}"),
                    )
                })?;
        }

        Ok(())
    }

    pub fn prompt_for_lang(&self, lang: &str) -> Option<&str> {
        if let Some(exact) = self.prompts.get(lang) {
            return Some(exact.as_str());
        }
        let normalized = if lang.to_ascii_lowercase().starts_with("zh") {
            "zh-CN"
        } else {
            "en-US"
        };
        self.prompts
            .get(normalized)
            .or_else(|| self.prompts.get("en-US"))
            .or_else(|| self.prompts.get("zh-CN"))
            .map(String::as_str)
    }

    pub fn render_prompt(&self, lang: &str, ctx: &serde_json::Value) -> AppResult<String> {
        let src = self.prompt_for_lang(lang).ok_or_else(|| {
            AppError::new(
                "agent_prompt_missing",
                format!("No prompt template found for agent '{}' ({lang})", self.id),
            )
        })?;
        let mut env = Environment::new();
        env.set_undefined_behavior(UndefinedBehavior::Lenient);
        env.render_str(src, ctx).map_err(|e| {
            AppError::new(
                "agent_prompt_render_failed",
                format!(
                    "Failed to render prompt for agent '{}' ({lang}): {e}",
                    self.id
                ),
            )
        })
    }

    pub fn initial_phase(&self) -> Option<&AgentPhaseSpec> {
        self.state_machine.first()
    }

    pub fn allows_tool(&self, tool_name: &str) -> bool {
        self.allowed_tools.iter().any(|t| t == tool_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::AgentRegistry;

    #[test]
    fn prose_and_memory_write_guards_reject_propose_section_draft_and_save_agent_memory_on_auditor() {
        assert!(is_prose_write_tool("propose_section_draft"));
        assert!(is_prose_write_tool("  PROPOSE_SECTION_DRAFT  "));
        assert!(is_prose_write_tool("write_manuscript_section"));
        assert!(!is_prose_write_tool("record_claim_audit"));
        assert!(!is_prose_write_tool("verify_doi_metadata"));

        assert!(is_auditor_forbidden_tool("propose_section_draft"));
        assert!(is_auditor_forbidden_tool("  PROPOSE_SECTION_DRAFT  "));
        assert!(is_auditor_forbidden_tool("save_agent_memory"));
        assert!(is_auditor_forbidden_tool("propose_charter_patch"));
        assert!(is_auditor_forbidden_tool("upsert_dataset_spec"));
        assert!(!is_auditor_forbidden_tool("record_claim_audit"));

        for forbidden in ["propose_section_draft", "save_agent_memory"] {
            let mut auditor = AgentRegistry::builtin()
                .get("claim-citation-auditor")
                .expect("auditor manifest")
                .clone();
            auditor.allowed_tools.push(forbidden.to_string());
            let err = auditor
                .validate()
                .expect_err("auditor must reject prose/memory mutation tool");
            assert_eq!(err.code, "agent_manifest_invalid");
            assert!(
                err.message.contains(forbidden),
                "expected error mentioning '{forbidden}', got: {}",
                err.message
            );
        }
    }
}
