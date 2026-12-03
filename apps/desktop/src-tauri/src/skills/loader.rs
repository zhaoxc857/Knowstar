use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::skills::registry::{BUILTIN_SKILLS, builtin_templates_map};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Retrieve,
    Llm,
    Map,
    Reduce,
    Validate,
    Render,
    Vision,
}

impl StepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Retrieve => "retrieve",
            Self::Llm => "llm",
            Self::Map => "map",
            Self::Reduce => "reduce",
            Self::Validate => "validate",
            Self::Render => "render",
            Self::Vision => "vision",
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
}

#[derive(Debug, Clone)]
pub struct LoadedSkill {
    pub row_id: String,
    pub definition: SkillDefinition,
    pub source: String,
    pub templates: HashMap<String, String>,
}

fn validate_steps(steps: &[SkillStepDef], seen_ids: &mut HashSet<String>) -> AppResult<()> {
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
            && !matches!(role.as_str(), "main" | "reasoner" | "vision")
        {
            return Err(AppError::skill_invalid(format!(
                "Unsupported model role '{}' in step '{}'",
                role, step.id
            )));
        }
        if step.step_use == StepKind::Map {
            if step.over.as_deref().map(str::trim).unwrap_or("").is_empty() {
                return Err(AppError::skill_invalid(format!(
                    "Map step '{}' must define 'over'",
                    step.id
                )));
            }
            let mut sub_seen = HashSet::new();
            validate_steps(&step.steps, &mut sub_seen)?;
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
        "preview" | "learn" | "practice" | "mistakes" | "review" | "any"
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
            "section" | "material" | "course" | "plan" | "mistake"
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
                         enabled = 1, deleted_at = NULL, updated_at = ?7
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

pub fn skill_list(conn: &Connection) -> AppResult<Vec<SkillView>> {
    let mut stmt = conn.prepare(
        "SELECT slug, source, definition_yaml, enabled
         FROM skill
         WHERE deleted_at IS NULL
         ORDER BY CASE source WHEN 'builtin' THEN 0 ELSE 1 END ASC, slug ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)? != 0,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (_slug, source, yaml, enabled) = row?;
        let def = parse_and_validate_skill_yaml(&yaml)?;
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
        });
    }
    Ok(out)
}

pub fn get_skill_bundle(conn: &Connection, skill_id_or_slug: &str) -> AppResult<LoadedSkill> {
    let row: Option<(String, String, String, String, bool)> = conn
        .query_row(
            "SELECT id, slug, source, definition_yaml, enabled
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
                ))
            },
        )
        .optional()?;

    let (row_id, slug, source, yaml, enabled) =
        row.ok_or_else(|| AppError::skill_not_found(skill_id_or_slug))?;
    if !enabled {
        return Err(AppError::skill_invalid(format!(
            "Skill '{slug}' is disabled"
        )));
    }
    let definition = parse_and_validate_skill_yaml(&yaml)?;
    let templates = if source == "builtin" {
        builtin_templates_map(&slug)
    } else {
        HashMap::new()
    };

    Ok(LoadedSkill {
        row_id,
        definition,
        source,
        templates,
    })
}
