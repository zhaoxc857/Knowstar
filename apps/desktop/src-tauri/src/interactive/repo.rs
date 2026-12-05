use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::interactive::sandbox::{inject_ks_data, validate_and_sanitize_html};
use crate::interactive::types::{
    CreateInteractiveArtifactInput, InteractiveTemplateDetail, InteractiveTemplateView,
    SaveInteractiveTemplateInput,
};
use crate::llm::repair::complete_json_with_repair;
use crate::llm::{ChatMessage, ChatRole};
use crate::materials;
use crate::providers;
use crate::settings::{ModelRole, get_settings};
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tasks::{self, ArtifactDetail};

fn parse_localized_map(raw: &str) -> HashMap<String, String> {
    serde_json::from_str::<HashMap<String, String>>(raw).unwrap_or_default()
}

fn normalize_localized_map(mut map: HashMap<String, String>) -> HashMap<String, String> {
    map.retain(|_, v| !v.trim().is_empty());
    for v in map.values_mut() {
        *v = v.trim().to_string();
    }
    if let Some(zh) = map.get("zh-CN").cloned() {
        map.entry("en-US".to_string()).or_insert(zh);
    } else if let Some(en) = map.get("en-US").cloned() {
        map.entry("zh-CN".to_string()).or_insert(en);
    }
    map
}

fn sanitize_slug(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    slug.trim_matches(['-', '.', '_']).to_string()
}

fn map_template_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractiveTemplateView> {
    let name_json: String = r.get(2)?;
    let desc_json: String = r.get(3)?;
    Ok(InteractiveTemplateView {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: parse_localized_map(&name_json),
        description: parse_localized_map(&desc_json),
        category: r.get(4)?,
        source: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

fn map_template_detail(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractiveTemplateDetail> {
    let name_json: String = r.get(2)?;
    let desc_json: String = r.get(3)?;
    Ok(InteractiveTemplateDetail {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: parse_localized_map(&name_json),
        description: parse_localized_map(&desc_json),
        category: r.get(4)?,
        source: r.get(5)?,
        html_template: r.get(6)?,
        json_schema: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

pub fn list_templates(conn: &Connection) -> AppResult<Vec<InteractiveTemplateView>> {
    let mut stmt = conn.prepare(
        "SELECT id, slug, name_json, description_json, category, source, created_at, updated_at
         FROM interactive_template
         WHERE deleted_at IS NULL
         ORDER BY CASE source WHEN 'builtin' THEN 0 ELSE 1 END ASC, category ASC, updated_at DESC, slug ASC",
    )?;
    let rows = stmt.query_map([], map_template_view)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_template(conn: &Connection, id_or_slug: &str) -> AppResult<InteractiveTemplateDetail> {
    let trimmed = id_or_slug.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Template id or slug cannot be empty"));
    }
    conn.query_row(
        "SELECT id, slug, name_json, description_json, category, source,
                html_template, json_schema, created_at, updated_at
         FROM interactive_template
         WHERE deleted_at IS NULL AND (id = ?1 OR slug = ?1)",
        [trimmed],
        map_template_detail,
    )
    .optional()?
    .ok_or_else(|| AppError::new("template_not_found", format!("Template not found: {trimmed}")))
}

pub fn save_template(
    conn: &Connection,
    input: SaveInteractiveTemplateInput,
) -> AppResult<InteractiveTemplateDetail> {
    let name = normalize_localized_map(input.name);
    if name.is_empty() {
        return Err(AppError::invalid_input("Template name cannot be empty"));
    }
    let category = input.category.trim().to_string();
    if category.is_empty() {
        return Err(AppError::invalid_input("Template category cannot be empty"));
    }
    let sanitized = validate_and_sanitize_html(&input.html_template)?;
    let description = normalize_localized_map(input.description.unwrap_or_default());

    let json_schema = match input.json_schema.as_deref().map(str::trim) {
        Some(s) if !s.is_empty() => {
            let _: Value = serde_json::from_str(s)
                .map_err(|e| AppError::json_invalid(format!("Invalid jsonSchema: {e}")))?;
            s.to_string()
        }
        _ => "{}".to_string(),
    };

    let now = now_millis();
    let name_json = serde_json::to_string(&name)?;
    let desc_json = serde_json::to_string(&description)?;

    if let Some(existing_id) = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let existing_source: Option<String> = conn
            .query_row(
                "SELECT source FROM interactive_template WHERE id = ?1 AND deleted_at IS NULL",
                [existing_id],
                |r| r.get(0),
            )
            .optional()?;
        let source = existing_source.ok_or_else(|| {
            AppError::new("template_not_found", format!("Template not found: {existing_id}"))
        })?;
        if source == "builtin" {
            return Err(AppError::invalid_input(
                "Built-in interactive templates cannot be modified directly",
            ));
        }
        conn.execute(
            "UPDATE interactive_template
             SET name_json = ?1,
                 description_json = ?2,
                 category = ?3,
                 html_template = ?4,
                 json_schema = ?5,
                 updated_at = ?6
             WHERE id = ?7 AND deleted_at IS NULL",
            params![
                name_json,
                desc_json,
                category,
                sanitized.html,
                json_schema,
                now,
                existing_id,
            ],
        )?;
        return get_template(conn, existing_id);
    }

    let raw_slug = input
        .slug
        .as_deref()
        .map(sanitize_slug)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            name.get("en-US")
                .or_else(|| name.get("zh-CN"))
                .map(|n| sanitize_slug(n))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| format!("custom-{}", &Uuid::now_v7().to_string()[..8]));

    let existing_by_slug: Option<(String, String)> = conn
        .query_row(
            "SELECT id, source FROM interactive_template WHERE slug = ?1",
            [&raw_slug],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;

    let final_slug = match existing_by_slug {
        Some((_, src)) if src == "builtin" => {
            return Err(AppError::invalid_input(format!(
                "Cannot overwrite built-in template slug '{raw_slug}'"
            )));
        }
        Some((old_id, _)) => {
            let deleted: Option<i64> = conn
                .query_row(
                    "SELECT deleted_at FROM interactive_template WHERE id = ?1",
                    [&old_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if deleted.is_none() && input.slug.as_deref().map(str::trim).is_none_or(str::is_empty)
            {
                format!("{raw_slug}-{}", &Uuid::now_v7().to_string()[..6])
            } else {
                raw_slug
            }
        }
        None => raw_slug,
    };

    let id = format!("tpl_custom_{}", Uuid::now_v7());
    conn.execute(
        "INSERT INTO interactive_template (
            id, slug, name_json, description_json, category,
            html_template, json_schema, source, created_at, updated_at, deleted_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'custom', ?8, ?8, NULL)
         ON CONFLICT(slug) DO UPDATE SET
            name_json = excluded.name_json,
            description_json = excluded.description_json,
            category = excluded.category,
            html_template = excluded.html_template,
            json_schema = excluded.json_schema,
            source = 'custom',
            updated_at = excluded.updated_at,
            deleted_at = NULL",
        params![
            id,
            final_slug,
            name_json,
            desc_json,
            category,
            sanitized.html,
            json_schema,
            now,
        ],
    )?;

    get_template(conn, &final_slug)
}

pub fn delete_template(conn: &Connection, id: &str) -> AppResult<()> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Template id cannot be empty"));
    }
    let source: Option<String> = conn
        .query_row(
            "SELECT source FROM interactive_template WHERE id = ?1 AND deleted_at IS NULL",
            [trimmed],
            |r| r.get(0),
        )
        .optional()?;
    let Some(src) = source else {
        return Err(AppError::new(
            "template_not_found",
            format!("Template not found: {trimmed}"),
        ));
    };
    if src == "builtin" {
        return Err(AppError::invalid_input(
            "Built-in interactive templates cannot be deleted",
        ));
    }
    let now = now_millis();
    conn.execute(
        "UPDATE interactive_template SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2",
        params![now, trimmed],
    )?;
    Ok(())
}

fn validate_generated_ks_data(schema_str: &str, raw_json: &str) -> Result<Value, String> {
    let val: Value = serde_json::from_str(raw_json).map_err(|e| format!("Invalid JSON: {e}"))?;
    let Some(obj) = val.as_object() else {
        return Err("Generated ks-data must be a JSON object".to_string());
    };
    if let Ok(schema) = serde_json::from_str::<Value>(schema_str)
        && let Some(required) = schema.get("required").and_then(|r| r.as_array())
    {
        for req_key in required {
            if let Some(key) = req_key.as_str() {
                let Some(field_val) = obj.get(key) else {
                    return Err(format!("Missing required field '{key}'"));
                };
                if let Some(s) = field_val.as_str()
                    && s.trim().is_empty()
                {
                    return Err(format!("Required string field '{key}' cannot be empty"));
                }
                if let Some(arr) = field_val.as_array() {
                    let min_items = schema
                        .get("properties")
                        .and_then(|p| p.get(key))
                        .and_then(|prop| prop.get("minItems"))
                        .and_then(|m| m.as_u64())
                        .unwrap_or(0) as usize;
                    if arr.len() < min_items {
                        return Err(format!(
                            "Array field '{key}' requires at least {min_items} item(s)"
                        ));
                    }
                }
            }
        }
    }
    Ok(val)
}

fn load_scope_context_excerpt(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
) -> String {
    let mut snippets = Vec::new();
    if let Some(mid) = material_id {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT c.text
             FROM chunk c
             JOIN material m ON m.id = c.material_id
             WHERE c.material_id = ?1 AND m.deleted_at IS NULL
             ORDER BY c.ord ASC
             LIMIT 6",
        ) && let Ok(rows) = stmt.query_map([mid], |r| r.get::<_, String>(0))
        {
            for r in rows.flatten() {
                snippets.push(r.chars().take(400).collect::<String>());
            }
        }
    } else if let Some(cid) = course_id
        && let Ok(mut stmt) = conn.prepare(
            "SELECT c.text
             FROM chunk c
             JOIN material m ON m.id = c.material_id
             WHERE m.course_id = ?1 AND m.deleted_at IS NULL
             ORDER BY m.created_at DESC, c.ord ASC
             LIMIT 6",
        )
        && let Ok(rows) = stmt.query_map([cid], |r| r.get::<_, String>(0))
    {
        for r in rows.flatten() {
            snippets.push(r.chars().take(400).collect::<String>());
        }
    }
    snippets.join("\n---\n")
}

pub async fn create_interactive_artifact(
    state: &AppState,
    input: CreateInteractiveArtifactInput,
) -> AppResult<ArtifactDetail> {
    let title = input.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::invalid_input("Title cannot be empty"));
    }

    let raw_course_id = input
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_material_id = input
        .material_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_plan_id = input
        .plan_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let template_slug = input
        .template_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let ks_data_input = input
        .ks_data_json
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let raw_html_input = input
        .raw_html
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (course_id, material_id, plan_id, out_lang, template_opt, context_excerpt) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let mut resolved_course_id = raw_course_id.clone();

        if let Some(ref mid) = raw_material_id {
            let (mat, _) = materials::get_material(&conn, mid)?;
            if resolved_course_id.is_none() {
                resolved_course_id = Some(mat.course_id);
            }
        }
        if let Some(ref pid) = raw_plan_id {
            let plan_cid: Option<Option<String>> = conn
                .query_row(
                    "SELECT sp.course_id
                     FROM study_plan sp
                     LEFT JOIN course c ON c.id = sp.course_id
                     WHERE sp.id = ?1
                       AND sp.deleted_at IS NULL
                       AND (sp.course_id IS NULL OR c.deleted_at IS NULL)",
                    [pid],
                    |r| r.get(0),
                )
                .optional()?;
            let plan_cid = plan_cid.ok_or_else(|| AppError::plan_not_found(pid))?;
            if resolved_course_id.is_none() {
                resolved_course_id = match plan_cid {
                    Some(cid) => Some(cid),
                    None => conn
                        .query_row(
                            "SELECT m.course_id
                             FROM plan_material pm
                             JOIN material m ON m.id = pm.material_id
                             JOIN course c ON c.id = m.course_id
                             WHERE pm.plan_id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
                             LIMIT 1",
                            [pid],
                            |r| r.get(0),
                        )
                        .optional()?,
                };
            }
        }
        if let Some(ref cid) = resolved_course_id {
            let _ = materials::get_course(&conn, cid)?;
        }

        let settings = get_settings(&conn)?;
        let out_lang = input
            .out_lang
            .as_deref()
            .map(str::trim)
            .filter(|s| matches!(*s, "zh-CN" | "en-US"))
            .map(ToOwned::to_owned)
            .or(settings.output_lang)
            .unwrap_or(settings.ui_lang);

        let template_opt = match template_slug.as_deref() {
            Some(slug) => Some(get_template(&conn, slug)?),
            None => None,
        };
        let excerpt = if template_opt.is_some() && ks_data_input.is_none() {
            load_scope_context_excerpt(
                &conn,
                resolved_course_id.as_deref(),
                raw_material_id.as_deref(),
            )
        } else {
            String::new()
        };

        (
            resolved_course_id,
            raw_material_id,
            raw_plan_id,
            out_lang,
            template_opt,
            excerpt,
        )
    };

    let (final_html, ks_data_val, used_slug) = if let Some(tpl) = template_opt {
        let ks_val = if let Some(raw_json) = ks_data_input {
            serde_json::from_str::<Value>(&raw_json)
                .map_err(|e| AppError::json_invalid(format!("Invalid ksDataJson: {e}")))?
        } else {
            let topic = input
                .prompt
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&title);

            let (target, provider) = {
                let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
                let target = resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?;
                let provider = state
                    .llm
                    .provider_for(&target.config, target.model_caps.clone());
                (target, provider)
            };
            let caps = provider.capabilities(&target.model);

            let lang_instruction = if out_lang == "zh-CN" {
                "Respond in Simplified Chinese (zh-CN)."
            } else {
                "Respond in English (en-US)."
            };

            let mut user_prompt = format!(
                "Generate valid JSON data for the interactive template '{}' ({}).\nTitle: {}\nRequest/Topic: {}\n{}\n\nJSON Schema:\n{}",
                tpl.slug, tpl.category, title, topic, lang_instruction, tpl.json_schema
            );
            if !context_excerpt.is_empty() {
                user_prompt.push_str("\n\nReference Study Material Excerpt:\n");
                user_prompt.push_str(&context_excerpt);
            }

            let messages = vec![
                ChatMessage {
                    role: ChatRole::System,
                    content: "You are a precise educational content generator. Output ONLY a single valid JSON object matching the provided JSON Schema. Do not include markdown fences or commentary.".to_string(),
                },
                ChatMessage {
                    role: ChatRole::User,
                    content: user_prompt,
                },
            ];

            let schema_clone = tpl.json_schema.clone();
            let cancel = CancellationToken::new();
            let (parsed_val, usage) = complete_json_with_repair(
                provider.as_ref(),
                &target.model,
                &messages,
                caps.json,
                &cancel,
                move |raw| validate_generated_ks_data(&schema_clone, raw),
            )
            .await?;

            if (usage.prompt_tokens > 0 || usage.completion_tokens > 0)
                && let Ok(conn) = state.db.lock()
            {
                let _ = providers::record_usage(
                    &conn,
                    &target.config.id,
                    &target.model,
                    ModelRole::Main,
                    &usage,
                );
            }
            parsed_val
        };

        let serialized_ks = serde_json::to_string(&ks_val)?;
        let injected = inject_ks_data(&tpl.html_template, &serialized_ks)?;
        let sanitized = validate_and_sanitize_html(&injected)?;
        (sanitized.html, Some(ks_val), Some(tpl.slug))
    } else if let Some(raw_html) = raw_html_input {
        let with_data = if let Some(ref ks_json) = ks_data_input {
            inject_ks_data(&raw_html, ks_json)?
        } else {
            raw_html
        };
        let sanitized = validate_and_sanitize_html(&with_data)?;
        let ks_val = ks_data_input
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        (sanitized.html, ks_val, None)
    } else {
        return Err(AppError::invalid_input(
            "Either templateSlug or rawHtml must be provided",
        ));
    };

    let artifact_id = Uuid::now_v7().to_string();
    let now = now_millis();
    let skill_id = match used_slug.as_deref() {
        Some(slug) => format!("interactive.{slug}"),
        None => "interactive.custom".to_string(),
    };
    let metadata_json = serde_json::to_string(&json!({
        "templateSlug": used_slug,
        "ksData": ks_data_val,
        "repairRounds": 0,
        "lastRuntimeError": null,
        "citedChunkIds": [],
        "citationCount": 0,
    }))?;

    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    conn.execute(
        "INSERT INTO artifact (
            id, course_id, material_id, plan_id, task_id, skill_id, stage,
            output_type, title, content_md, out_lang, detail_tier, metadata_json,
            created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, 'learn', 'interactive_html', ?6, ?7, ?8, NULL, ?9, ?10, ?10)",
        params![
            &artifact_id,
            &course_id,
            &material_id,
            &plan_id,
            &skill_id,
            &title,
            &final_html,
            &out_lang,
            &metadata_json,
            now,
        ],
    )?;

    tasks::artifact_get(&conn, &artifact_id)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::db::open_memory;
    use crate::interactive::templates::seed_builtin_templates;
    use crate::llm::gateway::LlmGateway;
    use crate::providers::{ProviderInput, ProviderKind, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    fn open_v8_memory() -> Connection {
        let conn = open_memory().unwrap();
        let ver: i32 = conn
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        if ver < 8 {
            conn.execute_batch(include_str!(
                "../../migrations/0008_interactive_and_skills.sql"
            ))
            .unwrap();
        }
        conn
    }

    #[test]
    fn seed_save_and_delete_templates_enforce_builtin_protection() {
        let conn = open_v8_memory();
        let seeded = seed_builtin_templates(&conn).unwrap();
        assert_eq!(seeded, 8);
        // Idempotent re-seed
        assert_eq!(seed_builtin_templates(&conn).unwrap(), 8);

        let all = list_templates(&conn).unwrap();
        assert_eq!(all.len(), 8);
        assert!(all.iter().all(|t| t.source == "builtin"));

        let flashcards = get_template(&conn, "flashcards").unwrap();
        assert!(flashcards.html_template.contains("ks-data"));
        assert!(flashcards.json_schema.contains("FlashcardsTemplateData"));

        // Rejects deleting builtin template
        let del_builtin_err = delete_template(&conn, &flashcards.id).unwrap_err();
        assert_eq!(del_builtin_err.code, "invalid_input");

        // Rejects unknown ks-lib in custom template
        let bad_tpl_err = save_template(
            &conn,
            SaveInteractiveTemplateInput {
                id: None,
                slug: Some("bad-custom".to_string()),
                name: HashMap::from([("en-US".to_string(), "Bad".to_string())]),
                description: None,
                category: "custom".to_string(),
                html_template: "<html><script src=\"ks-lib://evil\"></script></html>".to_string(),
                json_schema: None,
            },
        )
        .unwrap_err();
        assert_eq!(bad_tpl_err.code, "sandbox_invalid");

        // Saves and deletes custom template while stripping external scripts
        let saved = save_template(
            &conn,
            SaveInteractiveTemplateInput {
                id: None,
                slug: Some("my-custom".to_string()),
                name: HashMap::from([("en-US".to_string(), "My Custom".to_string())]),
                description: Some(HashMap::from([("en-US".to_string(), "Desc".to_string())])),
                category: "custom".to_string(),
                html_template: "<!doctype html><html><body><script src=\"https://evil.com/a.js\"></script><p>Hi</p></body></html>".to_string(),
                json_schema: None,
            },
        )
        .unwrap();
        assert_eq!(saved.source, "custom");
        assert!(!saved.html_template.contains("https://evil.com"));
        assert!(saved.html_template.contains("<p>Hi</p>"));

        delete_template(&conn, &saved.id).unwrap();
        assert_eq!(
            get_template(&conn, "my-custom").unwrap_err().code,
            "template_not_found"
        );
    }

    #[tokio::test]
    async fn create_interactive_artifact_supports_template_ai_and_raw_html() {
        let dir = tempdir().unwrap();
        let conn = open_v8_memory();
        seed_builtin_templates(&conn).unwrap();
        let course = materials::course_create(&conn, "Physics", None).unwrap();

        let server = MockServer::start().await;
        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockGen".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-gen-test".to_string()),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "mock-model".to_string(),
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

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets,
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "{\"title\":\"Newton Laws\",\"cards\":[{\"front\":\"</script><script>alert(1)</script>\",\"back\":\"F=ma\"}]}"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: Some(course.id.clone()),
                material_id: None,
                plan_id: None,
                template_slug: Some("flashcards".to_string()),
                title: "Newton Flashcards".to_string(),
                ks_data_json: None,
                raw_html: None,
                prompt: Some("Newton's three laws".to_string()),
                out_lang: Some("en-US".to_string()),
            },
        )
        .await
        .unwrap();

        assert_eq!(art.summary.output_type, "interactive_html");
        assert!(art.content_md.contains("\\u003c/script\\u003e\\u003cscript\\u003e"));
        assert!(!art.content_md.contains("</script><script>alert(1)"));

        let raw_art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: Some(course.id),
                material_id: None,
                plan_id: None,
                template_slug: None,
                title: "Custom Demo".to_string(),
                ks_data_json: None,
                raw_html: Some("<!doctype html><html><body><script src=\"https://evil.com/a.js\"></script><div>Demo</div></body></html>".to_string()),
                prompt: None,
                out_lang: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(raw_art.summary.output_type, "interactive_html");
        assert!(!raw_art.content_md.contains("https://evil.com"));
        assert!(raw_art.content_md.contains("<div>Demo</div>"));
    }

    #[tokio::test]
    async fn create_interactive_artifact_resolves_course_via_plan_material_when_plan_course_null() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let conn = open_v8_memory();
        let course = materials::course_create(&conn, "Null Course Plan", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_plan_fb', ?1, 'pdf', 'Plan.pdf', 'plan.pdf', 'xyz', 'ready', ?2, ?2)",
            rusqlite::params![course.id, now],
        )
        .unwrap();
        let plan = {
            let mut c = conn;
            let p = plan_upsert(
                &mut c,
                StudyPlanInput {
                    id: None,
                    title: "Cross Course Plan".to_string(),
                    goal: None,
                    deadline: None,
                    course_id: None,
                    material_ids: vec!["mat_plan_fb".to_string()],
                },
            )
            .unwrap();
            (c, p)
        };
        let (conn, plan) = plan;

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let art = create_interactive_artifact(
            &state,
            CreateInteractiveArtifactInput {
                course_id: None,
                material_id: None,
                plan_id: Some(plan.id),
                template_slug: None,
                title: "Plan Fallback".to_string(),
                ks_data_json: None,
                raw_html: Some("<!doctype html><html><body><div>OK</div></body></html>".to_string()),
                prompt: None,
                out_lang: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(art.summary.course_id.as_deref(), Some(course.id.as_str()));
    }
}
