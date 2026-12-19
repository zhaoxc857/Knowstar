use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::rag::chunker::estimate_tokens;
use crate::skills::community::COMMUNITY_SKILLS;
use crate::skills::registry::{BUILTIN_SKILLS, builtin_templates_map};
use crate::skills::research_registry::{RESEARCH_SKILLS, research_templates_map};
use crate::skills::template::{build_jinja_env, render_inline_template};

pub const MAX_ADDON_SKILLS: usize = 4;
pub const MAX_ADDON_CHARS_PER_SKILL: usize = 6_000;
pub const MAX_ADDON_CHARS_TOTAL: usize = 16_000;
pub const MAX_SKILL_MD_BYTES: usize = 512 * 1024;
pub const MAX_DEFINITION_YAML_BYTES: usize = 256 * 1024;
pub const MAX_PROMPT_TEMPLATES_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_STEP_NESTING_DEPTH: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Retrieve,
    Llm,
    Map,
    Reduce,
    Parallel,
    Validate,
    Render,
    Vision,
    Checkpoint,
    AgentLoop,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retrieve => "retrieve",
            Self::Llm => "llm",
            Self::Map => "map",
            Self::Reduce => "reduce",
            Self::Parallel => "parallel",
            Self::Validate => "validate",
            Self::Render => "render",
            Self::Vision => "vision",
            Self::Checkpoint => "checkpoint",
            Self::AgentLoop => "agent_loop",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillParamDef {
    #[serde(rename = "type")]
    pub param_type: String,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillStepOutput {
    #[serde(default = "default_output_format")]
    pub format: String,
    #[serde(default)]
    pub schema: Option<String>,
}

fn default_output_format() -> String {
    "text".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillStepDef {
    pub id: String,
    #[serde(rename = "use")]
    pub step_use: StepKind,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub with: serde_json::Value,
    #[serde(default)]
    pub output: Option<SkillStepOutput>,
    #[serde(default)]
    pub over: Option<String>,
    #[serde(default)]
    pub steps: Vec<SkillStepDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillOutputDef {
    #[serde(rename = "type")]
    pub output_type: String,
    pub from: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillDefinition {
    pub id: String,
    pub version: String,
    pub name: HashMap<String, String>,
    pub description: HashMap<String, String>,
    pub stage: String,
    pub scope: Vec<String>,
    #[serde(default)]
    pub params: HashMap<String, SkillParamDef>,
    pub steps: Vec<SkillStepDef>,
    pub output: SkillOutputDef,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillAttribution {
    pub repo: String,
    pub repo_url: String,
    pub url: String,
    pub stars: u64,
    pub stars_verified_at: String,
    pub license: String,
    pub author: String,
    pub commit_sha: String,
    pub category: String,
    pub path: String,
    pub adapted_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillView {
    pub id: String,
    pub version: String,
    pub source: String,
    pub stage: String,
    pub scope: Vec<String>,
    pub name: HashMap<String, String>,
    pub description: HashMap<String, String>,
    pub params: serde_json::Value,
    pub enabled: bool,
    pub output_type: String,
    #[serde(default)]
    pub attribution: Option<SkillAttribution>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDetail {
    pub id: String,
    pub version: String,
    pub source: String,
    pub stage: String,
    pub scope: Vec<String>,
    pub name: HashMap<String, String>,
    pub description: HashMap<String, String>,
    pub params: serde_json::Value,
    pub enabled: bool,
    pub output_type: String,
    #[serde(default)]
    pub attribution: Option<SkillAttribution>,
    pub definition_yaml: String,
    pub steps: Vec<SkillStepDef>,
    pub output: SkillOutputDef,
    pub prompt_templates: HashMap<String, String>,
    pub skill_md: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCustomSkillInput {
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub scope: Option<Vec<String>>,
    #[serde(default)]
    pub name: Option<HashMap<String, String>>,
    #[serde(default)]
    pub description: Option<HashMap<String, String>>,
    #[serde(default)]
    pub detail_enabled: Option<bool>,
    #[serde(default)]
    pub output_type: Option<String>,
    #[serde(default)]
    pub definition_yaml: Option<String>,
    #[serde(default)]
    pub prompt_templates: HashMap<String, String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub skill_md: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillImportMdOptions {
    #[serde(default)]
    pub stage_override: Option<String>,
    #[serde(default)]
    pub scope_override: Option<Vec<String>>,
    #[serde(default)]
    pub overwrite: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct LoadedSkill {
    pub row_id: String,
    pub definition: SkillDefinition,
    pub source: String,
    pub templates: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAddonGuidance {
    pub skill_ids: Vec<String>,
    pub guidance: String,
    pub est_tokens: u64,
}

fn parse_attribution_json(raw: Option<&str>) -> Option<SkillAttribution> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str::<SkillAttribution>(s).ok())
}

fn default_document_output_rules() -> &'static str {
    "KnowStar Output Rules:\n\
     - Write the response in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
     - Ground factual claims in the provided source context and attach inline citations `[[cite:<chunkId>|p.<page>]]` outside math delimiters, copied verbatim from `[chunk:<chunkId>|p.<page>]`.\n\
     - Format inline math with `$...$` and display math with blank-line-separated `$$...$$` (never `\\(...\\)` or `\\[...\\]`)."
}

fn neutralize_prompt_markers(input: &str) -> String {
    input
        .replace("<!-- KS_USER -->", "<!-- USER -->")
        .replace("<!-- KS_SYSTEM -->", "<!-- SYSTEM -->")
}

fn wrap_skill_md_prompt_template(body: &str, output_rules: &str) -> String {
    let neutralized_body = neutralize_prompt_markers(body.trim());
    let safe_body = escape_jinja_endraw(&neutralized_body);
    format!(
        "<!-- KS_SYSTEM -->\n\
         {{% raw %}}{safe_body}{{% endraw %}}\n\n\
         {output_rules}\n\n\
         <!-- KS_USER -->\n\
         Source context:\n\
         {{{{ ctx.output.formattedContext }}}}\n\n\
         {{% if custom_prompt %}}\n\
         Additional user instructions:\n\
         {{{{ custom_prompt }}}}\n\
         {{% endif %}}\n"
    )
}

fn summarize_addon_skill_body(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    if max_chars < 600 {
        return truncate_chars(input, max_chars);
    }

    // Split into logical markdown blocks starting at `\n## ` or `\n### ` boundaries.
    let mut blocks: Vec<&str> = Vec::new();
    let mut start = 0usize;
    for (idx, _) in input.match_indices("\n##") {
        let after = &input[idx + 3..];
        if after.starts_with(' ') || after.starts_with("# ") {
            let seg = input[start..idx].trim();
            if !seg.is_empty() {
                blocks.push(seg);
            }
            start = idx + 1;
        }
    }
    let last_seg = input[start..].trim();
    if !last_seg.is_empty() {
        blocks.push(last_seg);
    }

    if blocks.len() <= 2 {
        let tail_budget = (max_chars / 3).min(1_600);
        let marker = "\n\n[... middle examples omitted ...]\n\n";
        let head_budget = max_chars.saturating_sub(tail_budget + marker.chars().count());
        let total = input.chars().count();
        let head: String = input.chars().take(head_budget).collect();
        let tail: String = input
            .chars()
            .skip(total.saturating_sub(tail_budget))
            .collect();
        return format!("{}{marker}{}", head.trim_end(), tail.trim_start());
    }

    let is_low_signal_tail = |blk: &str| -> bool {
        let first_line = blk.lines().next().unwrap_or("").trim().to_ascii_lowercase();
        first_line.starts_with("## source")
            || first_line.starts_with("## license")
            || first_line.starts_with("## references")
            || first_line.starts_with("## 信息来源")
            || first_line.starts_with("## 来源")
    };
    let is_priority_tail = |blk: &str| -> bool {
        let first_line = blk.lines().next().unwrap_or("").trim().to_ascii_lowercase();
        first_line.contains("output format")
            || first_line.contains("writing the prompts")
            || first_line.contains("when not to")
            || first_line.contains("checklist")
            || first_line.contains("summary")
            || first_line.contains("what to return")
            || first_line.contains("输出")
            || first_line.contains("清单")
            || first_line.contains("何时不")
            || first_line.contains("检查")
    };

    let tail_budget = (max_chars * 32 / 100).min(2_000);
    let mut tail_indices: Vec<usize> = Vec::new();
    let mut tail_chars = 0usize;
    for idx in (1..blocks.len()).rev() {
        let blk = blocks[idx];
        if tail_indices.is_empty() && is_low_signal_tail(blk) {
            continue;
        }
        let b_len = blk.chars().count();
        let sep = if tail_indices.is_empty() { 0 } else { 2 };
        if tail_chars + sep + b_len <= tail_budget {
            tail_indices.push(idx);
            tail_chars += sep + b_len;
            if tail_indices.len() >= 2 && !is_priority_tail(blocks[idx.saturating_sub(1)]) {
                break;
            }
        } else if tail_indices.is_empty() {
            tail_indices.push(idx);
            break;
        } else {
            break;
        }
    }
    tail_indices.reverse();

    let first_tail_idx = tail_indices.first().copied().unwrap_or(blocks.len());
    let mut tail_text = tail_indices
        .iter()
        .map(|&i| blocks[i])
        .collect::<Vec<_>>()
        .join("\n\n");
    if tail_text.chars().count() > tail_budget {
        tail_text = truncate_chars(&tail_text, tail_budget);
    }

    let checklist_budget = (max_chars * 18 / 100).min(1_100);
    let joiner_overhead = 96usize;
    let head_budget = max_chars
        .saturating_sub(tail_text.chars().count())
        .saturating_sub(checklist_budget)
        .saturating_sub(joiner_overhead);

    let mut head_blocks: Vec<String> = Vec::new();
    let mut head_chars = 0usize;
    let mut head_end_idx = 0usize;
    for (idx, &blk) in blocks[..first_tail_idx].iter().enumerate() {
        let b_len = blk.chars().count();
        let sep = if head_blocks.is_empty() { 0 } else { 2 };
        if head_chars + sep + b_len <= head_budget {
            head_blocks.push(blk.to_string());
            head_chars += sep + b_len;
            head_end_idx = idx + 1;
        } else {
            if head_blocks.is_empty() {
                head_blocks.push(truncate_chars(blk, head_budget.max(200)));
                head_end_idx = 1;
            }
            break;
        }
    }
    let head_text = head_blocks.join("\n\n");

    let mut middle_lines: Vec<String> = Vec::new();
    let mut middle_chars = 0usize;
    if head_end_idx < first_tail_idx {
        let mid_slice = &blocks[head_end_idx..first_tail_idx];
        let compact_headings_only = mid_slice.len() > 10;
        for &blk in mid_slice {
            let mut lines = blk.lines().map(str::trim).filter(|l| !l.is_empty());
            let Some(heading) = lines.next() else {
                continue;
            };
            let entry = if compact_headings_only {
                format!("- {}", truncate_chars(heading, 64))
            } else {
                let summary_hint = lines
                    .find(|l| {
                        !l.starts_with('>')
                            && !l.starts_with("```")
                            && !l.starts_with("**Before")
                            && !l.starts_with("**改写前")
                    })
                    .map(|l| truncate_chars(l, 72))
                    .unwrap_or_default();
                if summary_hint.is_empty() {
                    format!("- {heading}")
                } else {
                    format!("- {heading}: {summary_hint}")
                }
            };
            let e_len = entry.chars().count() + 1;
            if middle_chars + e_len > checklist_budget {
                break;
            }
            middle_chars += e_len;
            middle_lines.push(entry);
        }
    }

    let mut parts = Vec::with_capacity(3);
    if !head_text.is_empty() {
        parts.push(head_text);
    }
    if !middle_lines.is_empty() {
        parts.push(format!(
            "[Condensed Checklist of Remaining Rules]\n{}",
            middle_lines.join("\n")
        ));
    }
    if !tail_text.is_empty() {
        parts.push(tail_text);
    }

    let assembled = parts.join("\n\n");
    if assembled.chars().count() <= max_chars {
        assembled
    } else {
        truncate_chars(&assembled, max_chars)
    }
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if input.char_indices().nth(max_chars).is_none() {
        return input.to_string();
    }
    let cut_idx = input
        .char_indices()
        .nth(max_chars.saturating_sub(1))
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let mut out = String::with_capacity(cut_idx + '…'.len_utf8());
    out.push_str(&input[..cut_idx]);
    out.push('…');
    out
}

fn is_generic_skill_stem(stem: &str) -> bool {
    matches!(
        stem.trim().to_ascii_lowercase().as_str(),
        "skill" | "readme" | "index"
    )
}

pub fn structured_schema_for_output_type(output_type: &str) -> Option<&'static str> {
    match output_type.trim() {
        "knowledge_points" => Some("knowledge_points_v1"),
        "questions" | "quiz" | "mistake_variants" => Some("questions_v1"),
        "flashcards" => Some("flashcards_v1"),
        "mistake_classification" => Some("mistake_classification_v1"),
        "grade_result" => Some("grade_result_v1"),
        _ => None,
    }
}

fn extract_output_step_refs(from: &str) -> Vec<String> {
    let inner = from
        .trim()
        .strip_prefix("{{")
        .and_then(|s| s.strip_suffix("}}"))
        .map(str::trim)
        .unwrap_or(from.trim());
    inner
        .split(" or ")
        .filter_map(|part| part.trim().strip_suffix(".output"))
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect()
}

fn structured_output_rules_for_schema(schema: &str) -> &'static str {
    match schema {
        "knowledge_points_v1" => {
            "KnowStar Output Rules:\n\
             - Write `title`, `summary`, and `tags` in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
             - Return ONLY valid JSON (no markdown code fences or extra prose) matching:\n\
               {\"knowledgePoints\": [{\"title\": \"...\", \"summary\": \"...\", \"difficulty\": 1, \"importance\": 3, \"tags\": [\"...\"], \"chunkIds\": [\"exact chunk_id from [chunk:<id>|p.<page>]\"], \"prerequisites\": [\"...\"]}]}\n\
             - Use inline `$...$` for math and double-escape JSON backslashes (e.g. `\\\\frac`)."
        }
        "questions_v1" => {
            "KnowStar Output Rules:\n\
             - Write stems, options, and explanations in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
             - Return ONLY valid JSON (no markdown code fences or extra prose) matching:\n\
               {\"questions\": [{\"kind\": \"single_choice | multi_choice | tf | fill_blank | short_answer | calculation | proof\", \"difficulty\": \"basic | intermediate | challenge\", \"stem\": \"...\", \"options\": [\"Clean option without A./B. prefix; [] for non-choice\"], \"answer_key\": \"...\", \"rubric\": \"Required for subjective kinds, else null\", \"explanation\": \"...\", \"tags\": [\"practice\"]}]}\n\
             - Use ONLY `$...$` / `$$...$$` for math and double-escape JSON backslashes (e.g. `\\\\frac`)."
        }
        "flashcards_v1" => {
            "KnowStar Output Rules:\n\
             - Write `front`, `back`, `hint`, and `tags` in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
             - Return ONLY valid JSON (no markdown code fences or extra prose) matching:\n\
               {\"flashcards\": [{\"front\": \"...\", \"back\": \"...\", \"hint\": null, \"citations\": [\"exact chunk_id\"], \"tags\": [\"review\"]}]}\n\
             - Use ONLY `$...$` / `$$...$$` for math and double-escape JSON backslashes (e.g. `\\\\frac`)."
        }
        "mistake_classification_v1" => {
            "KnowStar Output Rules:\n\
             - Write `error_reason` and `diagnosis` in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
             - Return ONLY valid JSON (no markdown code fences or extra prose) matching:\n\
               {\"error_type\": \"concept_unclear | misread_question | calculation_error | method_unknown | knowledge_gap\", \"error_reason\": \"...\", \"diagnosis\": \"...\", \"kp_title\": null}"
        }
        "grade_result_v1" => {
            "KnowStar Output Rules:\n\
             - Write `feedback` in {{ out_lang }} ({% if out_lang == 'zh-CN' %}简体中文{% else %}English{% endif %}).\n\
             - Return ONLY valid JSON (no markdown code fences or extra prose) matching:\n\
               {\"is_correct\": true, \"score\": 1.0, \"feedback\": \"...\"}"
        }
        _ => "",
    }
}

fn validate_steps(steps: &[SkillStepDef], seen_ids: &mut HashSet<String>) -> AppResult<()> {
    validate_steps_with_depth(steps, seen_ids, 0)
}

fn validate_steps_with_depth(
    steps: &[SkillStepDef],
    seen_ids: &mut HashSet<String>,
    depth: usize,
) -> AppResult<()> {
    if depth > MAX_STEP_NESTING_DEPTH {
        return Err(AppError::skill_invalid(format!(
            "Skill step nesting depth exceeds maximum allowed ({MAX_STEP_NESTING_DEPTH})"
        )));
    }
    if steps.is_empty() {
        return Err(AppError::skill_invalid("Skill steps cannot be empty"));
    }
    for step in steps {
        let id = step.id.trim();
        if id.is_empty() {
            return Err(AppError::skill_invalid("Skill step id cannot be empty"));
        }
        if !seen_ids.insert(id.to_string()) {
            return Err(AppError::skill_invalid(format!(
                "Duplicate skill step id: {id}"
            )));
        }
        if let Some(ref role) = step.role
            && !matches!(role.as_str(), "main" | "reasoner" | "vision" | "fast")
        {
            return Err(AppError::skill_invalid(format!(
                "Unsupported model role '{}' in step '{}'",
                role, step.id
            )));
        }
        if step.step_use == StepKind::Map {
            if depth > 0 {
                return Err(AppError::skill_invalid(format!(
                    "Map step '{}' cannot be nested inside another composite step",
                    step.id
                )));
            }
            if step.over.as_deref().map(str::trim).unwrap_or("").is_empty() {
                return Err(AppError::skill_invalid(format!(
                    "Map step '{}' must define 'over'",
                    step.id
                )));
            }
            if step.steps.is_empty() {
                return Err(AppError::skill_invalid(format!(
                    "Map step '{}' must define non-empty 'steps'",
                    step.id
                )));
            }
            for sub in &step.steps {
                if matches!(
                    sub.step_use,
                    StepKind::Map | StepKind::Reduce | StepKind::Parallel | StepKind::Checkpoint
                ) {
                    return Err(AppError::skill_invalid(format!(
                        "Map step '{}' cannot nest '{}' sub-step '{}'",
                        step.id,
                        sub.step_use.as_str(),
                        sub.id
                    )));
                }
            }
            let mut sub_seen = HashSet::new();
            validate_steps_with_depth(&step.steps, &mut sub_seen, depth + 1)?;
        } else if step.step_use == StepKind::Parallel {
            if depth > 0 {
                return Err(AppError::skill_invalid(format!(
                    "Parallel step '{}' cannot be nested inside another composite step",
                    step.id
                )));
            }
            if step.steps.is_empty() {
                return Err(AppError::skill_invalid(format!(
                    "Parallel step '{}' must define non-empty 'steps'",
                    step.id
                )));
            }
            for branch in &step.steps {
                if matches!(
                    branch.step_use,
                    StepKind::Map | StepKind::Reduce | StepKind::Parallel | StepKind::Checkpoint
                ) {
                    return Err(AppError::skill_invalid(format!(
                        "Parallel step '{}' cannot nest '{}' branch '{}'",
                        step.id,
                        branch.step_use.as_str(),
                        branch.id
                    )));
                }
            }
            let mut sub_seen = HashSet::new();
            validate_steps_with_depth(&step.steps, &mut sub_seen, depth + 1)?;
        } else if step.step_use == StepKind::Reduce {
            let mode = step
                .with
                .get("mode")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("concat");
            if mode == "llm_synthesize" {
                let prompt = step
                    .prompt
                    .as_deref()
                    .or_else(|| step.with.get("prompt").and_then(|v| v.as_str()))
                    .map(str::trim)
                    .unwrap_or("");
                if prompt.is_empty() {
                    return Err(AppError::skill_invalid(format!(
                        "Reduce step '{}' with mode 'llm_synthesize' must define 'prompt'",
                        step.id
                    )));
                }
            }
        } else if step.step_use == StepKind::Llm
            && step.prompt.as_deref().map(str::trim).unwrap_or("").is_empty()
        {
            return Err(AppError::skill_invalid(format!(
                "LLM step '{}' must define 'prompt'",
                step.id
            )));
        }
    }
    Ok(())
}

pub fn parse_and_validate_skill_yaml(yaml_str: &str) -> AppResult<SkillDefinition> {
    let def: SkillDefinition = serde_yaml_ng::from_str(yaml_str)
        .map_err(|e| AppError::skill_invalid(format!("Failed to parse skill.yaml: {e}")))?;

    if def.id.trim().is_empty() {
        return Err(AppError::skill_invalid("Skill id cannot be empty"));
    }
    if def.version.trim().is_empty() {
        return Err(AppError::skill_invalid("Skill version cannot be empty"));
    }
    if !matches!(
        def.stage.as_str(),
        "preview" | "learn" | "practice" | "mistakes" | "review" | "research" | "any"
    ) {
        return Err(AppError::skill_invalid(format!(
            "Invalid skill stage: {}",
            def.stage
        )));
    }
    if def.scope.is_empty() {
        return Err(AppError::skill_invalid("Skill scope cannot be empty"));
    }
    for sc in &def.scope {
        if !matches!(
            sc.as_str(),
            "section" | "material" | "course" | "plan" | "mistake" | "paper" | "research_project"
        ) {
            return Err(AppError::skill_invalid(format!("Invalid skill scope: {sc}")));
        }
    }
    if !def.name.contains_key("zh-CN") || !def.name.contains_key("en-US") {
        return Err(AppError::skill_invalid(
            "Skill name must include both zh-CN and en-US",
        ));
    }
    if !def.description.contains_key("zh-CN") || !def.description.contains_key("en-US") {
        return Err(AppError::skill_invalid(
            "Skill description must include both zh-CN and en-US",
        ));
    }
    if def.output.output_type.trim().is_empty() || def.output.from.trim().is_empty() {
        return Err(AppError::skill_invalid(
            "Skill output must specify 'type' and 'from'",
        ));
    }

    let mut seen_ids = HashSet::new();
    validate_steps(&def.steps, &mut seen_ids)?;

    if let Some(expected_schema) = structured_schema_for_output_type(&def.output.output_type) {
        let step_refs = extract_output_step_refs(&def.output.from);
        if step_refs.is_empty() {
            return Err(AppError::skill_invalid(format!(
                "Structured output.type '{}' must reference a step output via output.from (e.g. '{{{{ run.output }}}}')",
                def.output.output_type
            )));
        }
        for step_ref in &step_refs {
            let step = def
                .steps
                .iter()
                .find(|s| s.id == *step_ref)
                .ok_or_else(|| {
                    AppError::skill_invalid(format!(
                        "Skill output.from references unknown step '{}'",
                        step_ref
                    ))
                })?;
            match step.step_use {
                StepKind::Llm | StepKind::AgentLoop => {
                    let fmt = step
                        .output
                        .as_ref()
                        .map(|o| o.format.trim())
                        .unwrap_or("text");
                    if fmt != "json" {
                        return Err(AppError::skill_invalid(format!(
                            "Structured output.type '{}' requires step '{}' to set output.format 'json' (found '{}')",
                            def.output.output_type, step.id, fmt
                        )));
                    }
                    if let Some(schema) = step.output.as_ref().and_then(|o| o.schema.as_deref())
                        && schema.trim() != expected_schema
                    {
                        return Err(AppError::skill_invalid(format!(
                            "Structured output.type '{}' requires schema '{}', got '{}'",
                            def.output.output_type, expected_schema, schema
                        )));
                    }
                }
                StepKind::Validate => {
                    if let Some(schema) = step.with.get("schema").and_then(|v| v.as_str())
                        && schema.trim() != expected_schema
                    {
                        return Err(AppError::skill_invalid(format!(
                            "Structured output.type '{}' requires validate schema '{}', got '{}'",
                            def.output.output_type, expected_schema, schema
                        )));
                    }
                }
                StepKind::Reduce => {
                    let mode = step
                        .with
                        .get("mode")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("concat");
                    if mode == "llm_synthesize" {
                        let fmt = step
                            .output
                            .as_ref()
                            .map(|o| o.format.trim())
                            .unwrap_or("text");
                        if fmt != "json" {
                            return Err(AppError::skill_invalid(format!(
                                "Structured output.type '{}' requires llm_synthesize reduce step '{}' to set output.format 'json' (found '{}')",
                                def.output.output_type, step.id, fmt
                            )));
                        }
                    } else if def.output.output_type.trim() != "knowledge_points"
                        || mode != "knowledge_points"
                    {
                        return Err(AppError::skill_invalid(format!(
                            "Structured output.type '{}' cannot use reduce step '{}' unless output.type is 'knowledge_points' with 'with.mode: knowledge_points' (found mode '{}')",
                            def.output.output_type, step.id, mode
                        )));
                    }
                    if let Some(schema_val) = step.with.get("schema")
                        && !schema_val.is_null()
                    {
                        let schema = schema_val.as_str().map(str::trim).unwrap_or("");
                        if schema != expected_schema {
                            return Err(AppError::skill_invalid(format!(
                                "Structured output.type '{}' requires reduce schema '{}', got '{}'",
                                def.output.output_type, expected_schema, schema
                            )));
                        }
                    }
                }
                StepKind::Render
                | StepKind::Retrieve
                | StepKind::Map
                | StepKind::Parallel
                | StepKind::Vision
                | StepKind::Checkpoint => {
                    return Err(AppError::skill_invalid(format!(
                        "Structured output.type '{}' cannot use '{}' step '{}' as final output",
                        def.output.output_type,
                        step.step_use.as_str(),
                        step.id
                    )));
                }
            }
        }
    }

    Ok(def)
}

pub fn seed_builtin_skills(conn: &Connection) -> AppResult<()> {
    let now = now_millis();
    for asset in BUILTIN_SKILLS {
        let def = parse_and_validate_skill_yaml(asset.yaml)?;
        if def.id != asset.slug {
            return Err(AppError::skill_invalid(format!(
                "Builtin skill slug mismatch: expected {}, got {}",
                asset.slug, def.id
            )));
        }

        let scope_json = serde_json::to_string(&def.scope)?;
        let name_json = serde_json::to_string(&def.name)?;
        let description_json = serde_json::to_string(&def.description)?;

        let existing_id: Option<String> = conn
            .query_row(
                "SELECT id FROM skill WHERE slug = ?1",
                [&def.id],
                |r| r.get(0),
            )
            .optional()?;

        match existing_id {
            Some(row_id) => {
                conn.execute(
                    "UPDATE skill
                     SET version = ?1, source = 'builtin', stage = ?2, scope_json = ?3,
                         name_json = ?4, description_json = ?5, definition_yaml = ?6,
                         enabled = CASE WHEN deleted_at IS NOT NULL THEN 1 ELSE enabled END,
                         deleted_at = NULL, updated_at = ?7
                     WHERE id = ?8",
                    params![
                        def.version,
                        def.stage,
                        scope_json,
                        name_json,
                        description_json,
                        asset.yaml,
                        now,
                        row_id
                    ],
                )?;
            }
            None => {
                let row_id = Uuid::now_v7().to_string();
                conn.execute(
                    "INSERT INTO skill (
                        id, slug, version, source, stage, scope_json,
                        name_json, description_json, definition_yaml, enabled,
                        created_at, updated_at
                     ) VALUES (?1, ?2, ?3, 'builtin', ?4, ?5, ?6, ?7, ?8, 1, ?9, ?9)",
                    params![
                        row_id,
                        def.id,
                        def.version,
                        def.stage,
                        scope_json,
                        name_json,
                        description_json,
                        asset.yaml,
                        now
                    ],
                )?;
            }
        }
    }
    Ok(())
}

pub fn seed_research_skills(conn: &Connection) -> AppResult<()> {
    let now = now_millis();
    for asset in RESEARCH_SKILLS {
        let def = parse_and_validate_skill_yaml(asset.yaml)?;
        if def.id != asset.slug {
            return Err(AppError::skill_invalid(format!(
                "Research skill slug mismatch: expected {}, got {}",
                asset.slug, def.id
            )));
        }

        let mut templates = HashMap::new();
        for &(name, src) in asset.templates {
            templates.insert(name.to_string(), src.to_string());
        }
        validate_skill_templates(&def, &templates)?;

        let scope_json = serde_json::to_string(&def.scope)?;
        let name_json = serde_json::to_string(&def.name)?;
        let description_json = serde_json::to_string(&def.description)?;
        let templates_json = serde_json::to_string(&templates)?;

        let existing_id: Option<String> = conn
            .query_row(
                "SELECT id FROM skill WHERE slug = ?1",
                [&def.id],
                |r| r.get(0),
            )
            .optional()?;

        match existing_id {
            Some(row_id) => {
                conn.execute(
                    "UPDATE skill
                     SET version = ?1, source = 'research', stage = ?2, scope_json = ?3,
                         name_json = ?4, description_json = ?5, definition_yaml = ?6,
                         prompt_templates_json = ?7,
                         enabled = CASE WHEN deleted_at IS NOT NULL THEN 1 ELSE enabled END,
                         deleted_at = NULL, updated_at = ?8
                     WHERE id = ?9",
                    params![
                        def.version,
                        def.stage,
                        scope_json,
                        name_json,
                        description_json,
                        asset.yaml,
                        templates_json,
                        now,
                        row_id
                    ],
                )?;
            }
            None => {
                let row_id = Uuid::now_v7().to_string();
                conn.execute(
                    "INSERT INTO skill (
                        id, slug, version, source, stage, scope_json,
                        name_json, description_json, definition_yaml,
                        prompt_templates_json, enabled, created_at, updated_at
                     ) VALUES (?1, ?2, ?3, 'research', ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10)",
                    params![
                        row_id,
                        def.id,
                        def.version,
                        def.stage,
                        scope_json,
                        name_json,
                        description_json,
                        asset.yaml,
                        templates_json,
                        now
                    ],
                )?;
            }
        }
    }
    Ok(())
}

pub fn seed_community_skills(conn: &Connection) -> AppResult<()> {
    let now = now_millis();
    for asset in COMMUNITY_SKILLS {
        let (_fm, raw_body) = parse_skill_md_frontmatter(asset.skill_md)?;
        let adapted_body = format!(
            "KnowStar Runtime Adaptation: {}\n\n{}",
            asset.adapted_note.trim(),
            raw_body.trim()
        );
        let template_content =
            wrap_skill_md_prompt_template(&adapted_body, default_document_output_rules());
        let mut templates = HashMap::new();
        templates.insert("prompts/skill.md.j2".to_string(), template_content);

        let mut params_map = HashMap::new();
        params_map.insert(
            "out_lang".to_string(),
            SkillParamDef {
                param_type: "lang".to_string(),
                values: Vec::new(),
                default: Some(serde_json::Value::String("@ui".to_string())),
                optional: false,
            },
        );
        params_map.insert(
            "custom_prompt".to_string(),
            SkillParamDef {
                param_type: "text".to_string(),
                values: Vec::new(),
                default: None,
                optional: true,
            },
        );

        let name = HashMap::from([
            ("zh-CN".to_string(), asset.name_zh.to_string()),
            ("en-US".to_string(), asset.name_en.to_string()),
        ]);
        let description = HashMap::from([
            ("zh-CN".to_string(), asset.description_zh.to_string()),
            ("en-US".to_string(), asset.description_en.to_string()),
        ]);
        let scope: Vec<String> = asset.scope.iter().map(|s| (*s).to_string()).collect();

        let def = SkillDefinition {
            id: asset.slug.to_string(),
            version: asset.version.to_string(),
            name,
            description,
            stage: asset.stage.to_string(),
            scope,
            params: params_map,
            steps: vec![
                SkillStepDef {
                    id: "ctx".to_string(),
                    step_use: StepKind::Retrieve,
                    role: None,
                    prompt: None,
                    when: None,
                    with: serde_json::json!({
                        "top_k": 24,
                        "include_neighbors": true
                    }),
                    output: None,
                    over: None,
                    steps: Vec::new(),
                },
                SkillStepDef {
                    id: "run".to_string(),
                    step_use: StepKind::Llm,
                    role: Some("main".to_string()),
                    prompt: Some("prompts/skill.md.j2".to_string()),
                    when: None,
                    with: serde_json::Value::Null,
                    output: Some(SkillStepOutput {
                        format: "ks-markdown".to_string(),
                        schema: None,
                    }),
                    over: None,
                    steps: Vec::new(),
                },
            ],
            output: SkillOutputDef {
                output_type: asset.output_type.to_string(),
                from: "{{ run.output }}".to_string(),
            },
        };

        let definition_yaml = serde_yaml_ng::to_string(&def).map_err(|e| {
            AppError::skill_invalid(format!(
                "Failed to serialize community skill '{}' definition: {e}",
                asset.slug
            ))
        })?;
        let validated = parse_and_validate_skill_yaml(&definition_yaml)?;
        validate_skill_templates(&validated, &templates)?;

        let scope_json = serde_json::to_string(&validated.scope)?;
        let name_json = serde_json::to_string(&validated.name)?;
        let description_json = serde_json::to_string(&validated.description)?;
        let templates_json = serde_json::to_string(&templates)?;
        let attribution_json = serde_json::to_string(&asset.to_attribution())?;

        let existing_id: Option<String> = conn
            .query_row(
                "SELECT id FROM skill WHERE slug = ?1",
                [&validated.id],
                |r| r.get(0),
            )
            .optional()?;

        match existing_id {
            Some(row_id) => {
                conn.execute(
                    "UPDATE skill
                     SET version = ?1, source = 'community', stage = ?2, scope_json = ?3,
                         name_json = ?4, description_json = ?5, definition_yaml = ?6,
                         prompt_templates_json = ?7, skill_md = ?8, attribution_json = ?9,
                         enabled = CASE WHEN deleted_at IS NOT NULL THEN 0 ELSE enabled END,
                         deleted_at = NULL, updated_at = ?10
                     WHERE id = ?11",
                    params![
                        validated.version,
                        validated.stage,
                        scope_json,
                        name_json,
                        description_json,
                        definition_yaml,
                        templates_json,
                        asset.skill_md,
                        attribution_json,
                        now,
                        row_id
                    ],
                )?;
            }
            None => {
                let row_id = Uuid::now_v7().to_string();
                conn.execute(
                    "INSERT INTO skill (
                        id, slug, version, source, stage, scope_json,
                        name_json, description_json, definition_yaml,
                        prompt_templates_json, skill_md, attribution_json, enabled,
                        created_at, updated_at
                     ) VALUES (?1, ?2, ?3, 'community', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, ?12, ?12)",
                    params![
                        row_id,
                        validated.id,
                        validated.version,
                        validated.stage,
                        scope_json,
                        name_json,
                        description_json,
                        definition_yaml,
                        templates_json,
                        asset.skill_md,
                        attribution_json,
                        now
                    ],
                )?;
            }
        }
    }
    Ok(())
}

pub fn skill_list(conn: &Connection) -> AppResult<Vec<SkillView>> {
    let mut stmt = conn.prepare(
        "SELECT slug, version, source, stage, scope_json, name_json, description_json,
                definition_yaml, enabled, attribution_json
         FROM skill
         WHERE deleted_at IS NULL
         ORDER BY CASE source WHEN 'builtin' THEN 0 WHEN 'research' THEN 1 WHEN 'community' THEN 2 ELSE 3 END ASC, slug ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, i64>(8)? != 0,
            r.get::<_, Option<String>>(9)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (
            slug,
            db_version,
            source,
            db_stage,
            scope_json,
            name_json,
            description_json,
            yaml,
            enabled,
            attribution_raw,
        ) = row?;
        let attribution = parse_attribution_json(attribution_raw.as_deref());
        match parse_and_validate_skill_yaml(&yaml) {
            Ok(def) => {
                let params_val = serde_json::to_value(&def.params)?;
                out.push(SkillView {
                    id: def.id,
                    version: def.version,
                    source,
                    stage: def.stage,
                    scope: def.scope,
                    name: def.name,
                    description: def.description,
                    params: params_val,
                    enabled,
                    output_type: def.output.output_type,
                    attribution,
                });
            }
            Err(err) => {
                log::warn!(
                    "skill_list: degraded invalid skill '{}' (source={}): {}",
                    slug,
                    source,
                    err
                );
                let scope = serde_json::from_str::<Vec<String>>(&scope_json).unwrap_or_default();
                let name = serde_json::from_str::<HashMap<String, String>>(&name_json)
                    .ok()
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| {
                        HashMap::from([
                            ("zh-CN".to_string(), slug.clone()),
                            ("en-US".to_string(), slug.clone()),
                        ])
                    });
                let description =
                    serde_json::from_str::<HashMap<String, String>>(&description_json)
                        .unwrap_or_else(|_| name.clone());
                let output_type = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&yaml)
                    .ok()
                    .and_then(|v| {
                        v.get("output")
                            .and_then(|o| o.get("type"))
                            .and_then(|t| t.as_str())
                            .map(|s| s.trim().to_string())
                    })
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "document".to_string());
                out.push(SkillView {
                    id: slug,
                    version: if db_version.trim().is_empty() {
                        "0.0.0".to_string()
                    } else {
                        db_version
                    },
                    source,
                    stage: if db_stage.trim().is_empty() {
                        "any".to_string()
                    } else {
                        db_stage
                    },
                    scope,
                    name,
                    description,
                    params: serde_json::json!({}),
                    enabled,
                    output_type,
                    attribution,
                });
            }
        }
    }
    Ok(out)
}

pub fn get_skill_bundle(conn: &Connection, skill_id_or_slug: &str) -> AppResult<LoadedSkill> {
    let row: Option<(String, String, String, String, bool, String)> = conn
        .query_row(
            "SELECT id, slug, source, definition_yaml, enabled, COALESCE(prompt_templates_json, '{}')
             FROM skill
             WHERE (slug = ?1 OR id = ?1) AND deleted_at IS NULL",
            [skill_id_or_slug],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)? != 0,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;

    let (row_id, slug, source, yaml, enabled, templates_json) =
        row.ok_or_else(|| AppError::skill_not_found(skill_id_or_slug))?;
    if !enabled {
        return Err(AppError::skill_invalid(format!(
            "Skill '{slug}' is disabled"
        )));
    }
    let definition = parse_and_validate_skill_yaml(&yaml)?;
    let templates = if source == "builtin" {
        builtin_templates_map(&slug)
    } else if source == "research" {
        research_templates_map(&slug)
    } else {
        parse_templates_json(&templates_json)?
    };

    Ok(LoadedSkill {
        row_id,
        definition,
        source,
        templates,
    })
}

fn validate_slug(slug: &str) -> AppResult<&str> {
    let trimmed = slug.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(AppError::skill_invalid(
            "Skill id/slug must be between 1 and 128 characters",
        ));
    }
    if trimmed.starts_with('.') || trimmed.ends_with('.') || trimmed.contains("..") {
        return Err(AppError::skill_invalid(format!(
            "Invalid skill id/slug '{trimmed}'"
        )));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(AppError::skill_invalid(format!(
            "Skill id/slug '{trimmed}' may only contain ASCII letters, digits, '.', '_', or '-'"
        )));
    }
    Ok(trimmed)
}

fn parse_templates_json(raw: &str) -> AppResult<HashMap<String, String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(HashMap::new());
    }
    serde_json::from_str::<HashMap<String, String>>(trimmed).map_err(|e| {
        AppError::skill_invalid(format!("Invalid prompt_templates_json: {e}"))
    })
}

fn validate_steps_templates(
    steps: &[SkillStepDef],
    templates: &HashMap<String, String>,
    env: &minijinja::Environment<'static>,
    check_env: &mut minijinja::Environment<'static>,
    inline_idx: &mut usize,
    depth: usize,
) -> AppResult<()> {
    if depth > MAX_STEP_NESTING_DEPTH {
        return Err(AppError::skill_invalid(format!(
            "Skill step template validation exceeded maximum nesting depth ({MAX_STEP_NESTING_DEPTH})"
        )));
    }
    for step in steps {
        if let Some(ref when_expr) = step.when {
            let trimmed = when_expr.trim();
            if !trimmed.is_empty() {
                let expr_src = trimmed
                    .strip_prefix("{{")
                    .and_then(|s| s.strip_suffix("}}"))
                    .map(str::trim)
                    .unwrap_or(trimmed);
                env.compile_expression(expr_src).map_err(|e| {
                    AppError::skill_invalid(format!(
                        "Invalid 'when' expression '{}' in step '{}': {e}",
                        when_expr, step.id
                    ))
                })?;
            }
        }

        // `Checkpoint` and `AgentLoop` use `with.prompt` as inline human/agent instructions,
        // NOT as a prompt template file path in `templates`.
        let step_prompt_raw = step
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let with_prompt_raw = if matches!(step.step_use, StepKind::Llm | StepKind::Reduce) {
            step.with
                .get("prompt")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        let expects_template_file = !matches!(step.step_use, StepKind::Checkpoint | StepKind::AgentLoop)
            && (step.step_use == StepKind::Llm
                || step_prompt_raw.is_some()
                || with_prompt_raw.is_some());

        if expects_template_file {
            let prompt_raw = step_prompt_raw.or(with_prompt_raw).unwrap_or("");
            if !prompt_raw.is_empty() {
                for lang in ["zh-CN", "en-US"] {
                    let resolved = render_inline_template(
                        env,
                        prompt_raw,
                        &serde_json::json!({ "out_lang": lang }),
                    )?;
                    let key = resolved.trim();
                    if key.is_empty() {
                        return Err(AppError::skill_invalid(format!(
                            "Step '{}' resolved to an empty prompt template name for '{}'",
                            step.id, lang
                        )));
                    }
                    let tmpl_src = templates.get(key).ok_or_else(|| {
                        AppError::skill_invalid(format!(
                            "Step '{}' references missing prompt template '{key}'",
                            step.id
                        ))
                    })?;
                    if tmpl_src.trim().is_empty() {
                        return Err(AppError::skill_invalid(format!(
                            "Prompt template '{key}' in step '{}' cannot be empty",
                            step.id
                        )));
                    }
                }
            }
        }

        if step.step_use == StepKind::Checkpoint
            && let Some(cp_prompt) = step.with.get("prompt").and_then(|v| v.as_str())
            && (cp_prompt.contains("{{") || cp_prompt.contains("{%"))
        {
            *inline_idx += 1;
            let name = format!("__inline_checkpoint_{inline_idx}__");
            check_env
                .add_template_owned(name, cp_prompt.to_string())
                .map_err(|e| {
                    AppError::skill_invalid(format!(
                        "Invalid inline checkpoint prompt template in step '{}': {e}",
                        step.id
                    ))
                })?;
        }

        if step.step_use == StepKind::Render
            && let Some(inline_tmpl) = step.with.get("template").and_then(|v| v.as_str())
        {
            *inline_idx += 1;
            let name = format!("__inline_render_{inline_idx}__");
            check_env
                .add_template_owned(name, inline_tmpl.to_string())
                .map_err(|e| {
                    AppError::skill_invalid(format!(
                        "Invalid inline render template in step '{}': {e}",
                        step.id
                    ))
                })?;
        }

        if matches!(step.step_use, StepKind::Map | StepKind::Parallel) {
            validate_steps_templates(
                &step.steps,
                templates,
                env,
                check_env,
                inline_idx,
                depth + 1,
            )?;
        }
    }
    Ok(())
}

pub fn validate_skill_templates(
    def: &SkillDefinition,
    templates: &HashMap<String, String>,
) -> AppResult<()> {
    let env = build_jinja_env(templates)?;
    let mut check_env = build_jinja_env(templates)?;
    let mut inline_idx = 0usize;
    validate_steps_templates(
        &def.steps,
        templates,
        &env,
        &mut check_env,
        &mut inline_idx,
        0,
    )?;

    check_env
        .add_template_owned("__output_from__".to_string(), def.output.from.clone())
        .map_err(|e| AppError::skill_invalid(format!("Invalid output.from template: {e}")))?;

    Ok(())
}

fn is_jinja_trim_char(b: u8) -> bool {
    matches!(b, b'-' | b'~' | b'+')
}

fn escape_jinja_endraw(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut last = 0usize;
    let mut i = 0usize;

    while i + 1 < bytes.len() {
        if bytes[i] == b'{' && bytes[i + 1] == b'%' {
            let mut j = i + 2;
            if j < bytes.len() && is_jinja_trim_char(bytes[j]) {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes[j..].starts_with(b"endraw") {
                let after_kw = j + "endraw".len();
                let valid_boundary = after_kw < bytes.len()
                    && (bytes[after_kw].is_ascii_whitespace()
                        || is_jinja_trim_char(bytes[after_kw])
                        || bytes[after_kw..].starts_with(b"%}"));
                if valid_boundary {
                    let mut k = after_kw;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if k < bytes.len() && is_jinja_trim_char(bytes[k]) {
                        k += 1;
                    }
                    if bytes[k..].starts_with(b"%}") {
                        let end = k + 2;
                        let matched = &input[i..end];
                        let escaped = serde_json::to_string(matched)
                            .unwrap_or_else(|_| "\"{% endraw %}\"".to_string());
                        out.push_str(&input[last..i]);
                        out.push_str("{% endraw %}{{ ");
                        out.push_str(&escaped);
                        out.push_str(" }}{% raw %}");
                        last = end;
                        i = end;
                        continue;
                    }
                }
            }
            i += 2;
        } else {
            i += 1;
        }
    }

    out.push_str(&input[last..]);
    out
}

fn unescape_jinja_endraw(input: &str) -> String {
    const PREFIX: &str = "{% endraw %}{{ ";
    const SUFFIX: &str = " }}{% raw %}";
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(PREFIX) {
        out.push_str(&rest[..pos]);
        let after_prefix = &rest[pos + PREFIX.len()..];
        if let Some(end_pos) = after_prefix.find(SUFFIX) {
            let literal_token = &after_prefix[..end_pos];
            if let Ok(decoded) = serde_json::from_str::<String>(literal_token) {
                out.push_str(&decoded);
                rest = &after_prefix[end_pos + SUFFIX.len()..];
                continue;
            }
        }
        out.push_str(PREFIX);
        rest = after_prefix;
    }
    out.push_str(rest);
    out
}

fn extract_clean_skill_md_body(raw: &str) -> String {
    let sys_only = raw
        .rsplit_once("<!-- KS_USER -->")
        .map(|(sys, _)| sys)
        .or_else(|| raw.split_once("<!-- USER -->").map(|(sys, _)| sys))
        .unwrap_or(raw);

    let without_sys_marker = sys_only
        .replace("<!-- KS_SYSTEM -->", "")
        .replace("<!-- SYSTEM -->", "");

    let before_output_rules = without_sys_marker
        .rsplit_once("\nKnowStar Output Rules:")
        .map(|(head, _)| head)
        .unwrap_or_else(|| {
            if without_sys_marker.trim_start().starts_with("KnowStar Output Rules:") {
                ""
            } else {
                without_sys_marker.as_str()
            }
        });

    let filtered_lines: Vec<&str> = before_output_rules
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("{% include \"_shared/")
                && trimmed != "{{ detail_instructions }}"
                && trimmed != "{{ format_instructions }}"
        })
        .collect();
    let joined = filtered_lines.join("\n");
    let trimmed = joined.trim();

    if trimmed.starts_with("{% raw %}") && trimmed.ends_with("{% endraw %}") {
        let inner = &trimmed["{% raw %}".len()..trimmed.len() - "{% endraw %}".len()];
        unescape_jinja_endraw(inner).trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn synthesize_skill_md(
    def: &SkillDefinition,
    source: &str,
    templates: &HashMap<String, String>,
) -> String {
    #[derive(Serialize)]
    struct Frontmatter<'a> {
        id: &'a str,
        version: &'a str,
        name: BTreeMap<&'a str, &'a str>,
        description: BTreeMap<&'a str, &'a str>,
        stage: &'a str,
        scope: &'a [String],
        output_type: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<bool>,
    }

    let export_id = if source == "builtin" || source == "research" {
        let trimmed = def.id.strip_prefix("ks.").unwrap_or(&def.id);
        format!("custom.{trimmed}")
    } else if source == "community" {
        let trimmed = def.id.strip_prefix("community.").unwrap_or(&def.id);
        format!("custom.{trimmed}")
    } else {
        def.id.clone()
    };

    let name_map: BTreeMap<&str, &str> = def
        .name
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let desc_map: BTreeMap<&str, &str> = def
        .description
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let fm = Frontmatter {
        id: &export_id,
        version: &def.version,
        name: name_map,
        description: desc_map,
        stage: &def.stage,
        scope: &def.scope,
        output_type: &def.output.output_type,
        detail: if def.params.contains_key("detail") {
            Some(true)
        } else {
            None
        },
    };
    let fm_yaml = serde_yaml_ng::to_string(&fm).unwrap_or_default();

    let mut keys: Vec<&String> = templates.keys().collect();
    keys.sort();
    let chosen_body = templates
        .get("prompts/skill.md.j2")
        .or_else(|| {
            keys.iter()
                .find(|k| k.contains("en-US"))
                .and_then(|k| templates.get(*k))
        })
        .or_else(|| {
            keys.iter()
                .find(|k| k.contains("zh-CN"))
                .and_then(|k| templates.get(*k))
        })
        .or_else(|| keys.first().and_then(|k| templates.get(*k)))
        .map(|s| extract_clean_skill_md_body(s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            def.description
                .get("en-US")
                .or_else(|| def.description.get("zh-CN"))
                .cloned()
                .unwrap_or_else(|| def.id.clone())
        });

    format!("---\n{}---\n\n{}\n", fm_yaml, chosen_body)
}

struct SkillRow {
    slug: String,
    source: String,
    definition_yaml: String,
    enabled: bool,
    templates_json: String,
    skill_md: Option<String>,
    attribution_json: Option<String>,
    created_at: i64,
    updated_at: i64,
}

pub fn skill_get(conn: &Connection, slug: &str) -> AppResult<SkillDetail> {
    let row: Option<SkillRow> = conn
        .query_row(
            "SELECT slug, source, definition_yaml, enabled,
                    COALESCE(prompt_templates_json, '{}'), skill_md, attribution_json,
                    created_at, updated_at
             FROM skill
             WHERE (slug = ?1 OR id = ?1) AND deleted_at IS NULL",
            [slug],
            |r| {
                Ok(SkillRow {
                    slug: r.get(0)?,
                    source: r.get(1)?,
                    definition_yaml: r.get(2)?,
                    enabled: r.get::<_, i64>(3)? != 0,
                    templates_json: r.get(4)?,
                    skill_md: r.get(5)?,
                    attribution_json: r.get(6)?,
                    created_at: r.get(7)?,
                    updated_at: r.get(8)?,
                })
            },
        )
        .optional()?;

    let SkillRow {
        slug: row_slug,
        source,
        definition_yaml,
        enabled,
        templates_json,
        skill_md: stored_skill_md,
        attribution_json,
        created_at,
        updated_at,
    } = row.ok_or_else(|| AppError::skill_not_found(slug))?;
    let def = parse_and_validate_skill_yaml(&definition_yaml)?;
    let prompt_templates = if source == "builtin" {
        builtin_templates_map(&row_slug)
    } else if source == "research" {
        research_templates_map(&row_slug)
    } else {
        parse_templates_json(&templates_json)?
    };
    let skill_md = stored_skill_md
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| synthesize_skill_md(&def, &source, &prompt_templates));
    let params_val = serde_json::to_value(&def.params)?;
    let attribution = parse_attribution_json(attribution_json.as_deref());

    Ok(SkillDetail {
        id: def.id,
        version: def.version,
        source,
        stage: def.stage,
        scope: def.scope,
        name: def.name,
        description: def.description,
        params: params_val,
        enabled,
        output_type: def.output.output_type.clone(),
        attribution,
        definition_yaml,
        steps: def.steps,
        output: def.output,
        prompt_templates,
        skill_md,
        created_at,
        updated_at,
    })
}

pub fn skill_toggle(conn: &Connection, slug: &str, enabled: bool) -> AppResult<SkillView> {
    let now = now_millis();
    let changed = conn.execute(
        "UPDATE skill
         SET enabled = ?1, updated_at = ?2
         WHERE (slug = ?3 OR id = ?3) AND deleted_at IS NULL",
        params![if enabled { 1 } else { 0 }, now, slug],
    )?;
    if changed == 0 {
        return Err(AppError::skill_not_found(slug));
    }

    let (source, yaml, is_enabled, attribution_raw): (String, String, bool, Option<String>) = conn
        .query_row(
            "SELECT source, definition_yaml, enabled, attribution_json
             FROM skill
             WHERE (slug = ?1 OR id = ?1) AND deleted_at IS NULL",
            [slug],
            |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get(3)?)),
        )?;
    let def = parse_and_validate_skill_yaml(&yaml)?;
    let params_val = serde_json::to_value(&def.params)?;
    let attribution = parse_attribution_json(attribution_raw.as_deref());
    Ok(SkillView {
        id: def.id,
        version: def.version,
        source,
        stage: def.stage,
        scope: def.scope,
        name: def.name,
        description: def.description,
        params: params_val,
        enabled: is_enabled,
        output_type: def.output.output_type,
        attribution,
    })
}

fn fill_bilingual_map(
    input: Option<HashMap<String, String>>,
    label: &str,
) -> AppResult<HashMap<String, String>> {
    let mut map = input.unwrap_or_default();
    let zh = map
        .get("zh-CN")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let en = map
        .get("en-US")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match (zh, en) {
        (Some(z), Some(e)) => {
            map.insert("zh-CN".to_string(), z);
            map.insert("en-US".to_string(), e);
            Ok(map)
        }
        (Some(z), None) => {
            map.insert("zh-CN".to_string(), z.clone());
            map.insert("en-US".to_string(), z);
            Ok(map)
        }
        (None, Some(e)) => {
            map.insert("zh-CN".to_string(), e.clone());
            map.insert("en-US".to_string(), e);
            Ok(map)
        }
        (None, None) => Err(AppError::skill_invalid(format!(
            "Skill {label} must provide zh-CN or en-US text"
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProtectedSkillKind {
    Builtin,
    Research,
    Community,
    ReservedKs,
    ReservedCommunity,
}

pub(crate) fn classify_protected_or_reserved_skill_slug(
    conn: Option<&Connection>,
    slug: &str,
) -> AppResult<Option<ProtectedSkillKind>> {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if BUILTIN_SKILLS
        .iter()
        .any(|b| b.slug.eq_ignore_ascii_case(trimmed))
    {
        return Ok(Some(ProtectedSkillKind::Builtin));
    }
    if RESEARCH_SKILLS
        .iter()
        .any(|r| r.slug.eq_ignore_ascii_case(trimmed))
    {
        return Ok(Some(ProtectedSkillKind::Research));
    }
    if COMMUNITY_SKILLS
        .iter()
        .any(|c| c.slug.eq_ignore_ascii_case(trimmed))
    {
        return Ok(Some(ProtectedSkillKind::Community));
    }

    if let Some(c) = conn {
        let existing_src: Option<String> = c
            .query_row(
                "SELECT source FROM skill
                 WHERE LOWER(slug) = LOWER(?1)
                   AND source IN ('builtin', 'research', 'community')
                 LIMIT 1",
                [trimmed],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(src) = existing_src {
            return Ok(Some(match src.as_str() {
                "research" => ProtectedSkillKind::Research,
                "community" => ProtectedSkillKind::Community,
                _ => ProtectedSkillKind::Builtin,
            }));
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("ks.") {
        return Ok(Some(ProtectedSkillKind::ReservedKs));
    }
    if lower.starts_with("community.") {
        return Ok(Some(ProtectedSkillKind::ReservedCommunity));
    }

    Ok(None)
}

pub(crate) fn is_protected_or_reserved_skill_slug(
    conn: Option<&Connection>,
    slug: &str,
) -> AppResult<bool> {
    Ok(classify_protected_or_reserved_skill_slug(conn, slug)?.is_some())
}

fn ensure_not_protected_or_reserved_for_save(conn: &Connection, slug: &str) -> AppResult<()> {
    if let Some(kind) = classify_protected_or_reserved_skill_slug(Some(conn), slug)? {
        let msg = match kind {
            ProtectedSkillKind::Builtin => "Cannot overwrite builtin skill".to_string(),
            ProtectedSkillKind::Research => "Cannot overwrite research skill".to_string(),
            ProtectedSkillKind::Community => "Cannot overwrite community skill".to_string(),
            ProtectedSkillKind::ReservedKs => format!(
                "Reserved builtin skill namespace 'ks.*' is not allowed for custom skill '{slug}'"
            ),
            ProtectedSkillKind::ReservedCommunity => format!(
                "Reserved community skill namespace 'community.*' is not allowed for custom skill '{slug}'"
            ),
        };
        return Err(AppError::skill_invalid(msg));
    }
    Ok(())
}

fn validate_skill_md_payload(skill_md: &str) -> AppResult<()> {
    if skill_md.len() > MAX_SKILL_MD_BYTES {
        return Err(AppError::skill_invalid(format!(
            "SKILL.md exceeds maximum size ({MAX_SKILL_MD_BYTES} bytes / 512 KiB)"
        )));
    }
    if skill_md.contains('\0') {
        return Err(AppError::skill_invalid(
            "SKILL.md cannot contain NUL bytes",
        ));
    }
    Ok(())
}

fn validate_definition_yaml_payload(definition_yaml: &str) -> AppResult<()> {
    if definition_yaml.len() > MAX_DEFINITION_YAML_BYTES {
        return Err(AppError::skill_invalid(format!(
            "definitionYaml exceeds maximum size ({MAX_DEFINITION_YAML_BYTES} bytes / 256 KiB)"
        )));
    }
    if definition_yaml.contains('\0') {
        return Err(AppError::skill_invalid(
            "definitionYaml cannot contain NUL bytes",
        ));
    }
    Ok(())
}

fn validate_prompt_templates_payload(templates: &HashMap<String, String>) -> AppResult<()> {
    let mut total_bytes = 0usize;
    for (k, v) in templates {
        if k.contains('\0') || v.contains('\0') {
            return Err(AppError::skill_invalid(
                "Prompt templates cannot contain NUL bytes",
            ));
        }
        total_bytes = total_bytes.saturating_add(k.len()).saturating_add(v.len());
        if total_bytes > MAX_PROMPT_TEMPLATES_TOTAL_BYTES {
            return Err(AppError::skill_invalid(format!(
                "Prompt templates exceed maximum total size ({MAX_PROMPT_TEMPLATES_TOTAL_BYTES} bytes / 1 MiB)"
            )));
        }
    }
    Ok(())
}

struct PersistCustomSkillArgs<'a> {
    orig_slug: Option<&'a str>,
    def: &'a SkillDefinition,
    definition_yaml: &'a str,
    templates: &'a HashMap<String, String>,
    source_label: &'a str,
    enabled: Option<bool>,
    skill_md: Option<&'a str>,
}

fn persist_custom_skill_internal(
    conn: &Connection,
    args: PersistCustomSkillArgs<'_>,
) -> AppResult<SkillDetail> {
    let PersistCustomSkillArgs {
        orig_slug,
        def,
        definition_yaml,
        templates,
        source_label,
        enabled,
        skill_md,
    } = args;
    validate_slug(&def.id)?;
    validate_definition_yaml_payload(definition_yaml)?;
    validate_prompt_templates_payload(templates)?;
    if let Some(md) = skill_md {
        validate_skill_md_payload(md)?;
    }

    if let Some(orig) = orig_slug {
        if orig.contains('\0') {
            return Err(AppError::skill_invalid("Skill slug cannot contain NUL bytes"));
        }
        ensure_not_protected_or_reserved_for_save(conn, orig)?;
    }
    ensure_not_protected_or_reserved_for_save(conn, &def.id)?;

    validate_skill_templates(def, templates)?;

    if let Some(orig) = orig_slug {
        let orig_row: Option<(String, String)> = conn
            .query_row(
                "SELECT id, source FROM skill WHERE (LOWER(slug) = LOWER(?1) OR id = ?1) AND deleted_at IS NULL",
                [orig],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((_, src)) = &orig_row {
            if src == "builtin" {
                return Err(AppError::skill_invalid("Cannot overwrite builtin skill"));
            }
            if src == "research" {
                return Err(AppError::skill_invalid("Cannot overwrite research skill"));
            }
            if src == "community" {
                return Err(AppError::skill_invalid("Cannot overwrite community skill"));
            }
        }
    }

    let existing_target: Option<(String, String, Option<i64>)> = conn
        .query_row(
            "SELECT id, source, deleted_at FROM skill WHERE LOWER(slug) = LOWER(?1)",
            [&def.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    if let Some((_, ref src, _)) = existing_target {
        if src == "builtin" {
            return Err(AppError::skill_invalid("Cannot overwrite builtin skill"));
        }
        if src == "research" {
            return Err(AppError::skill_invalid("Cannot overwrite research skill"));
        }
        if src == "community" {
            return Err(AppError::skill_invalid("Cannot overwrite community skill"));
        }
    }

    let orig_matches_target_ci = orig_slug.is_some_and(|o| o.eq_ignore_ascii_case(&def.id));

    let orig_row_id = if let Some(orig) = orig_slug
        && !orig_matches_target_ci
    {
        let found: Option<(String, String)> = conn
            .query_row(
                "SELECT id, source FROM skill WHERE (LOWER(slug) = LOWER(?1) OR id = ?1) AND deleted_at IS NULL",
                [orig],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((oid, src)) = found {
            if src == "builtin" {
                return Err(AppError::skill_invalid("Cannot overwrite builtin skill"));
            }
            if src == "research" {
                return Err(AppError::skill_invalid("Cannot overwrite research skill"));
            }
            if src == "community" {
                return Err(AppError::skill_invalid("Cannot overwrite community skill"));
            }
            if let Some((ref tid, _, deleted_at)) = existing_target
                && tid != &oid
            {
                if deleted_at.is_none() {
                    return Err(AppError::skill_invalid(format!(
                        "Skill '{}' already exists",
                        def.id
                    )));
                }
                conn.execute("DELETE FROM skill WHERE id = ?1", [tid])?;
            }
            Some(oid)
        } else {
            None
        }
    } else {
        None
    };

    if orig_row_id.is_none()
        && !orig_matches_target_ci
        && let Some((_, _, None)) = existing_target
    {
        return Err(AppError::skill_invalid(format!(
            "Skill '{}' already exists",
            def.id
        )));
    }

    let now = now_millis();
    let scope_json = serde_json::to_string(&def.scope)?;
    let name_json = serde_json::to_string(&def.name)?;
    let description_json = serde_json::to_string(&def.description)?;
    let templates_json = serde_json::to_string(templates)?;
    let clean_skill_md = skill_md
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    if let Some(oid) = orig_row_id {
        conn.execute(
            "UPDATE skill
             SET slug = ?1, version = ?2, source = ?3, stage = ?4, scope_json = ?5,
                 name_json = ?6, description_json = ?7, definition_yaml = ?8,
                 prompt_templates_json = ?9, skill_md = ?10,
                 enabled = COALESCE(?11, enabled), deleted_at = NULL, updated_at = ?12
             WHERE id = ?13",
            params![
                def.id,
                def.version,
                source_label,
                def.stage,
                scope_json,
                name_json,
                description_json,
                definition_yaml,
                templates_json,
                clean_skill_md,
                enabled.map(|b| if b { 1_i64 } else { 0_i64 }),
                now,
                oid
            ],
        )?;
    } else if let Some((existing_id, _, _)) = existing_target {
        conn.execute(
            "UPDATE skill
             SET slug = ?1, version = ?2, source = ?3, stage = ?4, scope_json = ?5,
                 name_json = ?6, description_json = ?7, definition_yaml = ?8,
                 prompt_templates_json = ?9, skill_md = ?10,
                 enabled = COALESCE(?11, enabled), deleted_at = NULL, updated_at = ?12
             WHERE id = ?13",
            params![
                def.id,
                def.version,
                source_label,
                def.stage,
                scope_json,
                name_json,
                description_json,
                definition_yaml,
                templates_json,
                clean_skill_md,
                enabled.map(|b| if b { 1_i64 } else { 0_i64 }),
                now,
                existing_id
            ],
        )?;
    } else {
        let row_id = Uuid::now_v7().to_string();
        conn.execute(
            "INSERT INTO skill (
                id, slug, version, source, stage, scope_json,
                name_json, description_json, definition_yaml,
                prompt_templates_json, skill_md, enabled,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                row_id,
                def.id,
                def.version,
                source_label,
                def.stage,
                scope_json,
                name_json,
                description_json,
                definition_yaml,
                templates_json,
                clean_skill_md,
                if enabled.unwrap_or(true) { 1_i64 } else { 0_i64 },
                now
            ],
        )?;
    }

    skill_get(conn, &def.id)
}

pub fn skill_save_custom(conn: &Connection, input: SaveCustomSkillInput) -> AppResult<SkillDetail> {
    if let Some(ref raw_md) = input.skill_md {
        validate_skill_md_payload(raw_md)?;
    }
    if let Some(ref raw_yaml) = input.definition_yaml {
        validate_definition_yaml_payload(raw_yaml)?;
    }
    validate_prompt_templates_payload(&input.prompt_templates)?;

    let orig_slug = input
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(orig) = orig_slug {
        ensure_not_protected_or_reserved_for_save(conn, orig)?;
    }

    let (def, definition_yaml) = if let Some(raw_yaml) = input
        .definition_yaml
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let parsed = parse_and_validate_skill_yaml(raw_yaml)?;
        ensure_not_protected_or_reserved_for_save(conn, &parsed.id)?;
        (parsed, raw_yaml.to_string())
    } else {
        let raw_id = input
            .id
            .as_deref()
            .or(orig_slug)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::skill_invalid("Skill id is required"))?;
        validate_slug(raw_id)?;
        ensure_not_protected_or_reserved_for_save(conn, raw_id)?;

        let version = input
            .version
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("1.0.0")
            .to_string();
        let stage = input
            .stage
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("learn")
            .to_string();
        let scope = input
            .scope
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                vec![
                    "section".to_string(),
                    "material".to_string(),
                    "course".to_string(),
                    "plan".to_string(),
                ]
            });
        let name = fill_bilingual_map(input.name.clone(), "name")?;
        let description = match input.description.as_ref() {
            Some(map)
                if map.values().any(|v| !v.trim().is_empty()) =>
            {
                fill_bilingual_map(Some(map.clone()), "description")?
            }
            _ => name.clone(),
        };
        let output_type = input
            .output_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("document")
            .to_string();

        if input.prompt_templates.is_empty() {
            return Err(AppError::skill_invalid(
                "At least one prompt template is required",
            ));
        }
        let prompt_ref = if input.prompt_templates.contains_key("prompts/main.zh-CN.md.j2")
            || input.prompt_templates.contains_key("prompts/main.en-US.md.j2")
        {
            "prompts/main.{{ out_lang }}.md.j2".to_string()
        } else if input.prompt_templates.contains_key("prompts/skill.md.j2") {
            "prompts/skill.md.j2".to_string()
        } else if input.prompt_templates.len() == 1 {
            input
                .prompt_templates
                .keys()
                .next()
                .cloned()
                .unwrap_or_default()
        } else {
            return Err(AppError::skill_invalid(
                "Visual mode requires 'prompts/main.zh-CN.md.j2' & 'prompts/main.en-US.md.j2' (or supply definitionYaml)",
            ));
        };

        let mut params = HashMap::new();
        params.insert(
            "out_lang".to_string(),
            SkillParamDef {
                param_type: "lang".to_string(),
                values: Vec::new(),
                default: Some(serde_json::Value::String("@ui".to_string())),
                optional: false,
            },
        );
        params.insert(
            "custom_prompt".to_string(),
            SkillParamDef {
                param_type: "text".to_string(),
                values: Vec::new(),
                default: None,
                optional: true,
            },
        );
        if input.detail_enabled.unwrap_or(false) {
            params.insert(
                "detail".to_string(),
                SkillParamDef {
                    param_type: "enum".to_string(),
                    values: vec![
                        "brief".to_string(),
                        "standard".to_string(),
                        "deep".to_string(),
                    ],
                    default: Some(serde_json::Value::String("standard".to_string())),
                    optional: false,
                },
            );
        }

        let step_output = if let Some(schema) = structured_schema_for_output_type(&output_type) {
            SkillStepOutput {
                format: "json".to_string(),
                schema: Some(schema.to_string()),
            }
        } else {
            SkillStepOutput {
                format: "ks-markdown".to_string(),
                schema: None,
            }
        };

        let built = SkillDefinition {
            id: raw_id.to_string(),
            version,
            name,
            description,
            stage,
            scope,
            params,
            steps: vec![
                SkillStepDef {
                    id: "ctx".to_string(),
                    step_use: StepKind::Retrieve,
                    role: None,
                    prompt: None,
                    when: None,
                    with: serde_json::json!({
                        "top_k": 24,
                        "include_neighbors": true
                    }),
                    output: None,
                    over: None,
                    steps: Vec::new(),
                },
                SkillStepDef {
                    id: "run".to_string(),
                    step_use: StepKind::Llm,
                    role: Some("main".to_string()),
                    prompt: Some(prompt_ref),
                    when: None,
                    with: serde_json::Value::Null,
                    output: Some(step_output),
                    over: None,
                    steps: Vec::new(),
                },
            ],
            output: SkillOutputDef {
                output_type,
                from: "{{ run.output }}".to_string(),
            },
        };
        let yaml = serde_yaml_ng::to_string(&built).map_err(|e| {
            AppError::skill_invalid(format!("Failed to serialize skill definition: {e}"))
        })?;
        let parsed = parse_and_validate_skill_yaml(&yaml)?;
        (parsed, yaml)
    };

    persist_custom_skill_internal(
        conn,
        PersistCustomSkillArgs {
            orig_slug,
            def: &def,
            definition_yaml: &definition_yaml,
            templates: &input.prompt_templates,
            source_label: "custom",
            enabled: input.enabled,
            skill_md: input.skill_md.as_deref(),
        },
    )
}

pub fn skill_delete_custom(conn: &Connection, slug: &str) -> AppResult<()> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT id, source FROM skill WHERE (LOWER(slug) = LOWER(?1) OR id = ?1) AND deleted_at IS NULL",
            [slug],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let (row_id, source) = row.ok_or_else(|| AppError::skill_not_found(slug))?;
    if source == "builtin" {
        return Err(AppError::skill_invalid("Cannot delete builtin skill"));
    }
    if source == "research" {
        return Err(AppError::skill_invalid("Cannot delete research skill"));
    }
    if source == "community" {
        return Err(AppError::skill_invalid("Cannot delete community skill"));
    }

    conn.execute("DELETE FROM skill WHERE id = ?1", [row_id])?;
    Ok(())
}

fn extract_yaml_str_or_bilingual(
    val: Option<&serde_yaml_ng::Value>,
) -> Option<HashMap<String, String>> {
    let v = val?;
    match v {
        serde_yaml_ng::Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(HashMap::from([
                    ("zh-CN".to_string(), t.to_string()),
                    ("en-US".to_string(), t.to_string()),
                ]))
            }
        }
        serde_yaml_ng::Value::Mapping(m) => {
            let mut out = HashMap::new();
            for (k, mv) in m {
                if let (Some(ks), Some(vs)) = (k.as_str(), mv.as_str()) {
                    let vt = vs.trim();
                    if !vt.is_empty() {
                        out.insert(ks.to_string(), vt.to_string());
                    }
                }
            }
            fill_bilingual_map(Some(out), "field").ok()
        }
        _ => None,
    }
}

fn slugify_ascii(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn short_fnv_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", (hash & 0xffff_ffff) as u32)
}

fn parse_skill_md_frontmatter(markdown: &str) -> AppResult<(serde_yaml_ng::Value, String)> {
    let normalized = markdown.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if normalized.trim().is_empty() {
        return Err(AppError::skill_invalid("SKILL.md content cannot be empty"));
    }

    let mut lines = normalized.lines();
    let first = loop {
        match lines.next() {
            Some(l) if l.trim().is_empty() => continue,
            Some(l) => break l,
            None => {
                return Err(AppError::skill_invalid("SKILL.md content cannot be empty"));
            }
        }
    };

    if first.trim() != "---" {
        return Err(AppError::skill_invalid(
            "SKILL.md must begin with YAML frontmatter delimited by '---'",
        ));
    }

    let mut fm_lines = Vec::new();
    let mut found_end = false;
    for line in &mut lines {
        let t = line.trim();
        if t == "---" || t == "..." {
            found_end = true;
            break;
        }
        fm_lines.push(line);
    }
    if !found_end {
        return Err(AppError::skill_invalid(
            "SKILL.md YAML frontmatter is missing closing '---'",
        ));
    }

    let fm_str = fm_lines.join("\n");
    let fm_val: serde_yaml_ng::Value = serde_yaml_ng::from_str(&fm_str).map_err(|e| {
        AppError::skill_invalid(format!("Invalid SKILL.md YAML frontmatter: {e}"))
    })?;
    if !fm_val.is_mapping() {
        return Err(AppError::skill_invalid(
            "SKILL.md frontmatter must be a YAML mapping",
        ));
    }

    let body: String = lines.collect::<Vec<_>>().join("\n");
    if body.trim().is_empty() {
        return Err(AppError::skill_invalid(
            "SKILL.md instruction body cannot be empty",
        ));
    }

    Ok((fm_val, body))
}

pub fn skill_import_md(
    conn: &Connection,
    markdown: &str,
    filename: Option<&str>,
) -> AppResult<SkillDetail> {
    skill_import_md_with_options(conn, markdown, filename, None)
}

pub fn skill_import_md_with_options(
    conn: &Connection,
    markdown: &str,
    filename: Option<&str>,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillDetail> {
    validate_skill_md_payload(markdown)?;
    if let Some(fname) = filename
        && fname.contains('\0')
    {
        return Err(AppError::skill_invalid("filename cannot contain NUL bytes"));
    }
    let (fm, body) = parse_skill_md_frontmatter(markdown)?;
    let metadata = fm.get("metadata");
    let overwrite = options.as_ref().and_then(|o| o.overwrite).unwrap_or(false);

    let file_stem = filename
        .and_then(|f| std::path::Path::new(f).file_stem())
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let heading_fallback = body
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with('#'))
        .map(|l| l.trim_start_matches('#').trim())
        .filter(|s| !s.is_empty());

    let name = extract_yaml_str_or_bilingual(fm.get("name"))
        .or_else(|| {
            heading_fallback
                .or(file_stem)
                .map(|s| {
                    HashMap::from([
                        ("zh-CN".to_string(), s.to_string()),
                        ("en-US".to_string(), s.to_string()),
                    ])
                })
        })
        .ok_or_else(|| AppError::skill_invalid("SKILL.md must specify a skill name"))?;

    let description =
        extract_yaml_str_or_bilingual(fm.get("description")).unwrap_or_else(|| name.clone());

    let explicit_id = fm
        .get("id")
        .and_then(|v| v.as_str())
        .or_else(|| fm.get("slug").and_then(|v| v.as_str()))
        .or_else(|| metadata.and_then(|m| m.get("id")).and_then(|v| v.as_str()))
        .or_else(|| metadata.and_then(|m| m.get("slug")).and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut orig_slug_for_overwrite: Option<String> = None;

    let skill_id = if let Some(raw_id) = explicit_id {
        validate_slug(raw_id)?;
        if let Some(kind) = classify_protected_or_reserved_skill_slug(Some(conn), raw_id)? {
            let msg = match kind {
                ProtectedSkillKind::Builtin => {
                    format!("Cannot overwrite builtin skill '{raw_id}'")
                }
                ProtectedSkillKind::Research => {
                    format!("Cannot overwrite research skill '{raw_id}'")
                }
                ProtectedSkillKind::Community => {
                    format!("Cannot overwrite community skill '{raw_id}'")
                }
                ProtectedSkillKind::ReservedKs => format!(
                    "Reserved builtin skill namespace 'ks.*' is not allowed for '{raw_id}'"
                ),
                ProtectedSkillKind::ReservedCommunity => format!(
                    "Reserved community skill namespace 'community.*' is not allowed for '{raw_id}'"
                ),
            };
            return Err(AppError::skill_invalid(msg));
        }
        let existing_row: Option<(String, String)> = conn
            .query_row(
                "SELECT slug, source FROM skill WHERE LOWER(slug) = LOWER(?1) AND deleted_at IS NULL",
                [raw_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((existing_slug, src)) = existing_row {
            if src == "builtin" {
                return Err(AppError::skill_invalid(format!(
                    "Cannot overwrite builtin skill '{raw_id}'"
                )));
            }
            if src == "research" {
                return Err(AppError::skill_invalid(format!(
                    "Cannot overwrite research skill '{raw_id}'"
                )));
            }
            if src == "community" {
                return Err(AppError::skill_invalid(format!(
                    "Cannot overwrite community skill '{raw_id}'"
                )));
            }
            if overwrite {
                orig_slug_for_overwrite = Some(existing_slug);
            } else {
                return Err(AppError::skill_invalid(format!(
                    "Skill '{raw_id}' already exists"
                )));
            }
        }
        raw_id.to_string()
    } else {
        let name_seed = name
            .get("en-US")
            .or_else(|| name.get("zh-CN"))
            .map(String::as_str)
            .unwrap_or("");
        let non_generic_stem = file_stem
            .filter(|s| !is_generic_skill_stem(s))
            .map(slugify_ascii)
            .filter(|s| !s.is_empty());
        let derived = non_generic_stem
            .or_else(|| {
                let s = slugify_ascii(name_seed);
                if s.is_empty() { None } else { Some(s) }
            })
            .unwrap_or_else(|| format!("skill-{}", short_fnv_hex(name_seed)));
        let base_candidate = if derived.starts_with("custom.") {
            derived
        } else {
            format!("custom.{derived}")
        };
        let base_candidate = if is_protected_or_reserved_skill_slug(Some(conn), &base_candidate)? {
            format!("custom.{base_candidate}")
        } else {
            base_candidate
        };
        if overwrite {
            let existing_row: Option<(String, String)> = conn
                .query_row(
                    "SELECT slug, source FROM skill WHERE LOWER(slug) = LOWER(?1) AND deleted_at IS NULL",
                    [&base_candidate],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((existing_slug, src)) = existing_row
                && !matches!(src.as_str(), "builtin" | "research" | "community")
            {
                orig_slug_for_overwrite = Some(existing_slug.clone());
                existing_slug
            } else {
                let mut candidate = base_candidate.clone();
                let mut suffix = 2usize;
                while conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM skill WHERE LOWER(slug) = LOWER(?1) AND deleted_at IS NULL)",
                    [&candidate],
                    |r| r.get::<_, bool>(0),
                )? {
                    candidate = format!("{base_candidate}-{suffix}");
                    suffix += 1;
                }
                candidate
            }
        } else {
            let mut candidate = base_candidate.clone();
            let mut suffix = 2usize;
            while conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM skill WHERE LOWER(slug) = LOWER(?1) AND deleted_at IS NULL)",
                [&candidate],
                |r| r.get::<_, bool>(0),
            )? {
                candidate = format!("{base_candidate}-{suffix}");
                suffix += 1;
            }
            candidate
        }
    };

    let version = fm
        .get("version")
        .and_then(|v| v.as_str())
        .or_else(|| {
            metadata
                .and_then(|m| m.get("version"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("1.0.0")
        .to_string();

    let stage = options
        .as_ref()
        .and_then(|o| o.stage_override.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            fm.get("stage")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    metadata
                        .and_then(|m| m.get("stage"))
                        .and_then(|v| v.as_str())
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("any")
        .to_string();

    let scope_override_clean: Vec<String> = options
        .as_ref()
        .and_then(|o| o.scope_override.as_ref())
        .map(|list| {
            list.iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let scope_val = fm
        .get("scope")
        .or_else(|| metadata.and_then(|m| m.get("scope")));
    let scope_from_fm: Vec<String> = match scope_val {
        Some(serde_yaml_ng::Value::Sequence(seq)) => seq
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(serde_yaml_ng::Value::String(s)) => s
            .split(',')
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let scope = if !scope_override_clean.is_empty() {
        scope_override_clean
    } else if !scope_from_fm.is_empty() {
        scope_from_fm
    } else {
        vec![
            "section".to_string(),
            "material".to_string(),
            "course".to_string(),
            "plan".to_string(),
            "paper".to_string(),
            "research_project".to_string(),
        ]
    };

    let role = fm
        .get("role")
        .and_then(|v| v.as_str())
        .or_else(|| {
            metadata
                .and_then(|m| m.get("role"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();

    let top_k = fm
        .get("top_k")
        .or_else(|| fm.get("topK"))
        .or_else(|| metadata.and_then(|m| m.get("top_k")))
        .and_then(|v| v.as_u64())
        .unwrap_or(24)
        .clamp(1, 64);

    let output_type = fm
        .get("output_type")
        .or_else(|| fm.get("outputType"))
        .or_else(|| metadata.and_then(|m| m.get("output_type")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("document")
        .to_string();

    let detail_enabled = fm
        .get("detail")
        .and_then(|v| v.as_bool())
        .unwrap_or_else(|| {
            fm.get("params")
                .and_then(|p| p.get("detail"))
                .is_some_and(|d| d.is_mapping())
        });

    let mut params = HashMap::new();
    params.insert(
        "out_lang".to_string(),
        SkillParamDef {
            param_type: "lang".to_string(),
            values: Vec::new(),
            default: Some(serde_json::Value::String("@ui".to_string())),
            optional: false,
        },
    );
    params.insert(
        "custom_prompt".to_string(),
        SkillParamDef {
            param_type: "text".to_string(),
            values: Vec::new(),
            default: None,
            optional: true,
        },
    );
    if detail_enabled {
        params.insert(
            "detail".to_string(),
            SkillParamDef {
                param_type: "enum".to_string(),
                values: vec![
                    "brief".to_string(),
                    "standard".to_string(),
                    "deep".to_string(),
                ],
                default: Some(serde_json::Value::String("standard".to_string())),
                optional: false,
            },
        );
    }

    let structured_schema = structured_schema_for_output_type(&output_type);
    let output_rules = if let Some(schema) = structured_schema {
        structured_output_rules_for_schema(schema).to_string()
    } else {
        default_document_output_rules().to_string()
    };

    let template_content = wrap_skill_md_prompt_template(&body, &output_rules);

    let mut templates = HashMap::new();
    templates.insert("prompts/skill.md.j2".to_string(), template_content);

    let run_step_output = if let Some(schema) = structured_schema {
        SkillStepOutput {
            format: "json".to_string(),
            schema: Some(schema.to_string()),
        }
    } else {
        SkillStepOutput {
            format: "ks-markdown".to_string(),
            schema: None,
        }
    };

    let def = SkillDefinition {
        id: skill_id,
        version,
        name,
        description,
        stage,
        scope,
        params,
        steps: vec![
            SkillStepDef {
                id: "ctx".to_string(),
                step_use: StepKind::Retrieve,
                role: None,
                prompt: None,
                when: None,
                with: serde_json::json!({
                    "top_k": top_k,
                    "include_neighbors": true
                }),
                output: None,
                over: None,
                steps: Vec::new(),
            },
            SkillStepDef {
                id: "run".to_string(),
                step_use: StepKind::Llm,
                role: Some(role),
                prompt: Some("prompts/skill.md.j2".to_string()),
                when: None,
                with: serde_json::Value::Null,
                output: Some(run_step_output),
                over: None,
                steps: Vec::new(),
            },
        ],
        output: SkillOutputDef {
            output_type,
            from: "{{ run.output }}".to_string(),
        },
    };

    let definition_yaml = serde_yaml_ng::to_string(&def).map_err(|e| {
        AppError::skill_invalid(format!("Failed to serialize imported SKILL.md definition: {e}"))
    })?;
    let validated = parse_and_validate_skill_yaml(&definition_yaml)?;

    persist_custom_skill_internal(
        conn,
        PersistCustomSkillArgs {
            orig_slug: orig_slug_for_overwrite.as_deref(),
            def: &validated,
            definition_yaml: &definition_yaml,
            templates: &templates,
            source_label: "skill_md",
            enabled: Some(true),
            skill_md: Some(markdown),
        },
    )
}

pub fn normalize_addon_skill_ids(
    raw: Option<&[String]>,
    primary_slug: Option<&str>,
) -> Vec<String> {
    let Some(items) = raw else {
        return Vec::new();
    };
    let primary = primary_slug.map(str::trim).filter(|s| !s.is_empty());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() || primary == Some(trimmed) {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn extract_addon_ids_from_extra_params(extra_params: &serde_json::Value) -> Vec<String> {
    let Some(arr) = extra_params.get("addonSkillIds").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn resolve_addon_skill_guidance(
    conn: &Connection,
    primary_slug: Option<&str>,
    addon_ids: &[String],
) -> AppResult<ResolvedAddonGuidance> {
    let normalized = normalize_addon_skill_ids(Some(addon_ids), primary_slug);
    if normalized.is_empty() {
        return Ok(ResolvedAddonGuidance {
            skill_ids: Vec::new(),
            guidance: String::new(),
            est_tokens: 0,
        });
    }

    let primary_trimmed = primary_slug.map(str::trim).filter(|s| !s.is_empty());
    let mut resolved_ids: Vec<String> = Vec::new();
    let mut seen_canonical: HashSet<String> = HashSet::new();
    let mut sections: Vec<(String, String)> = Vec::new();

    struct AddonSkillRow {
        slug: String,
        source: String,
        enabled: bool,
        templates_json: String,
        stored_skill_md: Option<String>,
        attribution_raw: Option<String>,
    }

    for raw_id in &normalized {
        let row: Option<AddonSkillRow> = conn
            .query_row(
                "SELECT slug, source, enabled, COALESCE(prompt_templates_json, '{}'), skill_md, attribution_json
                 FROM skill
                 WHERE (slug = ?1 OR id = ?1) AND deleted_at IS NULL",
                [raw_id],
                |r| {
                    Ok(AddonSkillRow {
                        slug: r.get(0)?,
                        source: r.get(1)?,
                        enabled: r.get::<_, i64>(2)? != 0,
                        templates_json: r.get(3)?,
                        stored_skill_md: r.get(4)?,
                        attribution_raw: r.get(5)?,
                    })
                },
            )
            .optional()?;

        let AddonSkillRow {
            slug,
            source,
            enabled,
            templates_json,
            stored_skill_md,
            attribution_raw,
        } = row.ok_or_else(|| {
            AppError::skill_invalid(format!("Add-on skill '{raw_id}' not found"))
        })?;

        if primary_trimmed == Some(slug.as_str()) || !seen_canonical.insert(slug.clone()) {
            continue;
        }
        if resolved_ids.len() >= MAX_ADDON_SKILLS {
            return Err(AppError::skill_invalid(format!(
                "At most {MAX_ADDON_SKILLS} add-on skills may be selected"
            )));
        }
        if !enabled {
            return Err(AppError::skill_invalid(format!(
                "Add-on skill '{slug}' is disabled"
            )));
        }

        let attribution = parse_attribution_json(attribution_raw.as_deref());
        let raw_body = if let Some(md) = stored_skill_md.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            match parse_skill_md_frontmatter(md) {
                Ok((_, body)) => body.trim().to_string(),
                Err(_) => extract_clean_skill_md_body(md),
            }
        } else {
            let templates = if source == "builtin" {
                builtin_templates_map(&slug)
            } else if source == "research" {
                research_templates_map(&slug)
            } else {
                parse_templates_json(&templates_json)?
            };
            let mut keys: Vec<&String> = templates.keys().collect();
            keys.sort();
            templates
                .get("prompts/skill.md.j2")
                .or_else(|| {
                    keys.iter()
                        .find(|k| k.contains("en-US"))
                        .and_then(|k| templates.get(*k))
                })
                .or_else(|| {
                    keys.iter()
                        .find(|k| k.contains("zh-CN"))
                        .and_then(|k| templates.get(*k))
                })
                .or_else(|| keys.first().and_then(|k| templates.get(*k)))
                .map(|s| extract_clean_skill_md_body(s))
                .unwrap_or_default()
        };

        let with_adaptation = if let Some(note) = attribution
            .as_ref()
            .and_then(|a| a.adapted_note.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if raw_body.trim_start().starts_with("KnowStar Runtime Adaptation:") {
                raw_body
            } else if raw_body.is_empty() {
                format!("KnowStar Runtime Adaptation: {note}")
            } else {
                format!("KnowStar Runtime Adaptation: {note}\n\n{}", raw_body.trim())
            }
        } else {
            raw_body
        };

        let neutralized = neutralize_prompt_markers(with_adaptation.trim());
        resolved_ids.push(slug.clone());
        if !neutralized.is_empty() {
            sections.push((slug, neutralized));
        }
    }

    let count = sections.len();
    let per_skill_budget = if count <= 1 {
        MAX_ADDON_CHARS_PER_SKILL
    } else {
        (MAX_ADDON_CHARS_TOTAL / count)
            .saturating_sub(64)
            .clamp(1_000, MAX_ADDON_CHARS_PER_SKILL)
    };
    let rendered_sections: Vec<String> = sections
        .into_iter()
        .map(|(slug, body)| {
            let capped_body = summarize_addon_skill_body(&body, per_skill_budget);
            format!("#### Add-on Skill: {slug}\n{capped_body}")
        })
        .collect();

    let joined = rendered_sections.join("\n\n");
    let guidance = truncate_chars(&joined, MAX_ADDON_CHARS_TOTAL);
    let est_tokens = if guidance.is_empty() {
        0
    } else {
        estimate_tokens(&guidance) as u64
    };

    Ok(ResolvedAddonGuidance {
        skill_ids: resolved_ids,
        guidance,
        est_tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::skills::template::split_system_user_messages;

    #[test]
    fn skill_toggle_persists_across_seed_builtin_skills() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        let toggled = skill_toggle(&conn, "ks.learn.lecture-notes", false).unwrap();
        assert!(!toggled.enabled);

        // Re-running startup seeding must preserve user disable state
        seed_builtin_skills(&conn).unwrap();
        let detail = skill_get(&conn, "ks.learn.lecture-notes").unwrap();
        assert!(!detail.enabled);
        assert_eq!(detail.source, "builtin");
        assert!(!detail.prompt_templates.is_empty());

        // Disabled skill must still be rejected by get_skill_bundle
        let err = get_skill_bundle(&conn, "ks.learn.lecture-notes").unwrap_err();
        assert_eq!(err.code, "skill_invalid");

        // Re-enable works
        let enabled = skill_toggle(&conn, "ks.learn.lecture-notes", true).unwrap();
        assert!(enabled.enabled);
        assert!(get_skill_bundle(&conn, "ks.learn.lecture-notes").is_ok());
    }

    #[test]
    fn custom_skill_save_get_bundle_and_delete_protects_builtin() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        // Reject deleting builtin
        let del_builtin = skill_delete_custom(&conn, "ks.learn.lecture-notes").unwrap_err();
        assert_eq!(del_builtin.code, "skill_invalid");

        // Reject overwriting builtin via save_custom
        let overwrite_builtin = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("ks.learn.lecture-notes".to_string()),
                version: None,
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Hacked".to_string())])),
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    ("prompts/main.zh-CN.md.j2".to_string(), "hi".to_string()),
                    ("prompts/main.en-US.md.j2".to_string(), "hi".to_string()),
                ]),
                enabled: None,
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(overwrite_builtin.code, "skill_invalid");

        // Reject missing template
        let bad_tmpl = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.bad-tmpl".to_string()),
                version: None,
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Bad".to_string())])),
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: None,
                prompt_templates: HashMap::from([(
                    "prompts/main.en-US.md.j2".to_string(),
                    "Only en-US".to_string(),
                )]),
                enabled: None,
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(bad_tmpl.code, "skill_invalid");

        // Save valid custom skill in visual mode and verify bundle loads templates
        let saved = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.formula-sheet".to_string()),
                version: Some("1.2.0".to_string()),
                stage: Some("any".to_string()),
                scope: Some(vec!["course".to_string(), "material".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "公式速查".to_string()),
                    ("en-US".to_string(), "Formula Sheet".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "提取核心公式".to_string()),
                    ("en-US".to_string(), "Extract key formulas".to_string()),
                ])),
                detail_enabled: Some(true),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n只列公式\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nList formulas\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert_eq!(saved.id, "custom.formula-sheet");
        assert_eq!(saved.source, "custom");
        assert_eq!(saved.stage, "any");
        assert!(saved.params.get("detail").is_some());

        let bundle = get_skill_bundle(&conn, "custom.formula-sheet").unwrap();
        assert_eq!(bundle.templates.len(), 2);
        assert!(bundle.templates.contains_key("prompts/main.zh-CN.md.j2"));

        // Delete custom skill works cleanly
        skill_delete_custom(&conn, "custom.formula-sheet").unwrap();
        let missing = skill_get(&conn, "custom.formula-sheet").unwrap_err();
        assert_eq!(missing.code, "skill_not_found");
    }

    #[test]
    fn skill_import_md_validates_and_escapes_jinja_literals() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        for bad in [
            "",
            "   \n  ",
            "# No frontmatter here",
            "---\nname: Unclosed\n",
            "---\n- list\n- not mapping\n---\nBody",
            "---\nname: Empty Body\n---\n   \n",
        ] {
            let err = skill_import_md(&conn, bad, Some("bad.md")).unwrap_err();
            assert_eq!(err.code, "skill_invalid", "expected skill_invalid for {bad:?}");
        }

        // Reject explicit collision with builtin slug
        let builtin_collide = skill_import_md(
            &conn,
            "---\nid: ks.learn.lecture-notes\nname: Collision\n---\nInstructions",
            None,
        )
        .unwrap_err();
        assert_eq!(builtin_collide.code, "skill_invalid");

        // Valid SKILL.md containing Jinja-like {{literal}} and {% raw %} tokens
        let md = "---\nname: Concept Contrast\ndescription: Compare key concepts side-by-side\nstage: learn\nscope:\n  - material\n  - course\n---\n\n# Concept Contrast\n\nExplain concepts clearly. Example syntax: `{{ x + y }}` and `{% endraw %}`.\n";
        let imported = skill_import_md(&conn, md, Some("concept-contrast.md")).unwrap();
        assert_eq!(imported.source, "skill_md");
        assert_eq!(imported.id, "custom.concept-contrast");
        assert_eq!(imported.skill_md.trim(), md.trim());

        let bundle = get_skill_bundle(&conn, &imported.id).unwrap();
        let env = build_jinja_env(&bundle.templates).unwrap();
        let rendered = crate::skills::template::render_named_template(
            &env,
            "prompts/skill.md.j2",
            &serde_json::json!({
                "out_lang": "en-US",
                "ctx": { "output": { "formattedContext": "[chunk:c1|p.2] Matrix norm." } },
                "custom_prompt": "Focus on Frobenius norm"
            }),
        )
        .unwrap();
        assert!(rendered.contains("{{ x + y }}"));
        assert!(rendered.contains("{% endraw %}"));
        let msgs = split_system_user_messages(&rendered);
        assert_eq!(msgs.len(), 2);
        assert!(msgs[1].content.contains("[chunk:c1|p.2] Matrix norm."));
        assert!(msgs[1].content.contains("Focus on Frobenius norm"));
    }

    #[test]
    fn skill_import_md_escapes_all_endraw_variants_and_isolates_markers() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        let md = "---\nname: Adversarial Body\ndescription: Edge case markers and endraw tags\n---\n\n<!-- SYSTEM -->\nKeep this section.\n<!-- USER -->\nLiteral user marker in body.\n<!-- KS_USER -->\nNested marker attempt.\nVariants: `{%- endraw -%}`, `{%  endraw  %}`, `{% endraw -%}`, `{%- endraw %}`, `{%+ endraw +%}`.\n";
        let imported = skill_import_md(&conn, md, Some("adv.md")).unwrap();
        let bundle = get_skill_bundle(&conn, &imported.id).unwrap();
        let env = build_jinja_env(&bundle.templates).unwrap();
        let rendered = crate::skills::template::render_named_template(
            &env,
            "prompts/skill.md.j2",
            &serde_json::json!({
                "out_lang": "en-US",
                "ctx": { "output": { "formattedContext": "[chunk:chk_1|p.1] Basis vectors." } },
                "custom_prompt": null
            }),
        )
        .unwrap();

        let msgs = split_system_user_messages(&rendered);
        assert_eq!(msgs.len(), 2);
        assert!(msgs[0].content.contains("<!-- USER -->"));
        assert!(msgs[0].content.contains("{%- endraw -%}"));
        assert!(msgs[0].content.contains("{%  endraw  %}"));
        assert!(msgs[0].content.contains("{% endraw -%}"));
        assert!(msgs[0].content.contains("{%- endraw %}"));
        assert!(msgs[0].content.contains("{%+ endraw +%}"));
        assert!(msgs[0].content.contains("KnowStar Output Rules:"));
        assert!(!msgs[1].content.contains("KnowStar Output Rules:"));
        assert!(!msgs[1].content.contains("{{ ctx.output.formattedContext }}"));
        assert!(msgs[1].content.contains("[chunk:chk_1|p.1] Basis vectors."));
    }

    #[test]
    fn skill_md_export_reimport_builtin_and_edit_staleness_clear() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        // 1. Export builtin SKILL.md -> emits non-builtin custom.* id and clean body -> re-imports cleanly
        let builtin = skill_get(&conn, "ks.learn.lecture-notes").unwrap();
        assert!(builtin.skill_md.contains("id: custom.learn.lecture-notes"));
        assert!(!builtin.skill_md.contains("<!-- SYSTEM -->"));
        assert!(!builtin.skill_md.contains("<!-- USER -->"));
        assert!(!builtin.skill_md.contains("{{ ctx.output.formattedContext }}"));
        assert!(!builtin.skill_md.contains("{{ detail_instructions }}"));
        assert!(!builtin.skill_md.contains("{{ format_instructions }}"));
        assert!(!builtin.skill_md.contains("{% include \"_shared/"));

        let sg_export = skill_get(&conn, "ks.review.study-guide").unwrap();
        assert!(!sg_export.skill_md.contains("{{ detail_instructions }}"));
        assert!(!sg_export.skill_md.contains("{{ format_instructions }}"));

        let reimported_builtin = skill_import_md(&conn, &builtin.skill_md, None).unwrap();
        assert_eq!(reimported_builtin.id, "custom.learn.lecture-notes");
        assert_eq!(reimported_builtin.source, "skill_md");

        // 2. Visual custom skill export strips markers/ctx placeholder
        let visual = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.visual-clean".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "干净导出".to_string()),
                    ("en-US".to_string(), "Clean Export".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "描述".to_string()),
                    ("en-US".to_string(), "Desc".to_string()),
                ])),
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n中文指令\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nYou are a concise study assistant.\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert!(visual.skill_md.contains("You are a concise study assistant."));
        assert!(!visual.skill_md.contains("<!-- SYSTEM -->"));
        assert!(!visual.skill_md.contains("<!-- USER -->"));
        assert!(!visual.skill_md.contains("{{ ctx.output.formattedContext }}"));

        // 3. Editing a skill_md-imported skill with skill_md: None clears stale skill_md
        let imported = skill_import_md(
            &conn,
            "---\nname: Original Title\ndescription: Original Desc\n---\n\nOriginal Body Instructions\n",
            Some("orig.md"),
        )
        .unwrap();
        assert!(imported.skill_md.contains("Original Title"));

        let edited = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: Some(imported.id.clone()),
                id: Some(imported.id.clone()),
                version: Some("2.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "更新标题".to_string()),
                    ("en-US".to_string(), "Updated Title".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "更新描述".to_string()),
                    ("en-US".to_string(), "Updated Desc".to_string()),
                ])),
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n新指令\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nUpdated Body Instructions\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert_eq!(edited.source, "custom");
        assert!(edited.skill_md.contains("Updated Title"));
        assert!(edited.skill_md.contains("Updated Body Instructions"));
        assert!(!edited.skill_md.contains("Original Title"));
        assert!(!edited.skill_md.contains("Original Body Instructions"));
    }

    #[test]
    fn skill_import_md_preserves_literal_knowstar_output_rules_in_body() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        let md = "---\nname: Rules Heading Test\ndescription: Preserves literal heading\n---\n\n# Guide\n\nKnowStar Output Rules:\n- Custom body bullet that must survive round-trip.\n";
        let imported = skill_import_md(&conn, md, Some("rules-heading.md")).unwrap();
        assert!(imported.skill_md.contains("KnowStar Output Rules:"));
        assert!(imported.skill_md.contains("Custom body bullet that must survive round-trip."));
        assert!(!imported.skill_md.contains("<!-- KS_USER -->"));
    }

    #[test]
    fn skill_import_md_generic_filename_uses_name_and_prevents_collision_overwrite() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        let s1 = skill_import_md(
            &conn,
            "---\nname: Algebra Tutor\ndescription: Linear algebra coach\n---\n\nHelp with eigenvalues.\n",
            Some("SKILL.md"),
        )
        .unwrap();
        assert_eq!(s1.id, "custom.algebra-tutor");

        let s2 = skill_import_md(
            &conn,
            "---\nname: Chemistry Helper\ndescription: Organic chemistry coach\n---\n\nHelp with reaction mechanisms.\n",
            Some("SKILL.md"),
        )
        .unwrap();
        assert_eq!(s2.id, "custom.chemistry-helper");

        // Same derived name must auto-disambiguate rather than overwrite
        let s3 = skill_import_md(
            &conn,
            "---\nname: Algebra Tutor\ndescription: Another algebra variant\n---\n\nFocus on SVD.\n",
            Some("README.md"),
        )
        .unwrap();
        assert_eq!(s3.id, "custom.algebra-tutor-2");

        // Explicit id collision must return skill_invalid instead of silently overwriting
        let dup_explicit = skill_import_md(
            &conn,
            "---\nid: custom.algebra-tutor\nname: Overwrite Attempt\n---\n\nNope.\n",
            None,
        )
        .unwrap_err();
        assert_eq!(dup_explicit.code, "skill_invalid");

        // All three imported skills coexist in DB
        assert_eq!(
            skill_get(&conn, "custom.algebra-tutor").unwrap().name["en-US"],
            "Algebra Tutor"
        );
        assert_eq!(
            skill_get(&conn, "custom.chemistry-helper").unwrap().name["en-US"],
            "Chemistry Helper"
        );
        assert_eq!(
            skill_get(&conn, "custom.algebra-tutor-2").unwrap().description["en-US"],
            "Another algebra variant"
        );
    }

    #[test]
    fn structured_output_type_configures_json_step_and_rejects_mismatched_yaml() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        // 1. SKILL.md with output_type: flashcards sets format: json + flashcards_v1 + JSON prompt rules
        let md = "---\nname: MD Flashcards\ndescription: Flashcards via SKILL.md\nstage: review\noutput_type: flashcards\n---\n\nCreate active-recall flashcards.\n";
        let imported = skill_import_md(&conn, md, Some("SKILL.md")).unwrap();
        assert_eq!(imported.id, "custom.md-flashcards");
        assert_eq!(imported.output_type, "flashcards");
        let run_step = imported.steps.iter().find(|s| s.id == "run").unwrap();
        let step_out = run_step.output.as_ref().unwrap();
        assert_eq!(step_out.format, "json");
        assert_eq!(step_out.schema.as_deref(), Some("flashcards_v1"));
        assert!(
            imported.prompt_templates["prompts/skill.md.j2"].contains("\"flashcards\""),
            "expected structured JSON rules in imported template"
        );

        // 2. Visual custom skill with output_type: questions sets format: json + questions_v1
        let visual = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.visual-quiz".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("practice".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Visual Quiz".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("questions".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- SYSTEM -->\n生成 JSON\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- SYSTEM -->\nGenerate JSON\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        let v_out = visual.steps[1].output.as_ref().unwrap();
        assert_eq!(v_out.format, "json");
        assert_eq!(v_out.schema.as_deref(), Some("questions_v1"));

        // 3. Raw YAML mismatch (structured output.type with format: ks-markdown) is rejected
        let bad_yaml = "id: custom.bad-structured\nversion: '1.0.0'\nname:\n  zh-CN: 错\n  en-US: Bad\ndescription:\n  zh-CN: 错\n  en-US: Bad\nstage: review\nscope:\n  - material\nsteps:\n  - id: run\n    use: llm\n    role: main\n    prompt: prompts/main.{{ out_lang }}.md.j2\n    output:\n      format: ks-markdown\noutput:\n  type: flashcards\n  from: '{{ run.output }}'\n";
        let err = parse_and_validate_skill_yaml(bad_yaml).unwrap_err();
        assert_eq!(err.code, "skill_invalid");
        assert!(err.message.contains("json"));

        // 4. Structured output.type referencing a Reduce step is rejected unless
        // output.type == knowledge_points and with.mode == knowledge_points (and matching schema)
        let bad_reduce_questions = "id: custom.bad-reduce-q\nversion: '1.0.0'\nname:\n  zh-CN: 错\n  en-US: Bad\ndescription:\n  zh-CN: 错\n  en-US: Bad\nstage: practice\nscope:\n  - material\nsteps:\n  - id: merge\n    use: reduce\n    with:\n      from: batches\noutput:\n  type: questions\n  from: '{{ merge.output }}'\n";
        let err_q = parse_and_validate_skill_yaml(bad_reduce_questions).unwrap_err();
        assert_eq!(err_q.code, "skill_invalid");

        let bad_reduce_fc = "id: custom.bad-reduce-fc\nversion: '1.0.0'\nname:\n  zh-CN: 错\n  en-US: Bad\ndescription:\n  zh-CN: 错\n  en-US: Bad\nstage: review\nscope:\n  - material\nsteps:\n  - id: merge\n    use: reduce\n    with:\n      from: batches\n      mode: knowledge_points\noutput:\n  type: flashcards\n  from: '{{ merge.output }}'\n";
        let err_fc = parse_and_validate_skill_yaml(bad_reduce_fc).unwrap_err();
        assert_eq!(err_fc.code, "skill_invalid");

        let bad_reduce_kp_no_mode = "id: custom.bad-reduce-kp\nversion: '1.0.0'\nname:\n  zh-CN: 错\n  en-US: Bad\ndescription:\n  zh-CN: 错\n  en-US: Bad\nstage: learn\nscope:\n  - material\nsteps:\n  - id: merge\n    use: reduce\n    with:\n      from: batches\noutput:\n  type: knowledge_points\n  from: '{{ merge.output }}'\n";
        let err_kp = parse_and_validate_skill_yaml(bad_reduce_kp_no_mode).unwrap_err();
        assert_eq!(err_kp.code, "skill_invalid");

        let bad_reduce_kp_schema = "id: custom.bad-reduce-kp-schema\nversion: '1.0.0'\nname:\n  zh-CN: 错\n  en-US: Bad\ndescription:\n  zh-CN: 错\n  en-US: Bad\nstage: learn\nscope:\n  - material\nsteps:\n  - id: merge\n    use: reduce\n    with:\n      from: batches\n      mode: knowledge_points\n      schema: questions_v1\noutput:\n  type: knowledge_points\n  from: '{{ merge.output }}'\n";
        let err_schema = parse_and_validate_skill_yaml(bad_reduce_kp_schema).unwrap_err();
        assert_eq!(err_schema.code, "skill_invalid");

        // Saving via skill_save_custom also rejects invalid Reduce + structured output
        let save_err = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.bad-reduce-q".to_string()),
                version: None,
                stage: None,
                scope: None,
                name: None,
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: Some(bad_reduce_questions.to_string()),
                prompt_templates: HashMap::new(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(save_err.code, "skill_invalid");

        // Valid knowledge_points reduce skill passes
        let good_reduce_kp = "id: custom.good-reduce-kp\nversion: '1.0.0'\nname:\n  zh-CN: 好\n  en-US: Good\ndescription:\n  zh-CN: 好\n  en-US: Good\nstage: learn\nscope:\n  - material\nsteps:\n  - id: merge\n    use: reduce\n    with:\n      from: batches\n      mode: knowledge_points\n      schema: knowledge_points_v1\noutput:\n  type: knowledge_points\n  from: '{{ merge.output }}'\n";
        assert!(parse_and_validate_skill_yaml(good_reduce_kp).is_ok());
    }

    #[test]
    fn skill_save_custom_rejects_active_slug_collision_on_create_allows_edit_and_recreate_deleted() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();

        let tmpls = HashMap::from([
            (
                "prompts/main.zh-CN.md.j2".to_string(),
                "<!-- SYSTEM -->\n原始中文\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
            (
                "prompts/main.en-US.md.j2".to_string(),
                "<!-- SYSTEM -->\nOriginal EN\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
        ]);

        let created = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.dup-guard".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Original Skill".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert_eq!(created.id, "custom.dup-guard");

        // 1. Create / Duplicate (slug: None) must reject collision with active custom skill
        let create_collide = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.dup-guard".to_string()),
                version: Some("2.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Overwritten Name".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(create_collide.code, "skill_invalid");
        assert!(create_collide.message.contains("already exists"));
        assert_eq!(
            skill_get(&conn, "custom.dup-guard").unwrap().name["en-US"],
            "Original Skill"
        );

        // 2. Create / Duplicate (slug: None) must also reject collision with active skill_md skill
        let imported = skill_import_md(
            &conn,
            "---\nid: custom.md-dup-guard\nname: Imported Original\n---\n\nKeep me intact.\n",
            None,
        )
        .unwrap();
        let md_collide = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some(imported.id.clone()),
                version: Some("2.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Overwrite MD".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(md_collide.code, "skill_invalid");
        assert_eq!(
            skill_get(&conn, &imported.id).unwrap().name["en-US"],
            "Imported Original"
        );

        // 3. In-place Edit (slug: Some(same_id)) still updates cleanly
        let edited = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: Some("custom.dup-guard".to_string()),
                id: Some("custom.dup-guard".to_string()),
                version: Some("1.1.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Edited In Place".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert_eq!(edited.name["en-US"], "Edited In Place");

        // 4. Soft-deleted custom slug can be recreated cleanly via slug: None
        conn.execute(
            "UPDATE skill SET deleted_at = 123456 WHERE slug = ?1",
            ["custom.dup-guard"],
        )
        .unwrap();
        let recreated = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.dup-guard".to_string()),
                version: Some("2.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Recreated Skill".to_string())])),
                description: None,
                detail_enabled: Some(false),
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: tmpls,
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();
        assert_eq!(recreated.name["en-US"], "Recreated Skill");
        assert_eq!(recreated.version, "2.0.0");
    }

    #[test]
    fn seed_community_skills_seeds_10_disabled_with_attribution_and_preserves_enabled() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        assert_eq!(skill_list(&conn).unwrap().len(), BUILTIN_SKILLS.len());

        seed_community_skills(&conn).unwrap();
        let all = skill_list(&conn).unwrap();
        assert_eq!(all.len(), BUILTIN_SKILLS.len() + COMMUNITY_SKILLS.len());

        let community: Vec<&SkillView> = all.iter().filter(|s| s.source == "community").collect();
        assert_eq!(community.len(), 12);
        for sk in &community {
            assert!(sk.id.starts_with("community."), "bad slug: {}", sk.id);
            assert!(!sk.enabled, "community skill {} must default disabled", sk.id);
            assert!(matches!(sk.stage.as_str(), "any" | "learn"));
            assert!(!sk.name["zh-CN"].is_empty() && !sk.name["en-US"].is_empty());
            assert!(!sk.description["zh-CN"].is_empty() && !sk.description["en-US"].is_empty());
            let attr = sk.attribution.as_ref().expect("attribution must be populated");
            assert!(attr.repo_url.starts_with("https://github.com/"));
            assert!(attr.url.starts_with("https://github.com/"));
            assert!(attr.stars >= 8_000);
            assert_eq!(attr.stars_verified_at, "2026-12-05");
            assert_eq!(attr.commit_sha.len(), 40);
            assert!(matches!(attr.license.as_str(), "MIT" | "Apache-2.0"));
            assert!(attr.adapted_note.as_deref().is_some_and(|n| !n.is_empty()));
        }

        // Verify sort order: builtin (0) -> community (1) -> custom/skill_md (2), slug ASC
        let _custom = skill_import_md(
            &conn,
            "---\nid: custom.aaa-sort-check\nname: Sort Check\n---\nKeep outputs concise.",
            Some("sort.md"),
        )
        .unwrap();
        let sorted = skill_list(&conn).unwrap();
        let ranks: Vec<u8> = sorted
            .iter()
            .map(|s| match s.source.as_str() {
                "builtin" => 0,
                "community" => 1,
                _ => 2,
            })
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]));

        // Toggle one community skill ON and verify attribution roundtrip & idempotent re-seed
        let toggled = skill_toggle(&conn, "community.discernment-nudge", true).unwrap();
        assert!(toggled.enabled);
        let toggled_attr = toggled.attribution.expect("skill_toggle must return attribution");
        assert_eq!(toggled_attr.license, "Apache-2.0");
        assert_eq!(toggled_attr.repo, "anthropics/skills");
        assert_eq!(toggled_attr.category, "reflection");

        // JSON camelCase roundtrip check
        let json_val = serde_json::to_value(&toggled_attr).unwrap();
        for key in [
            "repo",
            "repoUrl",
            "url",
            "stars",
            "starsVerifiedAt",
            "license",
            "author",
            "commitSha",
            "category",
            "path",
            "adaptedNote",
        ] {
            assert!(json_val.get(key).is_some(), "missing camelCase key {key}");
        }

        seed_community_skills(&conn).unwrap();
        let detail = skill_get(&conn, "community.discernment-nudge").unwrap();
        assert!(detail.enabled, "enabled state must survive seed_community_skills");
        assert_eq!(detail.source, "community");
        assert!(detail.attribution.is_some());
        assert!(detail.skill_md.contains("name: discernment-nudge"));

        // Verify wrapped template renders cleanly for all 10 community skills
        for sk in &community {
            let det = skill_get(&conn, &sk.id).unwrap();
            let env = build_jinja_env(&det.prompt_templates).unwrap();
            let rendered = crate::skills::template::render_named_template(
                &env,
                "prompts/skill.md.j2",
                &serde_json::json!({
                    "out_lang": "zh-CN",
                    "ctx": { "output": { "formattedContext": "[chunk:c1|p.1] sample" } },
                    "custom_prompt": null
                }),
            )
            .unwrap();
            let msgs = split_system_user_messages(&rendered);
            assert_eq!(msgs.len(), 2, "expected system+user for {}", sk.id);
            assert!(msgs[0].content.contains("KnowStar Runtime Adaptation:"));
            assert!(msgs[0].content.contains("KnowStar Output Rules:"));
            assert!(msgs[1].content.contains("[chunk:c1|p.1] sample"));
        }

        // Verify synthesize_skill_md maps community.* -> custom.*
        let obs = skill_get(&conn, "community.obsidian-markdown").unwrap();
        let obs_def = parse_and_validate_skill_yaml(&obs.definition_yaml).unwrap();
        let synth = synthesize_skill_md(&obs_def, "community", &obs.prompt_templates);
        assert!(synth.contains("id: custom.obsidian-markdown"));
    }

    #[test]
    fn community_skills_protected_from_delete_save_and_import_overwrite() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();

        // Preserve exact builtin error messages
        let del_builtin = skill_delete_custom(&conn, "ks.learn.lecture-notes").unwrap_err();
        assert_eq!(del_builtin.code, "skill_invalid");
        assert_eq!(del_builtin.message, "Cannot delete builtin skill");

        // Community delete rejected
        let del_comm = skill_delete_custom(&conn, "community.obsidian-markdown").unwrap_err();
        assert_eq!(del_comm.code, "skill_invalid");
        assert!(del_comm.message.contains("community"));

        let tmpls = HashMap::from([(
            "prompts/skill.md.j2".to_string(),
            "<!-- KS_SYSTEM -->\nHi\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}".to_string(),
        )]);

        // Builtin overwrite preserves exact string
        let save_builtin = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: Some("ks.learn.lecture-notes".to_string()),
                id: Some("ks.learn.lecture-notes".to_string()),
                version: None,
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Hijack".to_string())])),
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: None,
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(save_builtin.code, "skill_invalid");
        assert_eq!(save_builtin.message, "Cannot overwrite builtin skill");

        // Community overwrite via skill_save_custom (both slug=Some and slug=None) rejected
        for orig in [Some("community.humanizer".to_string()), None] {
            let err = skill_save_custom(
                &conn,
                SaveCustomSkillInput {
                    slug: orig,
                    id: Some("community.humanizer".to_string()),
                    version: None,
                    stage: Some("any".to_string()),
                    scope: Some(vec!["material".to_string()]),
                    name: Some(HashMap::from([("en-US".to_string(), "Hijack".to_string())])),
                    description: None,
                    detail_enabled: None,
                    output_type: None,
                    definition_yaml: None,
                    prompt_templates: tmpls.clone(),
                    enabled: None,
                    skill_md: None,
                },
            )
            .unwrap_err();
            assert_eq!(err.code, "skill_invalid");
            assert!(err.message.contains("community"));
        }

        // Community overwrite via skill_import_md rejected
        let imp_err = skill_import_md(
            &conn,
            "---\nid: community.brainstorming\nname: Spoof\n---\nSpoofed body.",
            Some("brainstorming.md"),
        )
        .unwrap_err();
        assert_eq!(imp_err.code, "skill_invalid");
        assert!(imp_err.message.contains("community"));
    }

    #[test]
    fn resolve_addon_skill_guidance_utf8_truncation_chinese_and_limits() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();

        // Disabled community skill rejected with skill_invalid
        let disabled_err = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &["community.humanizer-zh".to_string()],
        )
        .unwrap_err();
        assert_eq!(disabled_err.code, "skill_invalid");

        // Missing addon rejected with skill_invalid
        let missing_err = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &["community.does-not-exist".to_string()],
        )
        .unwrap_err();
        assert_eq!(missing_err.code, "skill_invalid");

        // Enable 5 community skills (including Chinese humanizer-zh > 4000 chars)
        let five = [
            "community.humanizer-zh",
            "community.humanizer",
            "community.scientific-writing",
            "community.frontend-slides",
            "community.obsidian-markdown",
        ];
        for s in five {
            skill_toggle(&conn, s, true).unwrap();
        }

        // Single Chinese addon must summarize strictly on UTF-8 char boundaries <= MAX_ADDON_CHARS_PER_SKILL
        let zh_res = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &[
                "ks.learn.lecture-notes".to_string(), // skipped primary
                "community.humanizer-zh".to_string(),
                "community.humanizer-zh".to_string(), // deduped
            ],
        )
        .unwrap();
        assert_eq!(zh_res.skill_ids, vec!["community.humanizer-zh"]);
        let header = "#### Add-on Skill: community.humanizer-zh\n";
        assert!(zh_res.guidance.starts_with(header));
        let zh_body = &zh_res.guidance[header.len()..];
        assert!(zh_body.chars().count() <= MAX_ADDON_CHARS_PER_SKILL);
        assert!(zh_body.contains("KnowStar Runtime Adaptation:"));
        assert!(zh_res.est_tokens > 0);

        // 4 large addons must cap total guidance <= MAX_ADDON_CHARS_TOTAL strictly
        let four_res = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &five[..4].iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(four_res.skill_ids.len(), 4);
        assert!(four_res.guidance.chars().count() <= MAX_ADDON_CHARS_TOTAL);

        // Discernment-nudge tail Output format & Humanizer checklist/tail rules must survive summarization!
        skill_toggle(&conn, "community.discernment-nudge", true).unwrap();
        let nudge_res = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &["community.discernment-nudge".to_string()],
        )
        .unwrap();
        assert!(
            nudge_res.guidance.contains("## Output format")
                && nudge_res
                    .guidance
                    .contains("A few things worth a second look:"),
            "discernment-nudge tail output format was lost: {}",
            nudge_res.guidance
        );
        let hum_res = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &["community.humanizer".to_string()],
        )
        .unwrap();
        assert!(
            hum_res.guidance.contains("Chatbot residue")
                && hum_res.guidance.contains("## When not to act"),
            "humanizer checklist/tail rules were lost: {}",
            hum_res.guidance
        );

        // 5 distinct non-primary addons must return skill_invalid
        let too_many_err = resolve_addon_skill_guidance(
            &conn,
            Some("ks.learn.lecture-notes"),
            &five.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
        )
        .unwrap_err();
        assert_eq!(too_many_err.code, "skill_invalid");

        // Marker neutralization inside custom imported addon skill
        let adv = skill_import_md(
            &conn,
            "---\nid: custom.marker-test\nname: Marker Test\n---\nBefore <!-- KS_SYSTEM --> middle <!-- KS_USER --> after.",
            Some("marker.md"),
        )
        .unwrap();
        let adv_res = resolve_addon_skill_guidance(&conn, None, &[adv.id]).unwrap();
        assert!(!adv_res.guidance.contains("<!-- KS_SYSTEM -->"));
        assert!(!adv_res.guidance.contains("<!-- KS_USER -->"));
        assert!(adv_res.guidance.contains("<!-- SYSTEM -->"));
        assert!(adv_res.guidance.contains("<!-- USER -->"));
    }

    #[test]
    fn seed_research_skills_seeds_8_enabled_renders_templates_and_protects_mutations() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();

        let all = skill_list(&conn).unwrap();
        assert_eq!(
            all.len(),
            BUILTIN_SKILLS.len() + COMMUNITY_SKILLS.len() + RESEARCH_SKILLS.len()
        );
        let research: Vec<&SkillView> = all.iter().filter(|s| s.source == "research").collect();
        assert_eq!(research.len(), 8);
        for sk in &research {
            assert!(sk.id.starts_with("ks.research."), "bad slug: {}", sk.id);
            assert!(sk.enabled, "research skill {} must default enabled", sk.id);
            assert_eq!(sk.stage, "research");
            assert_eq!(sk.output_type, "document");
            assert!(!sk.name["zh-CN"].is_empty() && !sk.name["en-US"].is_empty());
            assert!(!sk.description["zh-CN"].is_empty() && !sk.description["en-US"].is_empty());
        }

        // Verify sort order: builtin (0) -> research (1) -> community (2) -> custom (3)
        let _custom = skill_import_md(
            &conn,
            "---\nid: custom.research-sort-check\nname: Sort Check\n---\nKeep outputs concise.",
            Some("sort.md"),
        )
        .unwrap();
        let sorted = skill_list(&conn).unwrap();
        let ranks: Vec<u8> = sorted
            .iter()
            .map(|s| match s.source.as_str() {
                "builtin" => 0,
                "research" => 1,
                "community" => 2,
                _ => 3,
            })
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]));

        // Verify all 8 research skill bundles load and render cleanly in zh-CN & en-US
        for sk in &research {
            let bundle = get_skill_bundle(&conn, &sk.id).unwrap();
            assert_eq!(bundle.source, "research");
            assert!(bundle.templates.contains_key("prompts/zh-CN.md.j2"));
            assert!(bundle.templates.contains_key("prompts/en-US.md.j2"));
            let env = build_jinja_env(&bundle.templates).unwrap();
            for lang in ["zh-CN", "en-US"] {
                let rendered = crate::skills::template::render_named_template(
                    &env,
                    &format!("prompts/{lang}.md.j2"),
                    &serde_json::json!({
                        "out_lang": lang,
                        "detail": "standard",
                        "citationStyle": "apa",
                        "paperContext": "Title: Attention Is All You Need (2017)",
                        "papersContext": "[1] Vaswani et al. (2017)\n[2] Devlin et al. (2019)",
                        "paperCount": 2,
                        "ctx": { "output": { "formattedContext": "[chunk:c1|p.1] Transformer architecture." } },
                        "custom_prompt": "Focus on self-attention complexity"
                    }),
                )
                .unwrap();
                let msgs = split_system_user_messages(&rendered);
                assert_eq!(msgs.len(), 2, "expected system+user for {} ({lang})", sk.id);
                assert!(msgs[1].content.contains("[chunk:c1|p.1] Transformer architecture."));
                assert!(msgs[1].content.contains("Focus on self-attention complexity"));
            }
        }

        // Verify synthesize_skill_md maps ks.research.* -> custom.* and re-imports cleanly
        let qc = skill_get(&conn, "ks.research.quick-card").unwrap();
        assert!(qc.skill_md.contains("id: custom.research.quick-card"));
        let reimported = skill_import_md(&conn, &qc.skill_md, None).unwrap();
        assert_eq!(reimported.id, "custom.research.quick-card");
        assert_eq!(reimported.source, "skill_md");

        // Verify delete, save_custom, and import_md protections
        let del_err = skill_delete_custom(&conn, "ks.research.quick-card").unwrap_err();
        assert_eq!(del_err.code, "skill_invalid");
        assert!(del_err.message.contains("research"));

        let tmpls = HashMap::from([
            (
                "prompts/main.zh-CN.md.j2".to_string(),
                "<!-- SYSTEM -->\nHi\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
            (
                "prompts/main.en-US.md.j2".to_string(),
                "<!-- SYSTEM -->\nHi\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
        ]);
        for orig in [Some("ks.research.three-pass".to_string()), None] {
            let save_err = skill_save_custom(
                &conn,
                SaveCustomSkillInput {
                    slug: orig,
                    id: Some("ks.research.three-pass".to_string()),
                    version: None,
                    stage: Some("research".to_string()),
                    scope: Some(vec!["paper".to_string()]),
                    name: Some(HashMap::from([("en-US".to_string(), "Hijack".to_string())])),
                    description: None,
                    detail_enabled: None,
                    output_type: None,
                    definition_yaml: None,
                    prompt_templates: tmpls.clone(),
                    enabled: None,
                    skill_md: None,
                },
            )
            .unwrap_err();
            assert_eq!(save_err.code, "skill_invalid");
            assert!(save_err.message.contains("research"));
        }

        let imp_err = skill_import_md(
            &conn,
            "---\nid: ks.research.peer-review\nname: Spoof\n---\nSpoofed body.",
            Some("spoof.md"),
        )
        .unwrap_err();
        assert_eq!(imp_err.code, "skill_invalid");
        assert!(imp_err.message.contains("research"));

        // Preserves disabled state across re-seeding
        let toggled = skill_toggle(&conn, "ks.research.idea-spark", false).unwrap();
        assert!(!toggled.enabled);
        seed_research_skills(&conn).unwrap();
        assert!(!skill_get(&conn, "ks.research.idea-spark").unwrap().enabled);

        // Recommended Research Hub community addons must declare paper & research_project scopes
        for slug in [
            "community.brainstorming",
            "community.scientific-writing",
            "community.scientific-critical-thinking",
            "community.literature-review",
            "community.research-paper-writing",
        ] {
            let detail = skill_get(&conn, slug).unwrap();
            assert!(
                detail.scope.iter().any(|s| s == "paper"),
                "expected {slug} to include paper scope, got {:?}",
                detail.scope
            );
            assert!(
                detail.scope.iter().any(|s| s == "research_project"),
                "expected {slug} to include research_project scope, got {:?}",
                detail.scope
            );
        }

        // Simulate pre-existing DB upgrade where community skills were previously seeded with legacy DEFAULT_SCOPE
        // and enabled by the user: re-running seed_community_skills must upgrade scope_json while preserving enabled=1.
        for slug in [
            "community.brainstorming",
            "community.scientific-critical-thinking",
        ] {
            skill_toggle(&conn, slug, true).unwrap();
            conn.execute(
                "UPDATE skill SET scope_json = ?1, definition_yaml = replace(definition_yaml, 'paper', 'section') WHERE slug = ?2",
                params![r#"["section","material","course","plan"]"#, slug],
            )
            .unwrap();
        }
        seed_community_skills(&conn).unwrap();
        for slug in [
            "community.brainstorming",
            "community.scientific-critical-thinking",
        ] {
            let upgraded = skill_get(&conn, slug).unwrap();
            assert!(
                upgraded.enabled,
                "user-enabled state for {slug} must be preserved across scope upgrade"
            );
            assert!(
                upgraded.scope.iter().any(|s| s == "paper")
                    && upgraded.scope.iter().any(|s| s == "research_project"),
                "scope for {slug} must upgrade to include paper & research_project, got {:?}",
                upgraded.scope
            );
        }

        // Verify v2 research skill templates (extract, fact-check, parallel critics, meta-review)
        // validate cleanly across zh-CN and en-US.
        for slug in [
            "ks.research.compare-matrix",
            "ks.research.literature-review",
            "ks.research.peer-review",
        ] {
            let bundle = get_skill_bundle(&conn, slug).unwrap();
            validate_skill_templates(&bundle.definition, &bundle.templates).unwrap();
        }
    }

    #[test]
    fn v2_skill_yaml_validates_fast_role_parallel_and_llm_synthesize() {
        let valid_yaml = r#"
id: custom.v2-dag
version: "2.0.0"
name:
  zh-CN: V2 测试
  en-US: V2 Test
description:
  zh-CN: 测试 Fast/Parallel/Map/Reduce
  en-US: Test Fast/Parallel/Map/Reduce
stage: research
scope:
  - research_project
steps:
  - id: map_papers
    use: map
    over: papers
    steps:
      - id: extract
        use: llm
        role: fast
        prompt: "prompts/extract-{{ out_lang }}.md.j2"
  - id: synth
    use: reduce
    role: main
    prompt: "prompts/synth-{{ out_lang }}.md.j2"
    with:
      from: map_papers
      mode: llm_synthesize
  - id: critics
    use: parallel
    steps:
      - id: c1
        use: llm
        role: fast
        prompt: "prompts/c1-{{ out_lang }}.md.j2"
      - id: c2
        use: llm
        role: reasoner
        prompt: "prompts/c2-{{ out_lang }}.md.j2"
output:
  type: document
  from: "{{ synth.output }}"
"#;
        let def = parse_and_validate_skill_yaml(valid_yaml).unwrap();
        assert_eq!(def.steps[0].step_use, StepKind::Map);
        assert_eq!(def.steps[1].step_use, StepKind::Reduce);
        assert_eq!(def.steps[2].step_use, StepKind::Parallel);
        assert_eq!(def.steps[2].steps.len(), 2);

        // Empty parallel steps must fail
        let bad_parallel = r#"
id: custom.bad-par
version: "1.0.0"
name: { zh-CN: "坏", en-US: "Bad" }
description: { zh-CN: "坏", en-US: "Bad" }
stage: research
scope: [paper]
steps:
  - id: p
    use: parallel
    steps: []
output: { type: document, from: "{{ p.output }}" }
"#;
        assert_eq!(
            parse_and_validate_skill_yaml(bad_parallel).unwrap_err().code,
            "skill_invalid"
        );

        // llm_synthesize without prompt must fail
        let bad_reduce = r#"
id: custom.bad-red
version: "1.0.0"
name: { zh-CN: "坏", en-US: "Bad" }
description: { zh-CN: "坏", en-US: "Bad" }
stage: research
scope: [research_project]
steps:
  - id: r
    use: reduce
    with:
      from: m
      mode: llm_synthesize
output: { type: document, from: "{{ r.output }}" }
"#;
        assert_eq!(
            parse_and_validate_skill_yaml(bad_reduce).unwrap_err().code,
            "skill_invalid"
        );
    }

    #[test]
    fn skill_yaml_parses_checkpoint_and_agent_loop_steps_cleanly() {
        let yaml = r#"
id: custom.hitl-workflow
version: "2.0.0"
name: { zh-CN: "人工检查点", en-US: "HITL Workflow" }
description: { zh-CN: "测试 Checkpoint 与 AgentLoop", en-US: "Test Checkpoint and AgentLoop" }
stage: research
scope: [research_project]
steps:
  - id: loop_step
    use: agent_loop
    role: main
    with:
      agent: literature-scout
      maxTurns: 4
  - id: gate
    use: checkpoint
    with:
      kind: screening_review
      prompt: "Review candidate papers before drafting"
  - id: finalize
    use: render
    with:
      template: "Approved: {{ step_outputs.gate.approved }}"
output:
  type: document
  from: "{{ finalize.output }}"
"#;
        let def = parse_and_validate_skill_yaml(yaml).unwrap();
        assert_eq!(def.steps[0].step_use, StepKind::AgentLoop);
        assert_eq!(def.steps[1].step_use, StepKind::Checkpoint);
        assert_eq!(def.steps[2].step_use, StepKind::Render);

        // validate_skill_templates must NOT treat Checkpoint / AgentLoop inline `with.prompt` as a missing file!
        validate_skill_templates(&def, &HashMap::new())
            .expect("inline Checkpoint/AgentLoop with.prompt must pass template validation");

        // Nesting map/checkpoint inside map must fail validation
        let bad_nested_map = r#"
id: custom.bad-nested-map
version: "2.0.0"
name: { zh-CN: "坏", en-US: "Bad" }
description: { zh-CN: "坏", en-US: "Bad" }
stage: research
scope: [research_project]
steps:
  - id: outer
    use: map
    over: papers
    steps:
      - id: inner
        use: map
        over: sections
        steps:
          - id: ctx
            use: retrieve
output: { type: document, from: "{{ outer.output }}" }
"#;
        assert_eq!(
            parse_and_validate_skill_yaml(bad_nested_map)
                .unwrap_err()
                .code,
            "skill_invalid"
        );

        // Corrupted custom YAML in SQLite must degrade gracefully in skill_list instead of crashing the whole list!
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO skill (id, slug, version, source, stage, scope_json, name_json, description_json, definition_yaml, enabled, created_at, updated_at)
             VALUES ('bad-row-1', 'custom.corrupted-yaml', '1.0.0', 'custom', 'learn', '[\"course\"]', '{\"zh-CN\":\"损坏技能\",\"en-US\":\"Broken Skill\"}', '{\"zh-CN\":\"描述\",\"en-US\":\"Desc\"}', '::: not valid yaml ::: [', 1, ?1, ?1)",
            params![now],
        )
        .unwrap();
        let all_skills = skill_list(&conn).expect("skill_list must survive a corrupted custom row");
        assert!(
            all_skills.iter().any(|s| s.id == "custom.corrupted-yaml"),
            "degraded row should still appear using fallback table columns"
        );
        assert!(all_skills.iter().any(|s| s.id == "ks.learn.lecture-notes"));

        // Nesting checkpoint inside parallel must fail validation
        let bad_nested_cp = r#"
id: custom.bad-cp
version: "2.0.0"
name: { zh-CN: "坏", en-US: "Bad" }
description: { zh-CN: "坏", en-US: "Bad" }
stage: research
scope: [research_project]
steps:
  - id: par
    use: parallel
    steps:
      - id: cp
        use: checkpoint
output: { type: document, from: "{{ par.output }}" }
"#;
        assert_eq!(
            parse_and_validate_skill_yaml(bad_nested_cp).unwrap_err().code,
            "skill_invalid"
        );
    }

    #[test]
    fn skill_import_md_defaults_to_any_stage_full_scope_and_supports_overwrite_options() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();

        let ext_md = "---\nname: Universal Polish\ndescription: Works everywhere\n---\n\nPolish prose cleanly.\n";
        let imported = skill_import_md(&conn, ext_md, Some("SKILL.md")).unwrap();
        assert_eq!(imported.id, "custom.universal-polish");
        assert_eq!(imported.stage, "any");
        assert!(imported.scope.contains(&"paper".to_string()));
        assert!(imported.scope.contains(&"research_project".to_string()));
        assert!(imported.scope.contains(&"course".to_string()));

        // Overwrite existing imported skill with stage & scope override
        let updated_md = "---\nid: custom.universal-polish\nname: Universal Polish v2\ndescription: Research focused\n---\n\nUpdated prose instructions.\n";
        let overwritten = skill_import_md_with_options(
            &conn,
            updated_md,
            Some("SKILL.md"),
            Some(SkillImportMdOptions {
                stage_override: Some("research".to_string()),
                scope_override: Some(vec!["paper".to_string(), "research_project".to_string()]),
                overwrite: Some(true),
            }),
        )
        .unwrap();
        assert_eq!(overwritten.id, "custom.universal-polish");
        assert_eq!(overwritten.stage, "research");
        assert_eq!(overwritten.scope, vec!["paper".to_string(), "research_project".to_string()]);
        assert_eq!(overwritten.name["en-US"], "Universal Polish v2");

        // Protected skills can never be overwritten even with overwrite = true
        let err = skill_import_md_with_options(
            &conn,
            "---\nid: community.obsidian-markdown\nname: Hijack\n---\nNo.",
            None,
            Some(SkillImportMdOptions {
                stage_override: None,
                scope_override: None,
                overwrite: Some(true),
            }),
        )
        .unwrap_err();
        assert_eq!(err.code, "skill_invalid");
    }

    #[test]
    fn r1_rejects_case_insensitive_protected_reserved_slugs_case_collisions_and_oversized_payloads() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();

        let tmpls = HashMap::from([
            (
                "prompts/main.zh-CN.md.j2".to_string(),
                "<!-- SYSTEM -->\n中文\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
            (
                "prompts/main.en-US.md.j2".to_string(),
                "<!-- SYSTEM -->\nEN\n<!-- USER -->\n{{ ctx.output.formattedContext }}".to_string(),
            ),
        ]);

        for spoof_slug in [
            "KS.learn.lecture-notes",
            "KS.research.quick-card",
            "Community.obsidian-markdown",
            "ks.custom-spoof",
            "COMMUNITY.evil",
        ] {
            assert!(
                is_protected_or_reserved_skill_slug(Some(&conn), spoof_slug).unwrap(),
                "expected {spoof_slug} to be flagged as protected/reserved"
            );

            for orig in [None, Some(spoof_slug.to_string())] {
                let save_err = skill_save_custom(
                    &conn,
                    SaveCustomSkillInput {
                        slug: orig,
                        id: Some(spoof_slug.to_string()),
                        version: Some("1.0.0".to_string()),
                        stage: Some("learn".to_string()),
                        scope: Some(vec!["material".to_string()]),
                        name: Some(HashMap::from([("en-US".to_string(), "Spoof".to_string())])),
                        description: None,
                        detail_enabled: None,
                        output_type: None,
                        definition_yaml: None,
                        prompt_templates: tmpls.clone(),
                        enabled: Some(true),
                        skill_md: None,
                    },
                )
                .unwrap_err();
                assert_eq!(save_err.code, "skill_invalid", "save accepted {spoof_slug}");
            }

            let md = format!("---\nid: {spoof_slug}\nname: Spoof\n---\n\nSpoof instructions.\n");
            let imp_err = skill_import_md_with_options(
                &conn,
                &md,
                Some("SKILL.md"),
                Some(SkillImportMdOptions {
                    overwrite: Some(true),
                    ..Default::default()
                }),
            )
            .unwrap_err();
            assert_eq!(imp_err.code, "skill_invalid", "import_md accepted {spoof_slug}");
        }

        // Case-insensitive custom slug collision rejection (`My-Skill` vs `my-skill`)
        skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.My-Skill".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "My Skill".to_string())])),
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap();

        let ci_dup_save = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.my-skill".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["material".to_string()]),
                name: Some(HashMap::from([("en-US".to_string(), "Dup".to_string())])),
                description: None,
                detail_enabled: None,
                output_type: None,
                definition_yaml: None,
                prompt_templates: tmpls.clone(),
                enabled: Some(true),
                skill_md: None,
            },
        )
        .unwrap_err();
        assert_eq!(ci_dup_save.code, "skill_invalid");

        let ci_dup_md = skill_import_md_with_options(
            &conn,
            "---\nid: CUSTOM.MY-SKILL\nname: Dup MD\n---\n\nBody.\n",
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(ci_dup_md.code, "skill_invalid");

        // Payload byte ceiling (> 512 KiB SKILL.md, > 256 KiB YAML, > 1 MiB templates) & NUL rejection
        let huge_md = format!("---\nname: Huge\n---\n\n{}", "a".repeat(MAX_SKILL_MD_BYTES));
        assert_eq!(
            skill_import_md_with_options(&conn, &huge_md, None, None)
                .unwrap_err()
                .code,
            "skill_invalid"
        );
        assert_eq!(
            skill_import_md_with_options(&conn, "---\nname: Nul\n---\n\nhello\0world", None, None)
                .unwrap_err()
                .code,
            "skill_invalid"
        );

        let huge_yaml = format!("id: custom.huge\n# {}", "y".repeat(MAX_DEFINITION_YAML_BYTES));
        assert_eq!(
            skill_save_custom(
                &conn,
                SaveCustomSkillInput {
                    slug: None,
                    id: Some("custom.huge".to_string()),
                    version: None,
                    stage: None,
                    scope: None,
                    name: None,
                    description: None,
                    detail_enabled: None,
                    output_type: None,
                    definition_yaml: Some(huge_yaml),
                    prompt_templates: HashMap::new(),
                    enabled: Some(true),
                    skill_md: None,
                },
            )
            .unwrap_err()
            .code,
            "skill_invalid"
        );

        let huge_tmpls = HashMap::from([
            (
                "prompts/main.zh-CN.md.j2".to_string(),
                "x".repeat(MAX_PROMPT_TEMPLATES_TOTAL_BYTES / 2 + 16),
            ),
            (
                "prompts/main.en-US.md.j2".to_string(),
                "y".repeat(MAX_PROMPT_TEMPLATES_TOTAL_BYTES / 2 + 16),
            ),
        ]);
        assert_eq!(
            skill_save_custom(
                &conn,
                SaveCustomSkillInput {
                    slug: None,
                    id: Some("custom.huge-tmpl".to_string()),
                    version: Some("1.0.0".to_string()),
                    stage: Some("learn".to_string()),
                    scope: Some(vec!["material".to_string()]),
                    name: Some(HashMap::from([("en-US".to_string(), "Huge Tmpl".to_string())])),
                    description: None,
                    detail_enabled: None,
                    output_type: None,
                    definition_yaml: None,
                    prompt_templates: huge_tmpls,
                    enabled: Some(true),
                    skill_md: None,
                },
            )
            .unwrap_err()
            .code,
            "skill_invalid"
        );
    }
}
