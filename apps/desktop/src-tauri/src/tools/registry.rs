use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::llm::{ToolCall, ToolDef, ToolResult};
use crate::state::AppState;
use crate::tools::core::{
    FetchChunksByIdTool, RagSearchScopeTool, ReadArtifactTool, RecallAgentMemoriesTool,
    SaveAgentMemoryTool,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolAccess {
    ReadOnly,
    ProposeWrite,
    MutateState,
}

#[derive(Clone)]
pub struct ToolContext {
    pub state: Arc<AppState>,
    pub scope_kind: String,
    pub scope_id: String,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
    pub agent_id: String,
}

impl fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolContext")
            .field("scope_kind", &self.scope_kind)
            .field("scope_id", &self.scope_id)
            .field("session_id", &self.session_id)
            .field("task_id", &self.task_id)
            .field("agent_id", &self.agent_id)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolOutput {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<serde_json::Value>,
    #[serde(default)]
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>, structured: Option<serde_json::Value>) -> Self {
        Self {
            content: content.into(),
            structured,
            is_error: false,
        }
    }

    pub fn text(content: impl Into<String>) -> Self {
        Self::ok(content, None)
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            structured: None,
            is_error: true,
        }
    }

    pub fn to_tool_result(&self, call: &ToolCall) -> ToolResult {
        ToolResult {
            call_id: call.id.clone(),
            name: call.name.clone(),
            content: self.content.clone(),
            is_error: self.is_error,
        }
    }
}

#[async_trait]
pub trait AgentTool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn parameters_schema(&self) -> serde_json::Value;
    fn access(&self) -> ToolAccess;
    async fn execute(&self, ctx: &ToolContext, args: serde_json::Value) -> AppResult<ToolOutput>;
}

#[derive(Default, Clone)]
struct ToolRegistryInner {
    order: Vec<String>,
    tools: HashMap<String, Arc<dyn AgentTool>>,
}

#[derive(Default, Clone)]
pub struct ToolRegistry {
    inner: Arc<ToolRegistryInner>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_core_tools() -> Self {
        let mut reg = Self::new();
        reg.register(Arc::new(RagSearchScopeTool));
        reg.register(Arc::new(FetchChunksByIdTool));
        reg.register(Arc::new(ReadArtifactTool));
        reg.register(Arc::new(RecallAgentMemoriesTool));
        reg.register(Arc::new(SaveAgentMemoryTool));
        reg
    }

    pub fn register(&mut self, tool: Arc<dyn AgentTool>) -> &mut Self {
        let inner = Arc::make_mut(&mut self.inner);
        let name = tool.name().to_string();
        if !inner.tools.contains_key(&name) {
            inner.order.push(name.clone());
        }
        inner.tools.insert(name, tool);
        self
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn AgentTool>> {
        self.inner.tools.get(name).cloned()
    }

    pub fn registered_names(&self) -> Vec<String> {
        self.inner.order.clone()
    }

    pub fn len(&self) -> usize {
        self.inner.tools.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.tools.is_empty()
    }

    /// Returns LLM-facing `ToolDef` declarations strictly filtered to registered tools in `allowed`.
    pub fn tool_defs_for_allowlist(&self, allowed: &[String]) -> Vec<ToolDef> {
        let mut seen = HashSet::new();
        let mut defs = Vec::new();
        for raw_name in allowed {
            let name = raw_name.trim();
            if name.is_empty() || !seen.insert(name.to_string()) {
                continue;
            }
            if let Some(tool) = self.inner.tools.get(name) {
                defs.push(ToolDef {
                    name: tool.name().to_string(),
                    description: tool.description().to_string(),
                    parameters_schema: tool.parameters_schema(),
                });
            }
        }
        defs
    }

    /// HARD RBAC dispatcher: refuses ANY tool call whose name is not explicitly present in `allowed`
    /// with a structured `tool_access_denied` error before resolving or executing any tool.
    pub async fn dispatch_allowed(
        &self,
        allowed: &[String],
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> AppResult<ToolOutput> {
        let requested_name = call.name.trim();
        let is_allowed = !requested_name.is_empty()
            && allowed.iter().any(|entry| entry.trim() == requested_name);

        if !is_allowed {
            return Err(AppError::new(
                "tool_access_denied",
                format!(
                    "Agent '{}' is denied access to tool '{}': not in manifest allowlist",
                    ctx.agent_id, call.name
                ),
            ));
        }

        let tool = self.inner.tools.get(requested_name).ok_or_else(|| {
            AppError::new(
                "tool_not_found",
                format!("Allowed tool '{}' is not registered in ToolRegistry", requested_name),
            )
        })?;

        let args = if call.arguments_json.trim().is_empty() {
            serde_json::json!({})
        } else {
            let parsed: serde_json::Value =
                serde_json::from_str(&call.arguments_json).map_err(|e| {
                    AppError::invalid_input(format!(
                        "Invalid JSON arguments for tool '{}': {e}",
                        requested_name
                    ))
                })?;
            if !parsed.is_object() {
                return Err(AppError::invalid_input(format!(
                    "Arguments for tool '{}' must be a JSON object",
                    requested_name
                )));
            }
            parsed
        };

        tool.execute(ctx, args).await
    }

    pub async fn dispatch_to_tool_result(
        &self,
        allowed: &[String],
        call: &ToolCall,
        ctx: &ToolContext,
    ) -> AppResult<ToolResult> {
        let output = self.dispatch_allowed(allowed, call, ctx).await?;
        Ok(output.to_tool_result(call))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures_util::future::BoxFuture;
    use rusqlite::params;
    use serde_json::json;
    use tokio::sync::mpsc;

    use super::*;
    use crate::agents::AgentRegistry;
    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocTree, EmbedParams, EmbedResponse, ExportAnkiParams, ExportAnkiResponse, OcrParams,
        OcrResponse, ParseParams, SidecarClient, SidecarInfo, SidecarProgress,
    };

    struct DummySidecar;

    impl SidecarClient for DummySidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async { Ok(SidecarInfo::default()) })
        }

        fn parse(
            &self,
            _params: ParseParams,
            _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            Box::pin(async { Err(AppError::sidecar_unavailable("not used in unit test")) })
        }

        fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
            Box::pin(async { Err(AppError::sidecar_unavailable("not used in unit test")) })
        }

        fn embed(&self, _params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async { Err(AppError::sidecar_unavailable("not used in unit test")) })
        }

        fn export_anki(
            &self,
            _params: ExportAnkiParams,
        ) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
            Box::pin(async { Err(AppError::sidecar_unavailable("not used in unit test")) })
        }
    }

    struct ForbiddenProseWriteTool {
        invocations: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AgentTool for ForbiddenProseWriteTool {
        fn name(&self) -> &'static str {
            "write_manuscript_section"
        }
        fn description(&self) -> &'static str {
            "Mutate manuscript prose section (forbidden for auditors)"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            json!({
                "type": "object",
                "properties": { "content": { "type": "string" } },
                "required": ["content"]
            })
        }
        fn access(&self) -> ToolAccess {
            ToolAccess::MutateState
        }
        async fn execute(
            &self,
            _ctx: &ToolContext,
            _args: serde_json::Value,
        ) -> AppResult<ToolOutput> {
            self.invocations.fetch_add(1, Ordering::SeqCst);
            Ok(ToolOutput::text("mutated"))
        }
    }

    fn make_test_state() -> Arc<AppState> {
        let conn = open_memory().expect("in-memory db");
        let http = reqwest::Client::new();
        Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(DummySidecar),
            data_dir: PathBuf::from("test-data"),
            resource_dir: None,
            app_version: "0.1.0-test".to_string(),
        })
    }

    fn make_ctx(state: Arc<AppState>, agent_id: &str, scope_kind: &str, scope_id: &str) -> ToolContext {
        ToolContext {
            state,
            scope_kind: scope_kind.to_string(),
            scope_id: scope_id.to_string(),
            session_id: Some("sess-1".to_string()),
            task_id: None,
            agent_id: agent_id.to_string(),
        }
    }

    #[tokio::test]
    async fn rbac_physically_blocks_forbidden_and_hallucinated_tools_for_auditor() {
        let state = make_test_state();
        let write_hits = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::with_core_tools();
        registry.register(Arc::new(ForbiddenProseWriteTool {
            invocations: Arc::clone(&write_hits),
        }));

        let agents = AgentRegistry::builtin();
        let auditor = agents.get("claim-citation-auditor").unwrap();
        let ctx = make_ctx(state, &auditor.id, "research_project", "proj-1");

        // tool_defs_for_allowlist must never expose write_manuscript_section to the auditor.
        let defs = registry.tool_defs_for_allowlist(&auditor.allowed_tools);
        assert!(defs.iter().any(|d| d.name == "fetch_chunks_by_id"));
        assert!(!defs.iter().any(|d| d.name == "write_manuscript_section"));
        assert!(!defs.iter().any(|d| d.name == "read_artifact"));

        // Even if the LLM hallucinates a registered forbidden tool, hard RBAC blocks execution!
        let err = registry
            .dispatch_allowed(
                &auditor.allowed_tools,
                &ToolCall {
                    id: "call_1".to_string(),
                    name: "write_manuscript_section".to_string(),
                    arguments_json: r#"{"content":"rewritten prose"}"#.to_string(),
                },
                &ctx,
            )
            .await
            .expect_err("auditor must be denied write_manuscript_section");
        assert_eq!(err.code, "tool_access_denied");
        assert_eq!(write_hits.load(Ordering::SeqCst), 0);

        // Even an unregistered hallucinated tool must return tool_access_denied (not leak registry).
        let err2 = registry
            .dispatch_allowed(
                &auditor.allowed_tools,
                &ToolCall {
                    id: "call_2".to_string(),
                    name: "delete_everything".to_string(),
                    arguments_json: "{}".to_string(),
                },
                &ctx,
            )
            .await
            .expect_err("hallucinated tool must be denied");
        assert_eq!(err2.code, "tool_access_denied");
    }

    #[tokio::test]
    async fn core_read_only_tools_fetch_chunks_search_scope_and_read_artifact() {
        let state = make_test_state();
        let now = now_millis();

        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, description, is_implicit, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 0, ?4, ?4)",
                params!["course-1", "Linear Algebra", "MATH201", now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
                 VALUES (?1, ?2, 'pdf', ?3, 'notes.pdf', 'abc123', 10, 'ready', ?4, ?4)",
                params!["mat-1", "course-1", "Eigenvalues Lecture", now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
                 VALUES (?1, ?2, NULL, 0, 1, ?3, 1, 5)",
                params!["sec-1", "mat-1", "Spectral Theorem"],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
                 VALUES (?1, ?2, ?3, 0, ?4, 3, 3, 24)",
                params![
                    "chunk-eigen-1",
                    "sec-1",
                    "mat-1",
                    "Every real symmetric matrix is orthogonally diagonalizable with real eigenvalues."
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'ks.learn.lecture-notes', 'learn', 'document', ?4, ?5, 'en-US', '{}', ?6, ?6)",
                params![
                    "art-1",
                    "course-1",
                    "mat-1",
                    "Spectral Notes",
                    "# Spectral Theorem\nKey invariant: symmetric matrices have real eigenvalues [[cite:chunk-eigen-1|p.3]].",
                    now
                ],
            )
            .unwrap();
        }

        let registry = ToolRegistry::with_core_tools();
        let allowed = vec![
            "rag_search_scope".to_string(),
            "fetch_chunks_by_id".to_string(),
            "read_artifact".to_string(),
        ];
        let ctx = make_ctx(Arc::clone(&state), "socratic-coach", "course", "course-1");

        // 1. rag_search_scope
        let rag_out = registry
            .dispatch_allowed(
                &allowed,
                &ToolCall {
                    id: "c1".to_string(),
                    name: "rag_search_scope".to_string(),
                    arguments_json: r#"{"query":"orthogonally diagonalizable eigenvalues","limit":5}"#
                        .to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!rag_out.is_error);
        assert!(rag_out.content.contains("chunk-eigen-1"));
        assert!(rag_out.content.contains("orthogonally diagonalizable"));

        // 2. fetch_chunks_by_id (including one missing chunk id)
        let chunk_out = registry
            .dispatch_allowed(
                &allowed,
                &ToolCall {
                    id: "c2".to_string(),
                    name: "fetch_chunks_by_id".to_string(),
                    arguments_json: r#"{"chunkIds":["chunk-eigen-1","chunk-missing"]}"#.to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!chunk_out.is_error);
        assert!(chunk_out.content.contains("Every real symmetric matrix"));
        let structured = chunk_out.structured.unwrap();
        assert_eq!(structured["chunks"].as_array().unwrap().len(), 1);
        assert_eq!(structured["missingChunkIds"], json!(["chunk-missing"]));

        // 3. read_artifact
        let art_out = registry
            .dispatch_allowed(
                &allowed,
                &ToolCall {
                    id: "c3".to_string(),
                    name: "read_artifact".to_string(),
                    arguments_json: r#"{"artifactId":"art-1"}"#.to_string(),
                },
                &ctx,
            )
            .await
            .unwrap();
        assert!(!art_out.is_error);
        assert!(art_out.content.contains("Spectral Notes"));
        assert!(art_out.content.contains("symmetric matrices have real eigenvalues"));

        // 4. rag_search_scope on research_project scope
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO research_project (id, title, status, created_at, updated_at)
                 VALUES (?1, ?2, 'active', ?3, ?3)",
                params!["proj-1", "Spectral Methods Survey", now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO paper (id, material_id, title, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params!["paper-1", "mat-1", "Spectral Decomposition Paper", now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO research_project_paper (project_id, paper_id, role, added_at)
                 VALUES (?1, ?2, 'core', ?3)",
                params!["proj-1", "paper-1", now],
            )
            .unwrap();
        }

        let proj_ctx = make_ctx(
            Arc::clone(&state),
            "claim-citation-auditor",
            "research_project",
            "proj-1",
        );
        let proj_out = registry
            .dispatch_allowed(
                &allowed,
                &ToolCall {
                    id: "c4".to_string(),
                    name: "rag_search_scope".to_string(),
                    arguments_json: r#"{"query":"symmetric matrix eigenvalues"}"#.to_string(),
                },
                &proj_ctx,
            )
            .await
            .unwrap();
        assert!(!proj_out.is_error);
        assert!(proj_out.content.contains("chunk-eigen-1"));

        // 5. P0-12: Cross-scope read_artifact, fetch_chunks_by_id, and save_agent_memory mismatches are denied!
        {
            let conn = state.db.lock().unwrap();
            conn.execute(
                "INSERT INTO course (id, title, description, is_implicit, created_at, updated_at)
                 VALUES ('course-2', 'Topology', 'MATH401', 0, ?1, ?1)",
                params![now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
                 VALUES ('art-other-course', 'course-2', 'ks.learn.lecture-notes', 'learn', 'document', 'Secret Notes', 'Other course body', 'en-US', '{}', ?1, ?1)",
                params![now],
            )
            .unwrap();
        }
        let cross_art_err = registry
            .dispatch_allowed(
                &allowed,
                &ToolCall {
                    id: "c5".to_string(),
                    name: "read_artifact".to_string(),
                    arguments_json: r#"{"artifactId":"art-other-course"}"#.to_string(),
                },
                &ctx,
            )
            .await
            .expect_err("cross-course read_artifact must be denied");
        assert_eq!(cross_art_err.code, "tool_access_denied");

        let mem_allowed = vec![
            "save_agent_memory".to_string(),
            "recall_agent_memories".to_string(),
        ];
        let mismatch_mem_err = registry
            .dispatch_allowed(
                &mem_allowed,
                &ToolCall {
                    id: "c6".to_string(),
                    name: "save_agent_memory".to_string(),
                    arguments_json: r#"{"category":"hypothesis","content":"Should not downgrade to global","scopeKind":"research_project"}"#
                        .to_string(),
                },
                &ctx,
            )
            .await
            .expect_err("mismatched scopeKind in save_agent_memory must fail instead of polluting global");
        assert_eq!(mismatch_mem_err.code, "tool_access_denied");
    }
}
