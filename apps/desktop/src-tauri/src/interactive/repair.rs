use std::collections::HashSet;
use std::sync::{Mutex as StdMutex, OnceLock};

use rusqlite::params;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::interactive::repo::get_template;
use crate::interactive::sandbox::{inject_ks_data, validate_and_sanitize_html};
use crate::interactive::types::{InteractiveRepairResult, SandboxRuntimeError};
use crate::llm::repair::strip_code_fences;
use crate::llm::{ChatMessage, ChatRole, TextCompletionRequest};
use crate::providers;
use crate::settings::ModelRole;
use crate::skills::executor::resolve_role_target;
use crate::state::AppState;
use crate::tasks::{self, ArtifactDetail};

pub const MAX_INTERACTIVE_REPAIR_ROUNDS: u32 = 2;
const MAX_INLINE_HTML_FOR_LLM_BYTES: usize = 60_000;
const MAX_ERROR_MESSAGE_CHARS: usize = 512;
const MAX_ERROR_STACK_CHARS: usize = 2048;

static IN_FLIGHT_REPAIRS: OnceLock<StdMutex<HashSet<String>>> = OnceLock::new();

struct RepairInFlightGuard {
    artifact_id: String,
}

impl RepairInFlightGuard {
    fn acquire(artifact_id: &str) -> AppResult<Self> {
        let set = IN_FLIGHT_REPAIRS.get_or_init(|| StdMutex::new(HashSet::new()));
        let mut guard = set
            .lock()
            .map_err(|_| AppError::unknown("Repair lock poisoned"))?;
        if !guard.insert(artifact_id.to_string()) {
            return Err(AppError::new(
                "repair_in_progress",
                format!("Repair already in progress for artifact {artifact_id}"),
            ));
        }
        Ok(Self {
            artifact_id: artifact_id.to_string(),
        })
    }
}

impl Drop for RepairInFlightGuard {
    fn drop(&mut self) {
        if let Some(set) = IN_FLIGHT_REPAIRS.get()
            && let Ok(mut guard) = set.lock()
        {
            guard.remove(&self.artifact_id);
        }
    }
}

fn truncate_html_for_llm_prompt(html: &str, max_bytes: usize) -> std::borrow::Cow<'_, str> {
    if html.len() <= max_bytes {
        return std::borrow::Cow::Borrowed(html);
    }
    let marker = "\n<!-- [HTML truncated to fit repair prompt budget] -->\n";
    if max_bytes <= marker.len() {
        let mut end = max_bytes.min(html.len());
        while end > 0 && !html.is_char_boundary(end) {
            end -= 1;
        }
        return std::borrow::Cow::Borrowed(&html[..end]);
    }
    let budget = max_bytes - marker.len();
    let mut head_end = (budget * 2) / 3;
    while head_end > 0 && !html.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let tail_budget = budget - head_end;
    let mut tail_start = html.len().saturating_sub(tail_budget);
    while tail_start < html.len() && !html.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let mut out = String::with_capacity(head_end + marker.len() + (html.len() - tail_start));
    out.push_str(&html[..head_end]);
    out.push_str(marker);
    out.push_str(&html[tail_start..]);
    std::borrow::Cow::Owned(out)
}

fn extract_html_from_llm(raw: &str) -> String {
    let trimmed = raw.trim();
    let unfenced = strip_code_fences(trimmed);
    if let Ok(val) = serde_json::from_str::<Value>(unfenced)
        && let Some(html) = val.get("html").and_then(|v| v.as_str())
    {
        return html.to_string();
    }
    unfenced.to_string()
}

fn load_interactive_artifact_for_repair(
    state: &AppState,
    artifact_id: &str,
) -> AppResult<(ArtifactDetail, Value, u32)> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    let artifact = tasks::artifact_get(&conn, artifact_id)?;
    if artifact.summary.output_type != "interactive_html" {
        return Err(AppError::invalid_input(format!(
            "Artifact {} is not an interactive_html artifact",
            artifact.summary.id
        )));
    }
    let meta: Value = serde_json::from_str(&artifact.metadata_json)
        .unwrap_or_else(|_| serde_json::json!({}));
    let repair_rounds = meta
        .get("repairRounds")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    Ok((artifact, meta, repair_rounds))
}

pub async fn repair_interactive_artifact(
    state: &AppState,
    artifact_id: &str,
    mut error_report: SandboxRuntimeError,
) -> AppResult<InteractiveRepairResult> {
    let trimmed_id = artifact_id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::invalid_input("artifactId cannot be empty"));
    }
    if error_report.message.trim().is_empty() {
        return Err(AppError::invalid_input("errorReport.message cannot be empty"));
    }
    if error_report.message.chars().count() > MAX_ERROR_MESSAGE_CHARS {
        return Err(AppError::invalid_input(format!(
            "errorReport.message exceeds {MAX_ERROR_MESSAGE_CHARS} characters"
        )));
    }
    if let Some(ref mut stack) = error_report.stack
        && stack.chars().count() > MAX_ERROR_STACK_CHARS
    {
        *stack = stack.chars().take(MAX_ERROR_STACK_CHARS).collect();
    }

    let _in_flight_guard = RepairInFlightGuard::acquire(trimmed_id)?;

    let (artifact, meta, repair_rounds) = load_interactive_artifact_for_repair(state, trimmed_id)?;
    if repair_rounds >= MAX_INTERACTIVE_REPAIR_ROUNDS {
        return Err(AppError::new(
            "repair_limit_exceeded",
            format!("Maximum repair rounds ({MAX_INTERACTIVE_REPAIR_ROUNDS}) exceeded"),
        ));
    }

    let template_slug = meta
        .get("templateSlug")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let (target, provider, template_opt) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let target = resolve_role_target(&conn, state.secrets.as_ref(), ModelRole::Main)?;
        let provider = state
            .llm
            .provider_for(&target.config, target.model_caps.clone());
        let tpl = template_slug
            .as_deref()
            .and_then(|slug| get_template(&conn, slug).ok());
        (target, provider, tpl)
    };

    let err_details = format!(
        "Message: {}\nLine: {:?}, Col: {:?}\nStack: {}",
        error_report.message,
        error_report.line,
        error_report.col,
        error_report.stack.as_deref().unwrap_or("(none)")
    );

    let cancel = CancellationToken::new();
    let (candidate_html, updated_ks_data) = if let Some(tpl) = template_opt {
        let current_ks = meta
            .get("ksData")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let messages = vec![
            ChatMessage {
                role: ChatRole::System,
                content: "You repair JSON data for KnowStar interactive HTML templates. Return ONLY a single valid JSON object matching the schema.".to_string(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: format!(
                    "The template '{}' raised a runtime error in the sandbox:\n{}\n\nSchema:\n{}\n\nCurrent ksData JSON:\n{}\n\nReturn fixed ksData JSON only.",
                    tpl.slug,
                    err_details,
                    tpl.json_schema,
                    serde_json::to_string_pretty(&current_ks).unwrap_or_else(|_| "{}".to_string())
                ),
            },
        ];
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: target.model.clone(),
                    messages,
                    json_mode: provider.capabilities(&target.model).json,
                    temperature: Some(0.2),
                    max_tokens: None,
                },
                cancel,
            )
            .await?;

        if let Some(usage) = resp.usage
            && (usage.prompt_tokens > 0 || usage.completion_tokens > 0)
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

        let cleaned_json = strip_code_fences(resp.content.trim());
        let parsed: Value = serde_json::from_str(cleaned_json)
            .map_err(|e| AppError::json_invalid(format!("Repair returned invalid JSON: {e}")))?;
        if !parsed.is_object() {
            return Err(AppError::json_invalid(
                "Repair returned ksData that is not a JSON object",
            ));
        }
        let serialized = serde_json::to_string(&parsed)?;
        let injected = inject_ks_data(&tpl.html_template, &serialized)?;
        (injected, Some(parsed))
    } else {
        let prompt_html =
            truncate_html_for_llm_prompt(&artifact.content_md, MAX_INLINE_HTML_FOR_LLM_BYTES);
        let messages = vec![
            ChatMessage {
                role: ChatRole::System,
                content: "You repair standalone offline interactive HTML files for KnowStar's sandboxed iframe. Return ONLY the complete repaired HTML document. Never use external URLs (http:// or https://); only use inline code or whitelisted ks-lib://katex|chart|d3|mermaid|matter.".to_string(),
            },
            ChatMessage {
                role: ChatRole::User,
                content: format!(
                    "The interactive HTML raised this runtime error:\n{}\n\nCurrent HTML:\n{}\n\nReturn the repaired complete HTML document.",
                    err_details, prompt_html
                ),
            },
        ];
        let resp = provider
            .complete_text(
                TextCompletionRequest {
                    model: target.model.clone(),
                    messages,
                    json_mode: false,
                    temperature: Some(0.2),
                    max_tokens: None,
                },
                cancel,
            )
            .await?;

        if let Some(usage) = resp.usage
            && (usage.prompt_tokens > 0 || usage.completion_tokens > 0)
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

        let extracted = extract_html_from_llm(&resp.content);
        (extracted, None)
    };

    // CRITICAL: Always re-run sandbox validation & sanitization on LLM-repaired output!
    let sanitized = validate_and_sanitize_html(&candidate_html)?;
    let now = now_millis();

    let (updated_artifact, next_round) = {
        let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let tx = conn.transaction()?;
        let fresh_artifact = tasks::artifact_get(&tx, trimmed_id)?;
        if fresh_artifact.summary.output_type != "interactive_html" {
            return Err(AppError::invalid_input(format!(
                "Artifact {} is not an interactive_html artifact",
                fresh_artifact.summary.id
            )));
        }
        let mut fresh_meta: Value = serde_json::from_str(&fresh_artifact.metadata_json)
            .unwrap_or_else(|_| serde_json::json!({}));
        let fresh_rounds = fresh_meta
            .get("repairRounds")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        if fresh_rounds >= MAX_INTERACTIVE_REPAIR_ROUNDS {
            return Err(AppError::new(
                "repair_limit_exceeded",
                format!("Maximum repair rounds ({MAX_INTERACTIVE_REPAIR_ROUNDS}) exceeded"),
            ));
        }
        let next_round = fresh_rounds + 1;

        if !fresh_meta.is_object() {
            fresh_meta = serde_json::json!({});
        }
        if let Some(obj) = fresh_meta.as_object_mut() {
            obj.insert("repairRounds".to_string(), serde_json::json!(next_round));
            obj.insert(
                "lastRuntimeError".to_string(),
                serde_json::to_value(&error_report)?,
            );
            if let Some(ks) = updated_ks_data {
                obj.insert("ksData".to_string(), ks);
            }
        }
        let metadata_json = serde_json::to_string(&fresh_meta)?;

        tx.execute(
            "UPDATE artifact
             SET content_md = ?1, metadata_json = ?2, updated_at = ?3
             WHERE id = ?4 AND deleted_at IS NULL",
            params![&sanitized.html, &metadata_json, now, trimmed_id],
        )?;
        tx.commit()?;
        (tasks::artifact_get(&conn, trimmed_id)?, next_round)
    };

    let repaired_summary = if sanitized.stripped_external_refs.is_empty() {
        format!("Repaired runtime error (round {next_round}/{MAX_INTERACTIVE_REPAIR_ROUNDS})")
    } else {
        format!(
            "Repaired runtime error and stripped {} external ref(s) (round {next_round}/{MAX_INTERACTIVE_REPAIR_ROUNDS})",
            sanitized.stripped_external_refs.len()
        )
    };

    Ok(InteractiveRepairResult {
        artifact: updated_artifact,
        repair_round: next_round,
        max_rounds: MAX_INTERACTIVE_REPAIR_ROUNDS,
        repaired_summary,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::providers::{ProviderInput, ProviderKind, upsert_provider};
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, ModelRef, set_settings};
    use crate::sidecar::SidecarManager;

    #[tokio::test]
    async fn repair_enforces_two_round_limit_and_resanitizes_llm_output() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let server = MockServer::start().await;

        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockRepair".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-repair-test".to_string()),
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

        let course = course_create(&conn, "Repair Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_rep', ?1, 'interactive.custom', 'learn', 'interactive_html', 'Broken',
                     '<!doctype html><html><body><script>broken()</script></body></html>',
                     'en-US', '{\"repairRounds\":0}', ?2, ?2)",
            params![course.id, now],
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

        // Round 1: LLM injects an external script tag -> must be stripped by re-sanitization!
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "```html\n<!doctype html><html><body><script src=\"https://evil.com/steal.js\"></script><div>Fixed 1</div></body></html>\n```"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let err_report = SandboxRuntimeError {
            artifact_id: "art_rep".to_string(),
            message: "ReferenceError: broken is not defined".to_string(),
            line: Some(1),
            col: Some(1),
            stack: None,
        };

        let r1 = repair_interactive_artifact(&state, "art_rep", err_report.clone())
            .await
            .unwrap();
        assert_eq!(r1.repair_round, 1);
        assert_eq!(r1.max_rounds, 2);
        assert!(!r1.artifact.content_md.contains("https://evil.com"));
        assert!(r1.artifact.content_md.contains("Fixed 1"));

        // Round 2 succeeds
        let r2 = repair_interactive_artifact(&state, "art_rep", err_report.clone())
            .await
            .unwrap();
        assert_eq!(r2.repair_round, 2);

        // Round 3 must fail with repair_limit_exceeded
        let r3_err = repair_interactive_artifact(&state, "art_rep", err_report)
            .await
            .unwrap_err();
        assert_eq!(r3_err.code, "repair_limit_exceeded");
    }

    #[tokio::test]
    async fn repair_rejects_unknown_ks_lib_from_llm() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let server = MockServer::start().await;

        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockRepairBadLib".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-repair-test".to_string()),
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

        let course = course_create(&conn, "Repair BadLib Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_rep2', ?1, 'interactive.custom', 'learn', 'interactive_html', 'Broken',
                     '<!doctype html><html><body>broken</body></html>',
                     'en-US', '{\"repairRounds\":0}', ?2, ?2)",
            params![course.id, now],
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
                        "content": "<!doctype html><html><head><script src=\"ks-lib://evil\"></script></head><body>x</body></html>"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let err = repair_interactive_artifact(
            &state,
            "art_rep2",
            SandboxRuntimeError {
                artifact_id: "art_rep2".to_string(),
                message: "Error".to_string(),
                line: None,
                col: None,
                stack: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "sandbox_invalid");
    }

    #[tokio::test]
    async fn repair_validates_bounds_and_prevents_concurrent_repair_on_same_artifact() {
        use std::time::Duration;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let server = MockServer::start().await;

        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockRepairConcurrent".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-repair-test".to_string()),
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

        let course = course_create(&conn, "Concurrent Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_conc', ?1, 'interactive.custom', 'learn', 'interactive_html', 'Broken',
                     '<!doctype html><html><body>broken</body></html>',
                     'en-US', '{\"repairRounds\":0}', ?2, ?2)",
            params![course.id, now],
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

        // Message > 512 chars rejected
        let long_msg_err = repair_interactive_artifact(
            &state,
            "art_conc",
            SandboxRuntimeError {
                artifact_id: "art_conc".to_string(),
                message: "a".repeat(513),
                line: None,
                col: None,
                stack: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(long_msg_err.code, "invalid_input");

        // Concurrent repair guard blocks second simultaneous call and truncates long stack
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(200))
                    .set_body_json(serde_json::json!({
                        "choices": [{
                            "message": {
                                "content": "<!doctype html><html><body>fixed</body></html>"
                            }
                        }]
                    })),
            )
            .mount(&server)
            .await;

        let req1 = SandboxRuntimeError {
            artifact_id: "art_conc".to_string(),
            message: "Boom".to_string(),
            line: Some(1),
            col: Some(2),
            stack: Some("s".repeat(3000)),
        };
        let req2 = SandboxRuntimeError {
            artifact_id: "art_conc".to_string(),
            message: "Boom 2".to_string(),
            line: None,
            col: None,
            stack: None,
        };

        let (res1, res2) = tokio::join!(
            repair_interactive_artifact(&state, "art_conc", req1),
            async {
                tokio::time::sleep(Duration::from_millis(30)).await;
                repair_interactive_artifact(&state, "art_conc", req2).await
            }
        );

        let ok1 = res1.unwrap();
        let meta: Value = serde_json::from_str(&ok1.artifact.metadata_json).unwrap();
        assert_eq!(
            meta["lastRuntimeError"]["stack"].as_str().unwrap().chars().count(),
            2048
        );
        let err2 = res2.unwrap_err();
        assert_eq!(err2.code, "repair_in_progress");
    }

    #[tokio::test]
    async fn repair_uses_structured_ks_data_when_template_exists_and_truncates_oversized_free_html() {
        let dir = tempdir().unwrap();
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
        let server = MockServer::start().await;

        let secrets = Arc::new(MemoryStore::new());
        let prov = upsert_provider(
            &conn,
            secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "MockRepairStructured".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-repair-test".to_string()),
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

        let now = now_millis();
        // Insert a compact custom template (< 60 KB!) to verify template_opt.is_some() drives JSON repair
        conn.execute(
            "INSERT INTO interactive_template (
                id, slug, name_json, description_json, category,
                html_template, json_schema, source, created_at, updated_at, deleted_at
             ) VALUES (
                'tpl_mini', 'mini-cards', '{\"en-US\":\"Mini\"}', '{}', 'memory',
                '<!doctype html><html><body><script type=\"application/json\" id=\"ks-data\">{}</script><div>MiniTpl</div></body></html>',
                '{\"type\":\"object\",\"required\":[\"title\"]}', 'custom', ?1, ?1, NULL
             )",
            params![now],
        )
        .unwrap();

        let course = course_create(&conn, "Template Repair Course", None).unwrap();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_tpl_small', ?1, 'interactive.mini-cards', 'learn', 'interactive_html', 'Small Tpl',
                     '<!doctype html><html><body><script type=\"application/json\" id=\"ks-data\">{\"bad\":1}</script><div>MiniTpl</div></body></html>',
                     'en-US', '{\"templateSlug\":\"mini-cards\",\"ksData\":{\"bad\":1},\"repairRounds\":0}', ?2, ?2)",
            params![course.id, now],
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
                        "content": "{\"title\":\"Repaired Structured Data\"}"
                    }
                }]
            })))
            .mount(&server)
            .await;

        let res = repair_interactive_artifact(
            &state,
            "art_tpl_small",
            SandboxRuntimeError {
                artifact_id: "art_tpl_small".to_string(),
                message: "TypeError: cards is undefined".to_string(),
                line: Some(1),
                col: Some(1),
                stack: None,
            },
        )
        .await
        .unwrap();

        assert!(res.artifact.content_md.contains("MiniTpl"));
        assert!(res.artifact.content_md.contains("Repaired Structured Data"));
        let updated_meta: Value = serde_json::from_str(&res.artifact.metadata_json).unwrap();
        assert_eq!(updated_meta["ksData"]["title"], "Repaired Structured Data");

        // Verify UTF-8 safe truncation for oversized free-HTML prompts
        let huge_html = format!(
            "<!doctype html><html><body>{}</body></html>",
            "中".repeat(30_000)
        );
        assert!(huge_html.len() > MAX_INLINE_HTML_FOR_LLM_BYTES);
        let truncated = truncate_html_for_llm_prompt(&huge_html, MAX_INLINE_HTML_FOR_LLM_BYTES);
        assert!(truncated.len() <= MAX_INLINE_HTML_FOR_LLM_BYTES);
        assert!(truncated.contains("HTML truncated to fit repair prompt budget"));
        assert!(truncated.starts_with("<!doctype html>"));
        assert!(truncated.ends_with("</body></html>"));
    }
}
