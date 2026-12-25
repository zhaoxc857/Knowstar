//! R1–R5 Research Hub E2E Tests (100% Offline: wiremock + SQLite + TempDir).
//!
//! Covers:
//! - Migration 0009 (v8 -> v9), schema integrity, Research Library isolation & soft-delete cascade
//! - Multi-source paper search deduplication (arXiv + OpenAlex + S2 + Crossref), identifier lookup & 429 fallback
//! - SSRF-safe OA PDF download checks (scheme/userinfo/private IP/IPv6/redirect/size/PDF magic) + ingestion
//! - BibTeX / RIS / APA 7th / GB/T 7714-2015 parse & export
//! - Zotero Mode A (.bib + Better BibTeX file={...} path security) & Mode B (zotero.sqlite snapshot under concurrent lock)
//! - Research reading & multi-paper skills, tldr_json & repro_checklist_json persistence, RAG isolation & Tutor scoping
//! - Citation graph ID resolution, 24h TTL cache, local matching, 4 node statuses & 100% offline read

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use knowstar_lib::db::{
    LATEST_SCHEMA_VERSION, ensure_sqlite_vec, now_millis, open_db, open_memory, run_migrations,
};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::{LlmGateway, RetryConfig};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::materials::{course_create, course_list, material_delete, material_list};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::rag::chunker::{ChunkRow, SectionRow};
use knowstar_lib::rag::search::rag_search_materials;
use knowstar_lib::research::{
    AcademicProviderId, BibImportInput, CitationExportFormat, CitationExportInput,
    CitationGraphFetchInput, DownloadPolicy, PaperCreateInput, PaperIngestEvent, PaperListFilter,
    PaperNoteKind, PaperNoteUpsertInput, PaperReadStatus, PaperSearchInput, PaperTldrCard,
    PaperUpdateInput, ProjectPaperRole, ProviderEndpoints, RESEARCH_LIBRARY_COURSE_ID,
    ReproChecklistItem, ResearchProjectInput, ResearchProjectStatus, ZoteroScanInput,
    download_pdf_with_policy, ensure_research_library_course,
    fetch_citation_graph_with_endpoints, import_by_identifier_with_endpoints,
    ingest_local_pdf_into_library, normalize_arxiv_id, parse_bibliography,
    research_citation_graph_get,
    research_citations_export, research_compare_matrix_export_csv, research_note_delete,
    research_note_export_md, research_note_list, research_note_upsert, research_paper_create,
    research_paper_delete, research_paper_get, research_paper_get_by_material,
    research_paper_import_bib, research_paper_link_material, research_paper_list,
    research_paper_update, research_project_add_paper, research_project_delete,
    research_project_get, research_project_list, research_project_remove_paper,
    research_project_upsert, research_s2_key_set, research_s2_key_status,
    research_zotero_scan_import, search_papers_with_endpoints, verify_pdf_magic_bytes,
};
use knowstar_lib::research::download::{
    download_pdf_with_policy_and_limit, validate_and_resolve_url,
};
use knowstar_lib::research::providers::{ParsedIdentifier, parse_paper_identifier};
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::{
    SaveCustomSkillInput, seed_builtin_skills, seed_community_skills, seed_research_skills,
    skill_delete_custom, skill_get, skill_import_md, skill_list, skill_save_custom, skill_toggle,
};
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::repo::research_artifacts_list;
use knowstar_lib::tasks::runner::run_skill_task_to_completion_with_params;
use knowstar_lib::tasks::{RunSkillRequest, TaskStatus, artifact_get, noop_emitter};
use knowstar_lib::tutor::{
    CreateTutorSessionInput, TutorSendInput, TutorStreamEvent, tutor_send_with_emitter,
    tutor_session_create,
};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn setup_research_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    seed_research_skills(&conn).unwrap();
    seed_community_skills(&conn).unwrap();

    let http = knowstar_lib::http_client();
    let llm = Arc::new(LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig::no_retry(),
        5,
    ));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        sidecar: Arc::new(SidecarManager::with_dirs(None, Some(data_dir.clone()))),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

fn configure_mock_main_llm(state: &Arc<AppState>, base_url: &str) {
    let mut conn = state.db.lock().unwrap();
    let prov = upsert_provider(
        &conn,
        state.secrets.as_ref(),
        ProviderInput {
            id: None,
            name: "ResearchMockProvider".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: Some("sk-research-test".to_string()),
        },
    )
    .unwrap();
    save_fetched_models(&mut conn, &prov.id, &["mock-research".to_string()]).unwrap();
    set_model_caps(
        &conn,
        &prov.id,
        "mock-research",
        &ModelCaps {
            vision: false,
            json: true,
            tools: true,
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
            model: "mock-research".to_string(),
        },
    );
    set_settings(
        &conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: Some("en-US".to_string()),
            theme: Theme::Light,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: true,
            ..AppSettings::default()
        },
    )
    .unwrap();
}

fn openai_chat_json(content: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "chatcmpl-rh",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop"
        }],
        "usage": { "prompt_tokens": 120, "completion_tokens": 80, "total_tokens": 200 }
    })
}

fn seed_material_cache_for_pdf(conn: &Connection, pdf_bytes: &[u8], title: &str, text: &str) {
    let mut hasher = Sha256::new();
    hasher.update(pdf_bytes);
    let digest = hasher.finalize();
    let mut sha = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut sha, "{b:02x}");
    }
    let sec_id = Uuid::now_v7().to_string();
    let chunk_id = Uuid::now_v7().to_string();
    let sections = vec![SectionRow {
        id: sec_id.clone(),
        material_id: String::new(),
        parent_id: None,
        ord: 0,
        level: 1,
        title: title.to_string(),
        page_start: 1,
        page_end: 1,
    }];
    let chunks = vec![ChunkRow {
        id: chunk_id,
        section_id: sec_id,
        material_id: String::new(),
        ord: 0,
        page_start: 1,
        page_end: 1,
        bbox_json: None,
        text: text.to_string(),
        token_count: 32,
    }];
    let mut emb_blob = Vec::with_capacity(1024 * 4);
    for i in 0..1024 {
        let val: f32 = if i == 0 { 1.0 } else { 0.0 };
        emb_blob.extend_from_slice(&val.to_le_bytes());
    }
    let now = now_millis();
    conn.execute(
        "INSERT INTO material_cache (
            sha256, kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
            text_content, sections_json, chunks_json, embeddings_blob, slides_json, created_at, updated_at
         ) VALUES (?1, 'pdf', 1, 'en', 0, NULL, '[]', ?2, ?3, ?4, ?5, '[]', ?6, ?6)
         ON CONFLICT(sha256) DO UPDATE SET
            text_content = excluded.text_content,
            sections_json = excluded.sections_json,
            chunks_json = excluded.chunks_json,
            embeddings_blob = excluded.embeddings_blob,
            updated_at = excluded.updated_at",
        params![
            sha,
            text,
            serde_json::to_string(&sections).unwrap(),
            serde_json::to_string(&chunks).unwrap(),
            emb_blob,
            now
        ],
    )
    .unwrap();
}

fn seed_ready_material_with_chunk(
    conn: &Connection,
    course_id: &str,
    title: &str,
    chunk_text: &str,
    page: i64,
) -> (String, String) {
    let now = now_millis();
    let mat_id = Uuid::now_v7().to_string();
    let sec_id = Uuid::now_v7().to_string();
    let chunk_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, lang, text_content, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', ?3, ?4, ?5, 4, 'ready', 'en', ?6, ?7, ?7)",
        params![
            mat_id,
            course_id,
            title,
            format!("/mock/{mat_id}.pdf"),
            Uuid::now_v7().to_string(),
            chunk_text,
            now
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Method', ?3, ?3)",
        params![sec_id, mat_id, page],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES (?1, ?2, ?3, 0, ?4, ?4, ?5, 45)",
        params![chunk_id, mat_id, sec_id, page, chunk_text],
    )
    .unwrap();
    (mat_id, chunk_id)
}

fn write_valid_pdf(path: &Path, marker: &str) -> Vec<u8> {
    let bytes = format!("%PDF-1.4\n% KnowStar Research E2E {marker}\n%%EOF\n").into_bytes();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, &bytes).unwrap();
    bytes
}

// ===========================================================================
// RH-01: Migration 0009, Library/Project CRUD, Search & SSRF-Safe Downloader
// ===========================================================================

#[test]
fn t1_rh_01_1_migration_0009_v8_to_v9_and_library_project_crud() {
    ensure_sqlite_vec();
    let mut v8_conn = Connection::open_in_memory().unwrap();
    v8_conn
        .execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
        .unwrap();
    let pre_migrations = [
        include_str!("../../../../apps/desktop/src-tauri/migrations/0001_init.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0002_m1.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0003_m2.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0004_m3.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0005_m4_tutor.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0006_m5_skills.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0007_community_skills.sql"),
        include_str!("../../../../apps/desktop/src-tauri/migrations/0008_interactive_and_skills.sql"),
    ];
    for (idx, sql) in pre_migrations.iter().enumerate() {
        v8_conn.execute_batch(sql).unwrap();
        v8_conn.pragma_update(None, "user_version", (idx + 1) as i32).unwrap();
    }
    let existing_course = course_create(&v8_conn, "Linear Algebra", None).unwrap();
    assert_eq!(
        v8_conn.query_row("PRAGMA user_version;", [], |r| r.get::<_, i32>(0)).unwrap(),
        8
    );

    // Preserve cost attribution for existing local model usage across upgrades.
    v8_conn.execute_batch(
        "INSERT INTO provider (id, name, kind, base_url, created_at, updated_at)
         VALUES ('local-model', 'Local', 'local', 'http://localhost', 1, 1);
         INSERT INTO llm_usage (id, provider_id, model, prompt_tokens, created_at)
         VALUES ('sample', 'local-model', 'deepseek-r1:8b', 1000000, 1);"
    ).unwrap();
    // Upgrade v8 -> HEAD via canonical run_migrations
    run_migrations(&mut v8_conn).unwrap();
    run_migrations(&mut v8_conn).unwrap(); // idempotent
    v8_conn.execute("DELETE FROM provider WHERE id='local-model'", []).unwrap();
    let kind: String = v8_conn.query_row(
        "SELECT provider_kind FROM llm_usage WHERE id='sample'", [], |r| r.get(0),
    ).unwrap();
    assert_eq!(kind, "local");
    assert_eq!(
        v8_conn.query_row("PRAGMA user_version;", [], |r| r.get::<_, i32>(0)).unwrap(),
        LATEST_SCHEMA_VERSION
    );

    for tbl in [
        "research_project",
        "paper",
        "research_project_paper",
        "paper_citation_edge",
        "paper_note",
        "agent_memories",
        "research_dataset_spec",
        "research_experiment_plan",
        "tutor_write_receipt",
    ] {
        let exists: bool = v8_conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [tbl],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "Expected migrated table {tbl}");
    }

    // Fresh open_memory also starts at HEAD
    let mut mem = open_memory().unwrap();
    assert_eq!(
        mem.query_row("PRAGMA user_version;", [], |r| r.get::<_, i32>(0)).unwrap(),
        LATEST_SCHEMA_VERSION
    );
    for tbl in [
        "agent_memories",
        "research_dataset_spec",
        "research_experiment_plan",
    ] {
        let exists: bool = mem
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [tbl],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists, "Expected migration 0012 table {tbl} in fresh memory DB");
    }

    // __research_library__ course is hidden from explicit & standalone course/material lists
    ensure_research_library_course(&mem).unwrap();
    let (res_mat_id, _) = seed_ready_material_with_chunk(
        &mem,
        RESEARCH_LIBRARY_COURSE_ID,
        "Attention PDF",
        "Scaled dot-product attention",
        2,
    );
    assert!(course_list(&mem, false).unwrap().is_empty());
    assert!(course_list(&mem, true).unwrap().is_empty());
    assert!(material_list(&mem, None, false).unwrap().is_empty());
    assert!(material_list(&mem, None, true).unwrap().is_empty());
    assert_eq!(existing_course.title, "Linear Algebra");

    // Project CRUD + Paper CRUD + Linking + Soft Delete Cascade
    let proj = research_project_upsert(
        &mem,
        ResearchProjectInput {
            id: None,
            title: "Efficient Transformers".to_string(),
            description: Some("Survey & baselines".to_string()),
            field: Some("NLP".to_string()),
            tags: Some(vec!["attention".to_string(), "efficiency".to_string()]),
            status: Some(ResearchProjectStatus::Active),
        },
    )
    .unwrap();
    let proj_updated = research_project_upsert(
        &mem,
        ResearchProjectInput {
            id: Some(proj.id.clone()),
            title: "Efficient Transformers v2".to_string(),
            description: proj.description.clone(),
            field: proj.field.clone(),
            tags: Some(vec!["llm".to_string()]),
            status: Some(ResearchProjectStatus::Completed),
        },
    )
    .unwrap();
    assert_eq!(proj_updated.title, "Efficient Transformers v2");
    assert_eq!(proj_updated.status, ResearchProjectStatus::Completed);
    assert_eq!(research_project_list(&mem).unwrap().len(), 1);

    let p1 = research_paper_create(
        &mem,
        PaperCreateInput {
            project_id: Some(proj.id.clone()),
            role: Some(ProjectPaperRole::Core),
            title: "Attention Is All You Need".to_string(),
            authors: Some(vec!["Ashish Vaswani".to_string()]),
            year: Some(2017),
            doi: Some("https://doi.org/10.5555/3295222.3295349".to_string()),
            arxiv_id: Some("arXiv:1706.03762v7".to_string()),
            tags: Some(vec!["transformer".to_string()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p1.doi.as_deref(), Some("10.5555/3295222.3295349"));
    assert_eq!(p1.arxiv_id.as_deref(), Some("1706.03762"));
    assert_eq!(p1.project_ids, vec![proj.id.clone()]);
    assert_eq!(
        p1.project_roles.get(&proj.id).copied(),
        Some(ProjectPaperRole::Core)
    );
    research_project_add_paper(&mem, &proj.id, &p1.id, Some("baseline")).unwrap();
    assert_eq!(
        research_paper_get(&mem, &p1.id)
            .unwrap()
            .project_roles
            .get(&proj.id)
            .copied(),
        Some(ProjectPaperRole::Baseline)
    );
    research_project_add_paper(&mem, &proj.id, &p1.id, Some("core")).unwrap();

    let linked = research_paper_link_material(&mem, &p1.id, &res_mat_id).unwrap();
    assert_eq!(linked.material_id.as_deref(), Some(res_mat_id.as_str()));
    assert_eq!(
        research_paper_get_by_material(&mem, &res_mat_id)
            .unwrap()
            .unwrap()
            .id,
        p1.id
    );

    let p1_upd = research_paper_update(
        &mem,
        PaperUpdateInput {
            id: p1.id.clone(),
            read_status: Some(PaperReadStatus::Finished),
            rating: Some(5),
            tags: Some(vec!["transformer".to_string(), "core".to_string()]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(p1_upd.read_status, PaperReadStatus::Finished);
    assert_eq!(p1_upd.rating, 5);
    assert_eq!(research_project_get(&mem, &proj.id).unwrap().finished_count, 1);

    // Filter checks
    assert_eq!(
        research_paper_list(
            &mem,
            Some(PaperListFilter {
                project_id: Some(proj.id.clone()),
                read_status: Some(PaperReadStatus::Finished),
                tag: Some("core".to_string()),
                search: Some("vaswani".to_string()),
                has_pdf: Some(true),
                ..Default::default()
            }),
        )
        .unwrap()
        .total,
        1
    );

    // Deleting material clears paper.material_id cleanly
    material_delete(&mut mem, &res_mat_id).unwrap();
    let after_mat_del = research_paper_get(&mem, &p1.id).unwrap();
    assert!(after_mat_del.material_id.is_none());
    assert!(after_mat_del.material_parse_status.is_none());

    // Deleting paper allows re-import with same normalized DOI/arXiv ID (partial unique index)
    research_project_remove_paper(&mem, &proj.id, &p1.id).unwrap();
    research_project_add_paper(&mem, &proj.id, &p1.id, Some("baseline")).unwrap();
    research_paper_delete(&mut mem, &p1.id).unwrap();
    assert_eq!(research_paper_get(&mem, &p1.id).unwrap_err().code, "paper_not_found");

    let reimported = research_paper_create(
        &mem,
        PaperCreateInput {
            title: "Attention Is All You Need".to_string(),
            doi: Some("10.5555/3295222.3295349".to_string()),
            arxiv_id: Some("1706.03762".to_string()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(reimported.id, p1.id);

    research_project_delete(&mut mem, &proj.id).unwrap();
    assert_eq!(
        research_project_get(&mem, &proj.id).unwrap_err().code,
        "research_project_not_found"
    );
    // Paper stays in library after project delete
    assert!(research_paper_get(&mem, &reimported.id).is_ok());

    // S2 API key status & set
    let secrets = MemoryStore::new();
    assert!(!research_s2_key_status(&secrets).unwrap().has_key);
    assert!(research_s2_key_set(&secrets, Some("s2-secret-key".to_string())).unwrap().has_key);
    assert!(!research_s2_key_set(&secrets, None).unwrap().has_key);
}

#[tokio::test]
async fn t1_rh_01_2_multi_source_search_dedup_and_identifier_lookup() {
    let (_dir, state) = setup_research_state();
    research_s2_key_set(state.secrets.as_ref(), Some("s2-key-123".to_string())).unwrap();
    let server = MockServer::start().await;

    let arxiv_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
  <entry>
    <id>http://arxiv.org/abs/1706.03762v7</id>
    <published>2017-06-12T17:57:34Z</published>
    <title>Attention Is All You Need</title>
    <summary>Dominant sequence transduction models based on attention.</summary>
    <author><name>Ashish Vaswani</name></author>
    <link rel="alternate" type="text/html" href="http://arxiv.org/abs/1706.03762v7"/>
    <link title="pdf" type="application/pdf" href="http://arxiv.org/pdf/1706.03762v7"/>
    <arxiv:doi>10.5555/3295222.3295349</arxiv:doi>
  </entry>
</feed>"#;

    let openalex_json = serde_json::json!({
        "results": [{
            "id": "https://openalex.org/W2626778328",
            "title": "Attention Is All You Need",
            "doi": "https://doi.org/10.5555/3295222.3295349",
            "publication_year": 2017,
            "cited_by_count": 98000,
            "referenced_works_count": 40,
            "authorships": [{"author": {"display_name": "Ashish Vaswani"}}],
            "abstract_inverted_index": {"Self": [0], "attention": [1], "replaces": [2], "recurrence.": [3]},
            "open_access": {"is_oa": true, "oa_url": "https://arxiv.org/pdf/1706.03762.pdf"},
            "primary_location": {
                "pdf_url": "https://arxiv.org/pdf/1706.03762.pdf",
                "source": {"display_name": "NeurIPS"}
            }
        }]
    });

    let s2_json = serde_json::json!({
        "data": [{
            "paperId": "204e3073870fae3d05bcbc2f6a8e263d9b72e776",
            "title": "Attention Is All You Need",
            "authors": [{"name": "Ashish Vaswani"}],
            "abstract": "We propose a new simple network architecture, the Transformer.",
            "year": 2017,
            "venue": "NeurIPS",
            "externalIds": {"DOI": "10.5555/3295222.3295349", "ArXiv": "1706.03762"},
            "url": "https://www.semanticscholar.org/paper/204e3073870fae3d05bcbc2f6a8e263d9b72e776",
            "openAccessPdf": {"url": "https://arxiv.org/pdf/1706.03762.pdf"},
            "isOpenAccess": true,
            "citationCount": 95000,
            "referenceCount": 42
        }]
    });

    let crossref_json = serde_json::json!({
        "message": {
            "items": [{
                "DOI": "10.5555/3295222.3295349",
                "title": ["Attention Is All You Need"],
                "author": [{"given": "Ashish", "family": "Vaswani"}],
                "abstract": "<jats:p>Sequence <jats:italic>transduction</jats:italic>.</jats:p>",
                "published-print": {"date-parts": [[2017]]},
                "container-title": ["NeurIPS"],
                "is-referenced-by-count": 50000,
                "reference-count": 35
            }]
        }
    });

    let dblp_json = serde_json::json!({
        "result": {
            "hits": {
                "hit": [{
                    "info": {
                        "authors": { "author": [{ "text": "Ashish Vaswani" }] },
                        "title": "Attention Is All You Need.",
                        "venue": "NeurIPS",
                        "year": "2017",
                        "key": "conf/nips/VaswaniSPUJGKP17",
                        "doi": "10.5555/3295222.3295349",
                        "ee": "https://proceedings.neurips.cc/paper/2017/hash/3f5ee243547dee91fbd053c1c4a845aa-Abstract.html"
                    }
                }]
            }
        }
    });

    Mock::given(method("GET"))
        .and(path("/arxiv"))
        .respond_with(ResponseTemplate::new(200).set_body_string(arxiv_xml))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dblp"))
        .respond_with(ResponseTemplate::new(200).set_body_json(dblp_json))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openalex"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openalex_json))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/s2/paper/search"))
        .and(header("x-api-key", "s2-key-123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(s2_json))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/crossref"))
        .respond_with(ResponseTemplate::new(200).set_body_json(crossref_json))
        .mount(&server)
        .await;

    // Direct DOI & arXiv identifier mocks
    Mock::given(method("GET"))
        .and(path("/crossref/10.5555/3295222.3295349"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "message": {
                "DOI": "10.5555/3295222.3295349",
                "title": ["Attention Is All You Need"],
                "author": [{"given": "Ashish", "family": "Vaswani"}],
                "abstract": "<jats:p>Sequence <jats:italic>transduction</jats:italic>.</jats:p>",
                "published-print": {"date-parts": [[2017]]},
                "container-title": ["NeurIPS"],
                "is-referenced-by-count": 50000,
                "reference-count": 35
            }
        })))
        .mount(&server)
        .await;

    let endpoints = ProviderEndpoints {
        arxiv_base_url: format!("{}/arxiv", server.uri()),
        openalex_base_url: format!("{}/openalex", server.uri()),
        s2_base_url: format!("{}/s2", server.uri()),
        crossref_base_url: format!("{}/crossref", server.uri()),
        max_retry_wait_ms: 5,
    };

    let resp = search_papers_with_endpoints(
        &state,
        PaperSearchInput {
            query: "Attention Is All You Need".to_string(),
            ..Default::default()
        },
        &endpoints,
    )
    .await
    .unwrap();

    assert_eq!(resp.provider_statuses.len(), 5);
    assert!(resp.provider_statuses.iter().all(|s| s.ok));
    assert_eq!(resp.results.len(), 1);
    let r = &resp.results[0];
    assert_eq!(r.sources.len(), 5);
    assert_eq!(r.citation_count, 98_000);
    assert_eq!(r.reference_count, 42);
    assert_eq!(r.arxiv_id.as_deref(), Some("1706.03762"));
    assert_eq!(r.openalex_id.as_deref(), Some("https://openalex.org/W2626778328"));
    assert!(r.in_library_paper_id.is_none());

    // Import by DOI identifier -> strips JATS tags & persists -> subsequent search sees in_library_paper_id
    let imported = import_by_identifier_with_endpoints(
        &state,
        "10.5555/3295222.3295349",
        None,
        Some(false),
        &endpoints,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(imported.doi.as_deref(), Some("10.5555/3295222.3295349"));
    assert_eq!(
        imported.abstract_text.as_deref(),
        Some("Sequence transduction .")
    );

    let resp2 = search_papers_with_endpoints(
        &state,
        PaperSearchInput {
            query: "Attention Is All You Need".to_string(),
            ..Default::default()
        },
        &endpoints,
    )
    .await
    .unwrap();
    assert_eq!(
        resp2.results[0].in_library_paper_id.as_deref(),
        Some(imported.id.as_str())
    );
}

#[tokio::test]
async fn t2_rh_01_1_search_429_partial_degradation_and_filter_sort() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;

    let oa_json = serde_json::json!({
        "results": [
            {
                "id": "https://openalex.org/W1",
                "title": "Old Closed Paper",
                "publication_year": 2015,
                "cited_by_count": 500,
                "open_access": {"is_oa": false},
                "abstract_inverted_index": {"Old": [0], "work": [1]}
            },
            {
                "id": "https://openalex.org/W2",
                "title": "Recent OA Paper",
                "publication_year": 2024,
                "cited_by_count": 42,
                "open_access": {"is_oa": true, "oa_url": "https://example.org/recent.pdf"},
                "primary_location": {"pdf_url": "https://example.org/recent.pdf"},
                "abstract_inverted_index": {"New": [0], "OA": [1], "paper": [2]}
            }
        ]
    });
    Mock::given(method("GET"))
        .and(path("/openalex"))
        .respond_with(ResponseTemplate::new(200).set_body_json(oa_json))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/s2/paper/search"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/crossref"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/arxiv"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"<?xml version="1.0" encoding="UTF-8"?><feed xmlns="http://www.w3.org/2005/Atom"></feed>"#),
        )
        .mount(&server)
        .await;

    let endpoints = ProviderEndpoints {
        arxiv_base_url: format!("{}/arxiv", server.uri()),
        openalex_base_url: format!("{}/openalex", server.uri()),
        s2_base_url: format!("{}/s2", server.uri()),
        crossref_base_url: format!("{}/crossref", server.uri()),
        max_retry_wait_ms: 5,
    };

    // Empty query rejected
    let empty_err = search_papers_with_endpoints(
        &state,
        PaperSearchInput {
            query: "   ".to_string(),
            ..Default::default()
        },
        &endpoints,
    )
    .await
    .unwrap_err();
    assert_eq!(empty_err.code, "invalid_input");

    // Partial degradation + year/OA filters
    let resp = search_papers_with_endpoints(
        &state,
        PaperSearchInput {
            query: "transformers".to_string(),
            year_from: Some(2020),
            year_to: Some(2025),
            open_access_only: Some(true),
            sort_by: Some("year".to_string()),
            ..Default::default()
        },
        &endpoints,
    )
    .await
    .unwrap();

    assert_eq!(resp.results.len(), 1);
    assert_eq!(resp.results[0].title, "Recent OA Paper");
    assert_eq!(
        resp.results[0].abstract_text.as_deref(),
        Some("New OA paper")
    );

    let s2_st = resp
        .provider_statuses
        .iter()
        .find(|s| s.provider == AcademicProviderId::SemanticScholar)
        .unwrap();
    assert!(!s2_st.ok);
    assert_eq!(s2_st.error_code.as_deref(), Some("rate_limited"));

    let cr_st = resp
        .provider_statuses
        .iter()
        .find(|s| s.provider == AcademicProviderId::Crossref)
        .unwrap();
    assert!(!cr_st.ok);
}

#[tokio::test]
async fn t2_rh_01_2_ssrf_url_redirect_size_and_pdf_magic_guards() {
    let (dir, state) = setup_research_state();
    let policy = DownloadPolicy::strict();

    for blocked in [
        "http://example.org/paper.pdf",
        "file:///etc/passwd",
        "https://user:pass@example.org/paper.pdf",
        "https://127.0.0.1/paper.pdf",
        "https://localhost/paper.pdf",
        "https://localhost./paper.pdf",
        "https://sub.localhost/paper.pdf",
        "https://printer.local/paper.pdf",
        "https://metadata.internal/paper.pdf",
        "https://10.0.0.1/paper.pdf",
        "https://172.16.0.1/paper.pdf",
        "https://192.168.1.1/paper.pdf",
        "https://169.254.169.254/latest/meta-data/",
        "https://100.64.0.1/paper.pdf",
        "https://[::1]/paper.pdf",
        "https://[::ffff:127.0.0.1]/paper.pdf",
        "https://[fc00::1]/paper.pdf",
        "https://[fe80::1]/paper.pdf",
    ] {
        let err = validate_and_resolve_url(blocked, policy)
            .await
            .expect_err(&format!("Expected ssrf_blocked for {blocked}"));
        assert_eq!(err.code, "ssrf_blocked", "Got {} for {blocked}", err.code);
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/redirect-loopback"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("Location", "http://127.0.0.1:9999/secret.pdf"),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/not-pdf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"<html>fake</html>"))
        .mount(&server)
        .await;
    let mut big_pdf = b"%PDF-1.4\n".to_vec();
    big_pdf.resize(4096, b'X');
    Mock::given(method("GET"))
        .and(path("/too-large"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(big_pdf))
        .mount(&server)
        .await;
    let valid_pdf_bytes = b"%PDF-1.4\n%Valid OA PDF for Research Hub\n%%EOF\n".to_vec();
    Mock::given(method("GET"))
        .and(path("/valid.pdf"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(valid_pdf_bytes.clone()))
        .mount(&server)
        .await;

    let dl_dir = dir.path().join("research_pdfs");
    let redir_err = download_pdf_with_policy(
        &format!("{}/redirect-loopback", server.uri()),
        &dl_dir,
        DownloadPolicy {
            https_only: false,
            block_private_ips: true,
        },
        |_, _| {},
    )
    .await
    .unwrap_err();
    assert_eq!(redir_err.code, "ssrf_blocked");

    let loop_policy = DownloadPolicy {
        https_only: false,
        block_private_ips: false,
    };
    let magic_err = download_pdf_with_policy(
        &format!("{}/not-pdf", server.uri()),
        &dl_dir,
        loop_policy,
        |_, _| {},
    )
    .await
    .unwrap_err();
    assert_eq!(magic_err.code, "invalid_pdf");

    let size_err = download_pdf_with_policy_and_limit(
        &format!("{}/too-large", server.uri()),
        &dl_dir,
        loop_policy,
        1024,
        |_, _| {},
    )
    .await
    .unwrap_err();
    assert_eq!(size_err.code, "download_too_large");

    let saved_pdf = download_pdf_with_policy(
        &format!("{}/valid.pdf", server.uri()),
        &dl_dir,
        loop_policy,
        |_, _| {},
    )
    .await
    .unwrap();
    verify_pdf_magic_bytes(&saved_pdf).unwrap();

    // Seed cache & ingest into __research_library__
    let paper = {
        let conn = state.db.lock().unwrap();
        seed_material_cache_for_pdf(
            &conn,
            &valid_pdf_bytes,
            "Valid OA PDF",
            "FlashAttention computes exact attention without materializing N^2 matrix.",
        );
        research_paper_create(
            &conn,
            PaperCreateInput {
                title: "FlashAttention".to_string(),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let events = Arc::new(Mutex::new(Vec::<PaperIngestEvent>::new()));
    let ev_sink = Arc::clone(&events);
    let ingested = ingest_local_pdf_into_library(&state, &saved_pdf, &paper.id, Some(false), move |ev| {
        ev_sink.lock().unwrap().push(ev);
    })
    .await
    .unwrap();
    assert!(ingested.material_id.is_some());
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PaperIngestEvent::Ready { .. }))
    );
}

// ===========================================================================
// RH-02: BibTeX / RIS / APA / GB-T 7714, Zotero, Reading Skills & Notes
// ===========================================================================

#[tokio::test]
async fn t1_rh_02_1_bibtex_ris_apa_gbt7714_parse_and_export() {
    let (_dir, state) = setup_research_state();
    let bib = r#"
@inproceedings{vaswani2017attention,
  title = {Attention Is {All} You Need},
  author = {Vaswani, Ashish and Shazeer, Noam and Parmar, Niki},
  booktitle = {Advances in Neural Information Processing Systems},
  year = {2017},
  doi = {10.5555/3295222.3295349},
  eprint = {1706.03762},
  keywords = {transformer, attention},
  abstract = {The dominant sequence transduction models.}
}
@article{zhang2024cjk,
  title = {大模型高效推理综述},
  author = {张三 and 李四},
  journal = {计算机学报},
  year = {2024},
  doi = {10.11897/SP.J.1016.2024.00001}
}
"#;
    let ris = "\
TY  - JOUR
TI  - Deep Residual Learning for Image Recognition
AU  - He, Kaiming
AU  - Zhang, Xiangyu
AU  - Ren, Shaoqing
AU  - Sun, Jian
PY  - 2016
JO  - CVPR
DO  - 10.1109/CVPR.2016.90
KW  - resnet
ER  -
";

    let parsed_bib = parse_bibliography(bib, Some("bibtex")).unwrap();
    assert_eq!(parsed_bib.len(), 2);
    assert_eq!(parsed_bib[0].authors.len(), 3);
    assert_eq!(parsed_bib[0].arxiv_id.as_deref(), Some("1706.03762"));

    let res_bib = research_paper_import_bib(
        &state,
        BibImportInput {
            content: bib.to_string(),
            format_hint: Some("auto".to_string()),
            project_id: None,
            import_attached_pdfs: Some(false),
            base_dir: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(res_bib.imported_count, 2);

    let res_ris = research_paper_import_bib(
        &state,
        BibImportInput {
            content: ris.to_string(),
            format_hint: Some("ris".to_string()),
            project_id: None,
            import_attached_pdfs: Some(false),
            base_dir: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(res_ris.imported_count, 1);

    let all_ids: Vec<String> = res_bib
        .papers
        .iter()
        .chain(res_ris.papers.iter())
        .map(|p| p.id.clone())
        .collect();

    let conn = state.db.lock().unwrap();
    let bib_out = research_citations_export(
        &conn,
        CitationExportInput {
            paper_ids: all_ids.clone(),
            format: CitationExportFormat::Bibtex,
            output_path: None,
            include_notes: None,
        },
    )
    .unwrap();
    assert_eq!(bib_out.count, 3);
    assert!(bib_out.content.contains("@article{vaswani2017attention"));

    let ris_out = research_citations_export(
        &conn,
        CitationExportInput {
            paper_ids: all_ids.clone(),
            format: CitationExportFormat::Ris,
            output_path: None,
            include_notes: None,
        },
    )
    .unwrap();
    assert!(ris_out.content.contains("TY  - JOUR"));
    assert!(ris_out.content.contains("ER  -"));

    let apa_out = research_citations_export(
        &conn,
        CitationExportInput {
            paper_ids: all_ids.clone(),
            format: CitationExportFormat::Apa,
            output_path: None,
            include_notes: None,
        },
    )
    .unwrap();
    assert!(apa_out.content.contains("Vaswani, A."));
    assert!(apa_out.content.contains("(2017)"));

    let gbt_out = research_citations_export(
        &conn,
        CitationExportInput {
            paper_ids: all_ids,
            format: CitationExportFormat::Gbt7714,
            output_path: None,
            include_notes: None,
        },
    )
    .unwrap();
    assert!(gbt_out.content.contains("[J/OL]"));
    assert!(gbt_out.content.contains("et al.") || gbt_out.content.contains("张三"));
}

#[tokio::test]
async fn t1_rh_02_2_zotero_mode_a_bib_and_mode_b_sqlite_snapshot_under_lock() {
    let (dir, state) = setup_research_state();

    // Mode A: .bib with Better BibTeX `file = {...}` relative to baseDir
    let bib_dir = dir.path().join("bib_bundle");
    let pdf_a = bib_dir.join("pdfs").join("paper_a.pdf");
    let pdf_a_bytes = write_valid_pdf(&pdf_a, "ModeA");
    {
        let conn = state.db.lock().unwrap();
        seed_material_cache_for_pdf(&conn, &pdf_a_bytes, "Mode A Paper", "Mode A text");
    }
    let bib_content = r#"
@article{smith2024modea,
  title = {Mode A BetterBibTeX Paper},
  author = {Smith, Alice},
  year = {2024},
  doi = {10.1000/modea},
  file = {:pdfs/paper_a.pdf:PDF}
}
"#;
    let mode_a_res = research_paper_import_bib(
        &state,
        BibImportInput {
            content: bib_content.to_string(),
            format_hint: Some("bibtex".to_string()),
            project_id: None,
            import_attached_pdfs: Some(true),
            base_dir: Some(bib_dir.to_string_lossy().to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(mode_a_res.imported_count, 1);
    assert_eq!(mode_a_res.pdf_imported_count, 1);
    assert!(mode_a_res.papers[0].material_id.is_some());

    // Mode B: synthetic zotero.sqlite + storage/<key>/paper.pdf under concurrent write lock
    let zdir = dir.path().join("zotero_data");
    std::fs::create_dir_all(&zdir).unwrap();
    let pdf_b = zdir.join("storage").join("ATTZ1").join("zotero_paper.pdf");
    let pdf_b_bytes = write_valid_pdf(&pdf_b, "ModeB");
    {
        let conn = state.db.lock().unwrap();
        seed_material_cache_for_pdf(&conn, &pdf_b_bytes, "Mode B Zotero", "Mode B Zotero text");
    }

    let zdb_path = zdir.join("zotero.sqlite");
    let mut lock_conn = Connection::open(&zdb_path).unwrap();
    lock_conn
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
             CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
             CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
             CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
             CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
             CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
             CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
             CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
             CREATE TABLE collections (collectionID INTEGER PRIMARY KEY, collectionName TEXT);
             CREATE TABLE collectionItems (collectionID INTEGER, itemID INTEGER);
             CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

             INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment');
             INSERT INTO items VALUES (1, 1, 'PAPER1'), (2, 2, 'ATTZ1'), (3, 1, 'OTHER2');
             INSERT INTO fields VALUES (1, 'title'), (2, 'date'), (3, 'DOI'), (4, 'publicationTitle');
             INSERT INTO itemDataValues VALUES
                (1, 'Zotero Snapshot Paper'),
                (2, '2025-01-15'),
                (3, '10.1000/zotero2025'),
                (4, 'ICLR'),
                (5, 'Filtered Out Paper');
             INSERT INTO itemData VALUES
                (1, 1, 1), (1, 2, 2), (1, 3, 3), (1, 4, 4),
                (3, 1, 5);
             INSERT INTO creators VALUES (1, 'Grace', 'Hopper');
             INSERT INTO itemCreators VALUES (1, 1, 0);
             INSERT INTO collections VALUES (10, 'AI Systems');
             INSERT INTO collectionItems VALUES (10, 1);
             INSERT INTO itemAttachments VALUES (2, 1, 'application/pdf', 'storage:zotero_paper.pdf');",
        )
        .unwrap();

    // Hold an active write lock on source zotero.sqlite while scanning
    let tx = lock_conn.transaction().unwrap();
    tx.execute("INSERT INTO itemDataValues VALUES (99, 'Uncommitted Lock Row')", [])
        .unwrap();

    let z_res = research_zotero_scan_import(
        &state,
        ZoteroScanInput {
            zotero_dir: zdir.to_string_lossy().to_string(),
            project_id: None,
            import_pdfs: Some(true),
            collection_name: Some("AI Systems".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    drop(tx);

    assert_eq!(z_res.imported_count, 1);
    assert_eq!(z_res.pdf_imported_count, 1);
    assert_eq!(z_res.papers[0].title, "Zotero Snapshot Paper");
    assert_eq!(z_res.papers[0].authors, vec!["Grace Hopper"]);
    assert!(z_res.papers[0].material_id.is_some());
}

#[tokio::test]
async fn t2_rh_02_1_zotero_and_bib_path_traversal_unc_and_malformed_guards() {
    let (dir, state) = setup_research_state();

    // Empty / invalid bibliography -> bibtex_parse_failed
    let empty_err = research_paper_import_bib(
        &state,
        BibImportInput {
            content: "   ".to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(empty_err.code, "bibtex_parse_failed");

    // Traversal, UNC, drive-relative, missing baseDir, non-PDF magic bytes -> skipped with warnings
    let base = dir.path().join("safe_base");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(dir.path().join("outside.pdf"), b"%PDF-1.4\n").unwrap();
    std::fs::write(base.join("fake.pdf"), b"NOT_A_PDF").unwrap();

    let evil_bib = r#"
@article{evil1, title = {UNC Guard}, year = {2024}, file = {\\evilserver\share\x.pdf} }
@article{evil2, title = {Slash UNC Guard}, year = {2024}, file = {//evilserver/share/x.pdf} }
@article{evil3, title = {Drive Relative Guard}, year = {2024}, file = {C:relative.pdf} }
@article{evil4, title = {Traversal Guard}, year = {2024}, file = {../outside.pdf} }
@article{evil5, title = {Fake PDF Guard}, year = {2024}, file = {fake.pdf} }
"#;
    let guard_res = research_paper_import_bib(
        &state,
        BibImportInput {
            content: evil_bib.to_string(),
            format_hint: Some("bibtex".to_string()),
            project_id: None,
            import_attached_pdfs: Some(true),
            base_dir: Some(base.to_string_lossy().to_string()),
        },
    )
    .await
    .unwrap();
    assert_eq!(guard_res.pdf_imported_count, 0);
    assert!(guard_res.warnings.len() >= 5);

    // Relative path without baseDir rejected
    let no_base_res = research_paper_import_bib(
        &state,
        BibImportInput {
            content: r#"@article{rel1, title = {No BaseDir}, year = {2024}, file = {sub/a.pdf}}"#
                .to_string(),
            format_hint: Some("bibtex".to_string()),
            project_id: None,
            import_attached_pdfs: Some(true),
            base_dir: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(no_base_res.pdf_imported_count, 0);
    assert!(!no_base_res.warnings.is_empty());

    // Missing zoteroDir -> zotero_import_failed
    let z_err = research_zotero_scan_import(
        &state,
        ZoteroScanInput {
            zotero_dir: dir.path().join("does_not_exist").to_string_lossy().to_string(),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(z_err.code, "zotero_import_failed");
}

#[tokio::test]
async fn t1_rh_02_3_research_reading_skills_notes_and_tldr_persistence() {
    let (dir, state) = setup_research_state();
    let server = MockServer::start().await;
    configure_mock_main_llm(&state, &server.uri());

    // Verify all 8 research skills seeded, enabled, and protected against mutation
    {
        let conn = state.db.lock().unwrap();
        let all = skill_list(&conn).unwrap();
        let research_skills: Vec<_> = all.iter().filter(|s| s.source == "research").collect();
        assert_eq!(research_skills.len(), 8);
        assert!(research_skills.iter().all(|s| s.enabled));

        assert_eq!(
            skill_delete_custom(&conn, "ks.research.quick-card")
                .unwrap_err()
                .code,
            "skill_invalid"
        );
        assert_eq!(
            skill_save_custom(
                &conn,
                SaveCustomSkillInput {
                    slug: Some("ks.research.quick-card".to_string()),
                    id: Some("ks.research.quick-card".to_string()),
                    version: None,
                    stage: Some("research".to_string()),
                    scope: Some(vec!["paper".to_string()]),
                    name: Some(HashMap::from([("en-US".to_string(), "hack".to_string())])),
                    description: None,
                    detail_enabled: None,
                    output_type: None,
                    definition_yaml: None,
                    prompt_templates: HashMap::new(),
                    enabled: None,
                    skill_md: None,
                },
            )
            .unwrap_err()
            .code,
            "skill_invalid"
        );
        let synthesized = skill_import_md(
            &conn,
            "---\nname: ks.research.quick-card\ndescription: override\n---\nBody",
            None,
        )
        .unwrap();
        assert!(synthesized.id.starts_with("custom."));
        let remapped = skill_import_md(
            &conn,
            "---\nname: ks.research.quick-card\ndescription: override2\n---\nBody2",
            Some("ks.research.quick-card"),
        )
        .unwrap();
        assert!(remapped.id.starts_with("custom."));
        let orig = skill_get(&conn, "ks.research.quick-card").unwrap();
        assert_eq!(orig.source, "research");
    }

    let (paper_id, mat_id, chunk_id) = {
        let conn = state.db.lock().unwrap();
        ensure_research_library_course(&conn).unwrap();
        let (mat_id, chunk_id) = seed_ready_material_with_chunk(
            &conn,
            RESEARCH_LIBRARY_COURSE_ID,
            "LoRA Paper",
            "LoRA freezes pretrained weights and injects trainable rank decomposition matrices.",
            3,
        );
        let paper = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "LoRA: Low-Rank Adaptation".to_string(),
                authors: Some(vec!["Edward Hu".to_string()]),
                year: Some(2022),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &paper.id, &mat_id).unwrap();
        (paper.id, mat_id, chunk_id)
    };

    let tldr_reply = format!(
        "## Research Question\nCan low-rank updates adapt LLMs efficiently?\n\n```json\n{}\n```",
        serde_json::json!({
            "researchQuestion": "Can low-rank updates match full fine-tuning?",
            "coreHypothesis": "Weight updates during adaptation have low intrinsic rank.",
            "methodology": "Freeze W0 and learn BA where r << min(d, k).",
            "datasetsAndBaselines": ["GLUE", "WikiSQL"],
            "keyFindings": ["Matches full FT with 10000x fewer trainable parameters"],
            "novelty": ["Zero inference latency after merging BA into W0"],
            "limitations": ["Rank choice sensitivity across tasks"],
            "codeAndDataLinks": ["https://github.com/microsoft/LoRA"],
            "generatedAt": 1733450000000_i64
        })
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&tldr_reply)))
        .mount(&server)
        .await;

    let tv = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.quick-card".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv.status, TaskStatus::Completed);
    let art_id = tv.artifact_id.unwrap();

    // Verify tldr_json persisted & research_artifacts_list returns artifact
    {
        let conn = state.db.lock().unwrap();
        let art = artifact_get(&conn, &art_id).unwrap();
        assert_eq!(art.summary.stage, "research");
        let list = research_artifacts_list(&conn, None, Some(&paper_id)).unwrap();
        assert_eq!(list.len(), 1);
        let p = research_paper_get(&conn, &paper_id).unwrap();
        let card: PaperTldrCard = serde_json::from_str(p.tldr_json.as_deref().unwrap()).unwrap();
        assert_eq!(
            card.research_question,
            "Can low-rank updates match full fine-tuning?"
        );
        assert_eq!(card.novelty.len(), 1);
    }

    // Run three-pass and bilingual-digest
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
            "## Pass 1\nLow-rank adaptation [[cite:{chunk_id}|p.3]].\n\n```mermaid\ngraph TD\nA-->B\n```"
        ))))
        .mount(&server)
        .await;

    let tv3 = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.three-pass".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv3.status, TaskStatus::Completed);

    let tv_bi = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.bilingual-digest".to_string(),
            scope_kind: "material".to_string(),
            scope_id: mat_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("zh-CN".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::Value::Null,
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_bi.status, TaskStatus::Completed);

    // Paper Notes CRUD + Filter + Export .md
    let conn = state.db.lock().unwrap();
    let n1 = research_note_upsert(
        &conn,
        PaperNoteUpsertInput {
            id: None,
            paper_id: paper_id.clone(),
            page_number: Some(3),
            quote_text: Some("rank decomposition matrices".to_string()),
            content_md: "Zero inference latency after merging.".to_string(),
            note_kind: Some(PaperNoteKind::Method),
        },
    )
    .unwrap();
    let n2 = research_note_upsert(
        &conn,
        PaperNoteUpsertInput {
            id: None,
            paper_id: paper_id.clone(),
            page_number: Some(5),
            quote_text: None,
            content_md: "How does rank r scale with model depth?".to_string(),
            note_kind: Some(PaperNoteKind::Question),
        },
    )
    .unwrap();
    assert_eq!(research_note_list(&conn, &paper_id, None).unwrap().len(), 2);
    assert_eq!(
        research_note_list(&conn, &paper_id, Some("method")).unwrap().len(),
        1
    );

    let notes_md_path = dir.path().join("notes.md");
    let exp = research_note_export_md(&conn, &paper_id, &notes_md_path.to_string_lossy()).unwrap();
    assert!(exp.bytes_written > 0);
    let md_txt = std::fs::read_to_string(&notes_md_path).unwrap();
    assert!(md_txt.contains("# LoRA: Low-Rank Adaptation — Research Notes"));
    assert!(md_txt.contains("## p.3 [method]"));
    assert!(md_txt.contains("> rank decomposition matrices"));

    research_note_delete(&conn, &n2.id).unwrap();
    assert_eq!(research_note_list(&conn, &paper_id, None).unwrap().len(), 1);
    assert_eq!(research_note_list(&conn, &paper_id, None).unwrap()[0].id, n1.id);
}

// ===========================================================================
// RH-03: Compare Matrix, Literature Review, Metadata-Only, RAG & Community
// ===========================================================================

#[tokio::test]
async fn t1_rh_03_1_compare_matrix_csv_literature_review_and_community_skills() {
    let (dir, state) = setup_research_state();
    let server = MockServer::start().await;
    configure_mock_main_llm(&state, &server.uri());

    // Verify 12 community skills including 2 new MIT research skills
    let (proj_id, p1_id, p2_id, p3_id, m1_id, m2_id, m_other_id) = {
        let conn = state.db.lock().unwrap();
        let all = skill_list(&conn).unwrap();
        let comm: Vec<_> = all.iter().filter(|s| s.source == "community").collect();
        assert_eq!(comm.len(), 12);
        assert!(comm.iter().all(|s| !s.enabled && s.attribution.is_some()));
        assert!(skill_get(&conn, "community.literature-review").is_ok());
        assert!(skill_get(&conn, "community.research-paper-writing").is_ok());
        skill_toggle(&conn, "community.literature-review", true).unwrap();

        ensure_research_library_course(&conn).unwrap();
        let other_course = course_create(&conn, "Biology 101", None).unwrap();
        let (m_other, _) = seed_ready_material_with_chunk(
            &conn,
            &other_course.id,
            "Cell Mitosis",
            "Self-attention protein folding distractor in biology course",
            1,
        );
        let (m1, _) = seed_ready_material_with_chunk(
            &conn,
            RESEARCH_LIBRARY_COURSE_ID,
            "Transformer",
            "Multi-head self-attention achieves 28.4 BLEU on WMT14",
            2,
        );
        let (m2, _) = seed_ready_material_with_chunk(
            &conn,
            RESEARCH_LIBRARY_COURSE_ID,
            "RoFormer",
            "Rotary position embeddings inject relative position into attention",
            4,
        );

        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Attention Architectures".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p1 = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                abstract_text: Some("Original Transformer architecture.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &p1.id, &m1).unwrap();

        let p2 = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "RoFormer: Enhanced Transformer".to_string(),
                authors: Some(vec!["Jianlin Su".to_string()]),
                year: Some(2021),
                abstract_text: Some("Rotary position embedding.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &p2.id, &m2).unwrap();

        // Metadata-only 3rd paper (no PDF)
        let p3 = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "ALiBi Linear Biases".to_string(),
                authors: Some(vec!["Ofir Press".to_string()]),
                year: Some(2022),
                abstract_text: Some("Train short, test long with linear attention biases.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        (proj.id, p1.id, p2.id, p3.id, m1, m2, m_other)
    };

    // Verify rag_search_materials isolates strictly to project materials
    let hits = rag_search_materials(
        &state,
        "attention".to_string(),
        None,
        None,
        None,
        Some(vec![m1_id.clone(), m2_id.clone()]),
        Some(10),
    )
    .await
    .unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.material_id != m_other_id));

    let empty_hits = rag_search_materials(
        &state,
        "attention".to_string(),
        None,
        None,
        None,
        Some(Vec::new()),
        Some(10),
    )
    .await
    .unwrap();
    assert!(empty_hits.is_empty());

    // Run compare-matrix across 3 papers (2 PDF + 1 metadata-only)
    let matrix_md = "| Paper | Method | Year |\n|---|---|---|\n| Attention (2017) | Self-Attention, \"Multi-head\" | 2017 |\n| RoFormer (2021) | RoPE | 2021 |\n| ALiBi (2022) | Linear Bias | 2022 |\n";
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(matrix_md)))
        .mount(&server)
        .await;

    let tv_mat = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.compare-matrix".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj_id.clone(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperIds": [p1_id, p2_id, p3_id] }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_mat.status, TaskStatus::Completed);
    let csv_path = dir.path().join("matrix.csv");
    {
        let conn = state.db.lock().unwrap();
        let res = research_compare_matrix_export_csv(
            &conn,
            tv_mat.artifact_id.as_deref().unwrap(),
            &csv_path.to_string_lossy(),
        )
        .unwrap();
        assert!(res.bytes_written > 0);
        let csv_txt = std::fs::read_to_string(&csv_path).unwrap();
        assert!(csv_txt.starts_with('\u{FEFF}'));
        assert!(csv_txt.contains("\"Self-Attention, \"\"Multi-head\"\"\""));
    }

    // Run literature-review with community.literature-review addon
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(
            "# Literature Review\n\nPositional encoding evolved from absolute [Vaswani, 2017] to RoPE [Su, 2021].",
        )))
        .mount(&server)
        .await;

    let tv_lit = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.literature-review".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({
            "paperIds": [p1_id, p2_id, p3_id],
            "citationStyle": "gbt7714",
            "addonSkillIds": ["community.literature-review"]
        }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_lit.status, TaskStatus::Completed);
    let reqs = server.received_requests().await.unwrap();
    assert!(
        reqs.len() >= 4,
        "Expected Map-Reduce literature-review to issue >= 4 LLM requests (3 map + >=1 reduce), got {}",
        reqs.len()
    );
    let all_bodies = reqs
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all_bodies.contains("community.literature-review"));
    assert!(all_bodies.contains("ALiBi Linear Biases"));
}

#[tokio::test]
async fn t2_rh_03_1_compare_matrix_paper_count_and_metadata_only_tutor_isolation() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;
    configure_mock_main_llm(&state, &server.uri());

    let (proj_id, meta_paper_id, distractor_text) = {
        let conn = state.db.lock().unwrap();
        let other = course_create(&conn, "Unrelated Course", None).unwrap();
        let distractor = "SECRET_UNRELATED_QUANTUM_DISTRACTOR_TOKEN";
        seed_ready_material_with_chunk(&conn, &other.id, "Distractor", distractor, 1);

        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Metadata Only Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_meta = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Metadata Only Paper".to_string(),
                authors: Some(vec!["Ada Lovelace".to_string()]),
                year: Some(2024),
                abstract_text: Some("Studies metadata-only execution cleanly.".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        (proj.id, p_meta.id, distractor)
    };

    // < 2 papers rejected for compare-matrix
    let err_one = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.compare-matrix".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperIds": [meta_paper_id] }),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(err_one.code, "invalid_input");

    // > 50 papers rejected for compare-matrix (Wave 3 limit is 50)
    let fifty_one: Vec<String> = {
        let conn = state.db.lock().unwrap();
        (0..51)
            .map(|i| {
                research_paper_create(
                    &conn,
                    PaperCreateInput {
                        project_id: Some(proj_id.clone()),
                        title: format!("Extra Paper {i}"),
                        ..Default::default()
                    },
                )
                .unwrap()
                .id
            })
            .collect()
    };
    let err_51 = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.compare-matrix".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperIds": fifty_one }),
        noop_emitter(),
    )
    .await
    .unwrap_err();
    assert_eq!(err_51.code, "invalid_input");

    // Metadata-only paper succeeds with quick-card (`allow_empty_materials`)
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(
            "## Research Question\nMetadata-only question\n\n## Methodology\nAbstract-only analysis",
        )))
        .mount(&server)
        .await;
    let tv_meta = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.quick-card".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: meta_paper_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": meta_paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_meta.status, TaskStatus::Completed);

    // Tutor scope_type="paper" & "research_project" must NOT leak unrelated course chunks
    server.reset().await;
    let sse = "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Grounded.\"},\"finish_reason\":null}]}\n\ndata: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;

    for (scope_t, scope_id) in [("paper", meta_paper_id.clone()), ("research_project", proj_id)] {
        let sess = {
            let conn = state.db.lock().unwrap();
            tutor_session_create(
                &conn,
                CreateTutorSessionInput {
                    scope_type: Some(scope_t.to_string()),
                    scope_id: Some(scope_id),
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let done = Arc::new(tokio::sync::Notify::new());
        let done_c = Arc::clone(&done);
        tutor_send_with_emitter(
            Arc::clone(&state),
            TutorSendInput {
                session_id: sess.id,
                content: distractor_text.to_string(),
                out_lang: Some("en-US".to_string()),
                ..Default::default()
            },
            Arc::new(move |ev| {
                if matches!(ev, TutorStreamEvent::Done(_) | TutorStreamEvent::Error(_)) {
                    done_c.notify_one();
                }
            }),
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), done.notified())
            .await
            .unwrap();
    }

    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 2);
    let body_paper = String::from_utf8_lossy(&reqs[0].body);
    assert!(body_paper.contains("[Paper Metadata]"));
    assert!(!body_paper.contains("Distractor"));

    let body_proj = String::from_utf8_lossy(&reqs[1].body);
    assert!(body_proj.contains("[Research Project Papers]"));
    assert!(!body_proj.contains("Distractor"));
}

// ===========================================================================
// RH-04: Peer Review, Repro Checklist & Idea Spark
// ===========================================================================

#[tokio::test]
async fn t1_rh_04_1_peer_review_repro_checklist_persistence_and_idea_spark() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;
    configure_mock_main_llm(&state, &server.uri());

    let (proj_id, paper_id, chunk_id) = {
        let conn = state.db.lock().unwrap();
        skill_toggle(&conn, "community.brainstorming", true).unwrap();
        skill_toggle(&conn, "community.scientific-critical-thinking", true).unwrap();
        ensure_research_library_course(&conn).unwrap();
        let (mat_id, chunk_id) = seed_ready_material_with_chunk(
            &conn,
            RESEARCH_LIBRARY_COURSE_ID,
            "Repro Paper",
            "Trained with lr=3e-4, batch_size=64 on 8xA100 GPUs across 3 seeds.",
            6,
        );
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "R4 Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let paper = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Reproducible Training Study".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &paper.id, &mat_id).unwrap();
        (proj.id, paper.id, chunk_id)
    };

    // 1. Peer Review + Rebuttal Tutor session
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&format!(
            "## Summary\nSolid ablation [[cite:{chunk_id}|p.6]].\n## Weaknesses\nMissing wall-clock comparison."
        ))))
        .mount(&server)
        .await;
    let tv_rev = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.peer-review".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_rev.status, TaskStatus::Completed);
    {
        let conn = state.db.lock().unwrap();
        let rebuttal_sess = tutor_session_create(
            &conn,
            CreateTutorSessionInput {
                scope_type: Some("paper".to_string()),
                scope_id: Some(paper_id.clone()),
                artifact_id: tv_rev.artifact_id.clone(),
                title: Some("Rebuttal Simulation".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(rebuttal_sess.scope_type, "paper");
    }

    // 2. Repro Checklist deterministic JSON persistence & interactive toggle
    server.reset().await;
    let checklist_reply = format!(
        "## Reproducibility Audit\n\n```json\n{}\n```",
        serde_json::json!([
            {
                "id": "hp-1",
                "category": "Hyperparameters",
                "item": "Learning rate 3e-4 and batch size 64 documented",
                "status": "present",
                "checked": true,
                "evidenceCitation": format!("[[cite:{chunk_id}|p.6]]")
            },
            {
                "id": "code-1",
                "category": "Code & Repo",
                "item": "Public training script URL",
                "status": "missing",
                "checked": false,
                "evidenceCitation": null
            }
        ])
    );
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(&checklist_reply)))
        .mount(&server)
        .await;
    let tv_repro = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.repro-checklist".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("standard".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_repro.status, TaskStatus::Completed);
    {
        let conn = state.db.lock().unwrap();
        let p = research_paper_get(&conn, &paper_id).unwrap();
        let mut items: Vec<ReproChecklistItem> =
            serde_json::from_str(p.repro_checklist_json.as_deref().unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].checked);
        assert!(!items[1].checked);
        items[1].checked = true;
        let updated = research_paper_update(
            &conn,
            PaperUpdateInput {
                id: paper_id.clone(),
                repro_checklist_json: Some(serde_json::to_string(&items).unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let parsed_back: Vec<ReproChecklistItem> =
            serde_json::from_str(updated.repro_checklist_json.as_deref().unwrap()).unwrap();
        assert!(parsed_back.iter().all(|i| i.checked));
    }

    // 3. Idea Spark with community addons
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(
            "## Idea 1: Adaptive Rank Scheduling\nHypothesis: Dynamic rank cuts FLOPs by 30%.",
        )))
        .mount(&server)
        .await;
    let tv_idea = run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.idea-spark".to_string(),
            scope_kind: "research_project".to_string(),
            scope_id: proj_id,
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({
            "paperIds": [paper_id],
            "addonSkillIds": ["community.brainstorming", "community.scientific-critical-thinking"]
        }),
        noop_emitter(),
    )
    .await
    .unwrap();
    assert_eq!(tv_idea.status, TaskStatus::Completed);
    let reqs = server.received_requests().await.unwrap();
    let body_str = String::from_utf8_lossy(&reqs[0].body);
    assert!(body_str.contains("community.brainstorming"));
    assert!(body_str.contains("community.scientific-critical-thinking"));
}

#[tokio::test]
async fn t2_rh_04_1_repro_checklist_markdown_fallback_and_quick_card_fallback() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;
    configure_mock_main_llm(&state, &server.uri());

    let paper_id = {
        let conn = state.db.lock().unwrap();
        research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Fallback Test Paper".to_string(),
                abstract_text: Some("Testing Markdown fallback parsing.".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    };

    // Repro checklist without fenced JSON -> fallback extracts `- [x]` / `- [ ]` lines
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(
            "## Hyperparameters\n- [x] Batch size 32 reported\n- [ ] Random seed omitted\n",
        )))
        .mount(&server)
        .await;
    run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.repro-checklist".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();

    {
        let conn = state.db.lock().unwrap();
        let p = research_paper_get(&conn, &paper_id).unwrap();
        let items: Vec<ReproChecklistItem> =
            serde_json::from_str(p.repro_checklist_json.as_deref().unwrap()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[0].checked);
        assert!(!items[1].checked);
    }

    // Quick card without fenced JSON -> fallback extracts Markdown headings
    server.reset().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(openai_chat_json(
            "## Research Question\nDoes fallback work?\n\n## Key Findings\n- Heading parser works reliably.\n",
        )))
        .mount(&server)
        .await;
    run_skill_task_to_completion_with_params(
        Arc::clone(&state),
        RunSkillRequest {
            skill_id: "ks.research.quick-card".to_string(),
            scope_kind: "paper".to_string(),
            scope_id: paper_id.clone(),
            section_ids: None,
            detail: Some("brief".to_string()),
            out_lang: Some("en-US".to_string()),
            custom_prompt: None,
            title: None,
        },
        serde_json::json!({ "paperId": paper_id }),
        noop_emitter(),
    )
    .await
    .unwrap();

    let conn = state.db.lock().unwrap();
    let p = research_paper_get(&conn, &paper_id).unwrap();
    let card: PaperTldrCard = serde_json::from_str(p.tldr_json.as_deref().unwrap()).unwrap();
    assert_eq!(card.research_question, "Does fallback work?");
    assert_eq!(card.key_findings, vec!["Heading parser works reliably."]);
}

// ===========================================================================
// RH-05: Citation Graph ID Resolution, 24h Cache & Offline Mode
// ===========================================================================

#[tokio::test]
async fn t1_rh_05_1_citation_graph_id_resolution_local_matching_and_4_statuses() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;

    let (proj_id, seed_id, local_pdf_id, local_meta_id) = {
        let conn = state.db.lock().unwrap();
        ensure_research_library_course(&conn).unwrap();
        let (mat_id, _) = seed_ready_material_with_chunk(
            &conn,
            RESEARCH_LIBRARY_COURSE_ID,
            "Local PDF Reference",
            "Transformer baseline paper content",
            1,
        );
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Citation Graph Project".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let seed = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Seed Finished Paper".to_string(),
                doi: Some("10.5555/seed-paper".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_update(
            &conn,
            PaperUpdateInput {
                id: seed.id.clone(),
                read_status: Some(PaperReadStatus::Finished),
                ..Default::default()
            },
        )
        .unwrap();

        let local_pdf = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Local PDF Reference".to_string(),
                doi: Some("10.1000/local-pdf".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        research_paper_link_material(&conn, &local_pdf.id, &mat_id).unwrap();

        let local_meta = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Local Metadata Citer".to_string(),
                arxiv_id: Some("2305.12345".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        (proj.id, seed.id, local_pdf.id, local_meta.id)
    };

    // Expect ID resolution + references + citations called ONCE (24h cache skips 2nd fetch)
    Mock::given(method("GET"))
        .and(path("/s2/paper/DOI:10.5555/seed-paper"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "paperId": "s2_seed_resolved"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openalex/https://doi.org/10.5555/seed-paper"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "https://openalex.org/W99999"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/s2/paper/s2_seed_resolved/references"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "citedPaper": {
                        "paperId": "s2_local_pdf",
                        "title": "Local PDF Reference",
                        "year": 2020,
                        "authors": [{"name": "Bob"}],
                        "externalIds": {"DOI": "10.1000/local-pdf"},
                        "citationCount": 200
                    }
                },
                {
                    "citedPaper": {
                        "paperId": "s2_ext_rec",
                        "title": "External Recommended Foundation",
                        "year": 2018,
                        "authors": [{"name": "Carol"}],
                        "externalIds": {"DOI": "10.1000/external-rec"},
                        "openAccessPdf": {"url": "https://arxiv.org/pdf/1801.00001.pdf"},
                        "citationCount": 1500
                    }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/s2/paper/s2_seed_resolved/citations"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {
                    "citingPaper": {
                        "paperId": "s2_local_meta",
                        "title": "Local Metadata Citer",
                        "year": 2023,
                        "authors": [{"name": "Dave"}],
                        "externalIds": {"ArXiv": "2305.12345"},
                        "citationCount": 15
                    }
                }
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let endpoints = ProviderEndpoints {
        arxiv_base_url: format!("{}/arxiv", server.uri()),
        openalex_base_url: format!("{}/openalex", server.uri()),
        s2_base_url: format!("{}/s2", server.uri()),
        crossref_base_url: format!("{}/crossref", server.uri()),
        max_retry_wait_ms: 5,
    };

    let graph1 = fetch_citation_graph_with_endpoints(
        &state,
        CitationGraphFetchInput {
            paper_id: None,
            project_id: Some(proj_id.clone()),
            force_refresh: Some(false),
        },
        &endpoints,
    )
    .await
    .unwrap();
    assert_eq!(graph1.nodes.len(), 4);
    assert_eq!(graph1.edges.len(), 3);
    assert!(graph1.cached_at.is_some());

    // Verify all 4 statuses & local paper_id matching
    let statuses: HashMap<String, String> = graph1
        .nodes
        .iter()
        .map(|n| (n.title.clone(), n.status.clone()))
        .collect();
    assert_eq!(statuses.get("Seed Finished Paper").map(String::as_str), Some("finished"));
    assert_eq!(statuses.get("Local PDF Reference").map(String::as_str), Some("in_library_pdf"));
    assert_eq!(statuses.get("Local Metadata Citer").map(String::as_str), Some("metadata_only"));
    assert_eq!(
        statuses
            .get("External Recommended Foundation")
            .map(String::as_str),
        Some("recommended")
    );
    assert!(graph1.nodes.iter().any(|n| n.paper_id.as_deref() == Some(&local_pdf_id)));
    assert!(graph1.nodes.iter().any(|n| n.paper_id.as_deref() == Some(&local_meta_id)));

    // Persisted openalex_id & s2_id
    {
        let conn = state.db.lock().unwrap();
        let seed_db = research_paper_get(&conn, &seed_id).unwrap();
        assert_eq!(seed_db.s2_id.as_deref(), Some("s2_seed_resolved"));
        assert_eq!(
            seed_db.openalex_id.as_deref(),
            Some("https://openalex.org/W99999")
        );
    }

    // Second fetch within 24h TTL uses cache -> wiremock `.expect(1)` assertions succeed!
    let graph2 = fetch_citation_graph_with_endpoints(
        &state,
        CitationGraphFetchInput {
            paper_id: Some(seed_id.clone()),
            project_id: None,
            force_refresh: Some(false),
        },
        &endpoints,
    )
    .await
    .unwrap();
    assert_eq!(graph2.edges.len(), 3);

    // Drop server and verify 100% offline SQLite read
    drop(server);
    let conn = state.db.lock().unwrap();
    let offline = research_citation_graph_get(&conn, Some(&seed_id), None).unwrap();
    assert_eq!(offline.nodes.len(), 4);
    assert_eq!(offline.edges.len(), 3);
}

#[tokio::test]
async fn t2_rh_05_1_citation_graph_force_refresh_and_partial_provider_failure() {
    let (_dir, state) = setup_research_state();
    let server = MockServer::start().await;

    let seed_id = {
        let conn = state.db.lock().unwrap();
        research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Resilient Citation Paper".to_string(),
                doi: Some("10.5555/resilient".to_string()),
                s2_id: Some("s2_resilient".to_string()),
                openalex_id: Some("https://openalex.org/W7777".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .id
    };

    // S2 references succeed, S2 citations return 429, OpenAlex fallback citations succeed!
    Mock::given(method("GET"))
        .and(path("/s2/paper/s2_resilient/references"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{
                "citedPaper": {
                    "paperId": "s2_ref_ok",
                    "title": "Ref From S2",
                    "year": 2019,
                    "citationCount": 100
                }
            }]
        })))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/s2/paper/s2_resilient/citations"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/openalex"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "results": [{
                "id": "https://openalex.org/W8888",
                "title": "Citing From OpenAlex Fallback",
                "publication_year": 2024,
                "cited_by_count": 25
            }]
        })))
        .mount(&server)
        .await;

    let endpoints = ProviderEndpoints {
        arxiv_base_url: format!("{}/arxiv", server.uri()),
        openalex_base_url: format!("{}/openalex", server.uri()),
        s2_base_url: format!("{}/s2", server.uri()),
        crossref_base_url: format!("{}/crossref", server.uri()),
        max_retry_wait_ms: 5,
    };

    let g1 = fetch_citation_graph_with_endpoints(
        &state,
        CitationGraphFetchInput {
            paper_id: Some(seed_id.clone()),
            project_id: None,
            force_refresh: Some(false),
        },
        &endpoints,
    )
    .await
    .unwrap();
    assert_eq!(g1.edges.len(), 2);
    assert!(g1.nodes.iter().any(|n| n.title == "Ref From S2"));
    assert!(g1.nodes.iter().any(|n| n.title == "Citing From OpenAlex Fallback"));

    // force_refresh: true bypasses 24h TTL and hits mock server a 2nd time (.expect(2))
    let g2 = fetch_citation_graph_with_endpoints(
        &state,
        CitationGraphFetchInput {
            paper_id: Some(seed_id),
            project_id: None,
            force_refresh: Some(true),
        },
        &endpoints,
    )
    .await
    .unwrap();
    assert_eq!(g2.edges.len(), 2);
}

// ===========================================================================
// Gate 2 Regressions: RIS UTF-8 continuation, BibTeX multiline/accent,
// arXiv uppercase V, Compare Matrix CSV cell parsing, and project-scoped
// single-paper artifact listing
// ===========================================================================

#[tokio::test]
async fn t2_rh_05_2_gate2_regressions_ris_bibtex_arxiv_csv_and_artifacts() {
    let (dir, state) = setup_research_state();

    // 1. Multi-line UTF-8 RIS continuation line starting with multi-byte CJK char ('第' spans bytes 0..3)
    let ris_utf8 = "\
TY  - JOUR
TI  - 多模态大模型在科研阅读中的应用
AU  - 张伟
PY  - 2025
AB  - 第一行摘要说明实验背景。
第2行以中文字符开头并在字节索引2到5处跨UTF-8边界以验证无panic解析。
  第3行缩进续行补充结论。
ER  -
";
    let parsed_ris = parse_bibliography(ris_utf8, Some("ris")).unwrap();
    assert_eq!(parsed_ris.len(), 1);
    assert_eq!(parsed_ris[0].title, "多模态大模型在科研阅读中的应用");
    let ab = parsed_ris[0].abstract_text.as_deref().unwrap();
    assert!(ab.contains("第一行摘要说明实验背景。"));
    assert!(ab.contains("第2行以中文字符开头"));
    assert!(ab.contains("第3行缩进续行补充结论。"));

    // 2. BibTeX multiline author + braced accent Schr\"{o}dinger round-trip
    let bib_multiline = "\
@article{schrodinger1926wave,
  title = {Quantisierung als Eigenwertproblem by Schr\\\"{o}dinger},
  author = {Vaswani, Ashish and
  Shazeer, Noam and
  Schr\\\"{o}dinger, Erwin},
  journal = {Annalen der Physik},
  year = {1926}
}
";
    let parsed_bib = parse_bibliography(bib_multiline, Some("bibtex")).unwrap();
    assert_eq!(parsed_bib.len(), 1);
    assert_eq!(
        parsed_bib[0].authors,
        vec![
            "Ashish Vaswani".to_string(),
            "Noam Shazeer".to_string(),
            "Erwin Schrödinger".to_string(),
        ]
    );
    assert!(parsed_bib[0].title.contains("Schrödinger"));

    let bib_res = research_paper_import_bib(
        &state,
        BibImportInput {
            content: bib_multiline.to_string(),
            format_hint: Some("bibtex".to_string()),
            project_id: None,
            import_attached_pdfs: Some(false),
            base_dir: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(bib_res.imported_count, 1);
    let bib_paper_id = bib_res.papers[0].id.clone();
    {
        let conn = state.db.lock().unwrap();
        let exported_bib = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![bib_paper_id.clone()],
                format: CitationExportFormat::Bibtex,
                output_path: None,
                include_notes: None,
            },
        )
        .unwrap();
        assert!(exported_bib.content.contains("Erwin Schrödinger"));
        assert!(exported_bib.content.contains("Schrödinger"));

        let exported_apa = research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: vec![bib_paper_id],
                format: CitationExportFormat::Apa,
                output_path: None,
                include_notes: None,
            },
        )
        .unwrap();
        assert!(exported_apa.content.contains("Schrödinger"));
    }

    // 3. normalize_arxiv_id / parse_paper_identifier with uppercase 'V'
    assert_eq!(
        normalize_arxiv_id(Some("1706.03762V2")).as_deref(),
        Some("1706.03762")
    );
    assert_eq!(
        normalize_arxiv_id(Some("arXiv:hep-th/9901001V3")).as_deref(),
        Some("hep-th/9901001")
    );
    match parse_paper_identifier("1706.03762V2").unwrap() {
        ParsedIdentifier::Arxiv(id) => assert_eq!(id, "1706.03762"),
        ParsedIdentifier::Doi(d) => panic!("expected Arxiv, got Doi({d})"),
    }
    match parse_paper_identifier("https://arxiv.org/abs/1706.03762V2").unwrap() {
        ParsedIdentifier::Arxiv(id) => assert_eq!(id, "1706.03762"),
        ParsedIdentifier::Doi(d) => panic!("expected Arxiv, got Doi({d})"),
    }

    // 4 & 5: Compare Matrix CSV export + research_artifacts_list project/paper scoping
    let (proj_a_id, proj_b_id, paper_in_a_id) = {
        let conn = state.db.lock().unwrap();
        let proj_a = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Project Alpha".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let proj_b = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Project Beta".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_in = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj_a.id.clone()),
                title: "Alpha Paper".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let p_out = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj_b.id.clone()),
                title: "Beta Paper".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        let now = now_millis();
        // Insert compare-matrix artifacts (standard piped + pipe-optional GFM) and single-paper artifacts
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json, created_at, updated_at)
             VALUES ('t_csv_1', 'skill', 'ks.research.compare-matrix', 'research_project', ?1, 'Matrix 1', 'completed', '{}', ?3, ?3),
                    ('t_csv_2', 'skill', 'ks.research.compare-matrix', 'research_project', ?1, 'Matrix 2', 'completed', '{}', ?3, ?3),
                    ('t_sp_in', 'skill', 'ks.research.peer-review', 'paper', ?2, 'Single Paper Review', 'completed', '{}', ?3, ?3),
                    ('t_sp_out', 'skill', 'ks.research.quick-card', 'paper', ?4, 'Beta Single Card', 'completed', '{}', ?3, ?3)",
            params![proj_a.id, p_in.id, now, p_out.id],
        )
        .unwrap();

        let md_piped = "| Paper | Method | Limitations | Notes |\n\
                        |---|---|---|---|\n\
                        | Attention | Transformer [[cite:c1|p.3]] | Quadratic O(n^2) | a \\| b |\n\
                        | BERT | MLM | Pretrain cost | |\n";
        let md_pipe_optional = "Paper | Method | Notes\n\
                                --- | --- | ---\n\
                                RoFormer | RoPE [[cite:c2|p.2]] | x \\| y\n\
                                ALiBi | Linear bias |\n";

        conn.execute(
            "INSERT INTO artifact (id, task_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_csv_1', 't_csv_1', 'ks.research.compare-matrix', 'research', 'document', 'Matrix 1', ?1, 'en-US', '{}', ?3, ?3),
                    ('art_csv_2', 't_csv_2', 'ks.research.compare-matrix', 'research', 'document', 'Matrix 2', ?2, 'en-US', '{}', ?3, ?3),
                    ('art_sp_in', 't_sp_in', 'ks.research.peer-review', 'research', 'document', 'Alpha Review', '# Review', 'en-US', '{}', ?3, ?3),
                    ('art_sp_out', 't_sp_out', 'ks.research.quick-card', 'research', 'document', 'Beta Card', '# Card', 'en-US', '{}', ?3, ?3)",
            params![md_piped, md_pipe_optional, now],
        )
        .unwrap();

        let csv1_path = dir.path().join("matrix_piped.csv");
        research_compare_matrix_export_csv(&conn, "art_csv_1", &csv1_path.to_string_lossy()).unwrap();
        let csv1 = std::fs::read_to_string(&csv1_path).unwrap();
        let csv1_lines: Vec<&str> = csv1.trim_start_matches('\u{FEFF}').lines().collect();
        assert_eq!(csv1_lines.len(), 3);
        assert_eq!(csv1_lines[0], "Paper,Method,Limitations,Notes");
        assert_eq!(
            csv1_lines[1],
            "Attention,Transformer [[cite:c1|p.3]],Quadratic O(n^2),a | b"
        );
        assert_eq!(csv1_lines[2], "BERT,MLM,Pretrain cost,");

        let csv2_path = dir.path().join("matrix_pipe_opt.csv");
        research_compare_matrix_export_csv(&conn, "art_csv_2", &csv2_path.to_string_lossy()).unwrap();
        let csv2 = std::fs::read_to_string(&csv2_path).unwrap();
        let csv2_lines: Vec<&str> = csv2.trim_start_matches('\u{FEFF}').lines().collect();
        assert_eq!(csv2_lines.len(), 3);
        assert_eq!(csv2_lines[0], "Paper,Method,Notes");
        assert_eq!(csv2_lines[1], "RoFormer,RoPE [[cite:c2|p.2]],x | y");
        assert_eq!(csv2_lines[2], "ALiBi,Linear bias,");

        (proj_a.id, proj_b.id, p_in.id)
    };

    // 5. Verify research_artifacts_list returns single-paper artifacts (scope_kind = 'paper') belonging to proj_a
    let conn = state.db.lock().unwrap();
    let by_proj_a = research_artifacts_list(&conn, Some(&proj_a_id), None).unwrap();
    assert!(by_proj_a.iter().any(|a| a.id == "art_sp_in"));
    assert!(!by_proj_a.iter().any(|a| a.id == "art_sp_out"));

    let by_proj_a_and_paper =
        research_artifacts_list(&conn, Some(&proj_a_id), Some(&paper_in_a_id)).unwrap();
    assert_eq!(by_proj_a_and_paper.len(), 1);
    assert_eq!(by_proj_a_and_paper[0].id, "art_sp_in");

    let by_proj_b_and_paper_in_a =
        research_artifacts_list(&conn, Some(&proj_b_id), Some(&paper_in_a_id)).unwrap();
    assert!(by_proj_b_and_paper_in_a.is_empty());
}
