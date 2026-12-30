//! M1 Rust Backend E2E Tests (M1-01, M1-03-4, M1-05, M1-06, M1-08, M1-09, M1-10).
//!
//! Activated under `--mode m1_rust` or `--mode full` against the live M3 backend.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use knowstar_lib::db::{open_db, run_migrations};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::llm::vision_bridge::enrich_doctree_with_vision;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::materials::{
    ImportEvent, ParseStatus, StudyPlanInput, course_create, course_delete, course_list,
    course_promote, course_update, material_delete, material_get, material_list,
    material_move_to_course, material_read_bytes, material_read_slide_image, plan_delete, plan_list,
    plan_upsert,
};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
};
use knowstar_lib::rag::chunker::{chunk_doctree, chunk_doctree_default};
use knowstar_lib::rag::search::rag_search;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
use knowstar_lib::sidecar::{DocBlock, DocSection, DocTree, SidecarManager};
use knowstar_lib::state::AppState;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

static SIDECAR_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn setup_m1_sidecar_state() -> (
    tempfile::TempDir,
    Arc<AppState>,
    tokio::sync::SemaphorePermit<'static>,
) {
    let permit = SIDECAR_SEM.acquire().await.unwrap();
    let (dir, state) = setup_m1_state();
    (dir, state, permit)
}

fn setup_m1_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    let http = knowstar_lib::http_client();
    let llm = Arc::new(LlmGateway::new(http.clone()));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

fn configure_vision_roles(
    conn: &mut rusqlite::Connection,
    secrets: &dyn knowstar_lib::secrets::SecretStore,
    base_url: &str,
    main_has_vision: bool,
    with_vision_role: bool,
    with_api_key: bool,
) {
    let prov = upsert_provider(
        conn,
        secrets,
        ProviderInput {
            id: None,
            name: "VisionMock".to_string(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: base_url.to_string(),
            api_key: if with_api_key {
                Some("sk-vis".to_string())
            } else {
                None
            },
        },
    )
    .unwrap();
    save_fetched_models(
        conn,
        &prov.id,
        &["main-model".to_string(), "vision-model".to_string()],
    )
    .unwrap();
    set_model_caps(
        conn,
        &prov.id,
        "main-model",
        &ModelCaps {
            vision: main_has_vision,
            json: true,
            tools: true,
            reasoning: false,
            context_window: None,
        },
    )
    .unwrap();
    set_model_caps(
        conn,
        &prov.id,
        "vision-model",
        &ModelCaps {
            vision: true,
            json: true,
            tools: true,
            reasoning: false,
            context_window: None,
        },
    )
    .unwrap();

    let mut roles = HashMap::new();
    roles.insert(
        ModelRole::Main,
        ModelRef {
            provider_id: prov.id.clone(),
            model: "main-model".to_string(),
        },
    );
    if with_vision_role {
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "vision-model".to_string(),
            },
        );
    }
    set_settings(
        conn,
        &AppSettings {
            ui_lang: "en-US".to_string(),
            output_lang: None,
            theme: Theme::Light,
            roles,
            pandoc_path: None,
            typst_path: None,
            onboarding_completed: false,
            ..AppSettings::default()
        },
    )
    .unwrap();
}

fn sample_doctree_with_images(img_paths: &[std::path::PathBuf]) -> DocTree {
    let blocks = img_paths
        .iter()
        .enumerate()
        .map(|(i, p)| DocBlock {
            block_type: "image".to_string(),
            text: None,
            page: (i + 1) as i32,
            bbox: Some([10.0, 20.0, 200.0, 150.0]),
            source: Some("native".to_string()),
            image_path: Some(p.to_string_lossy().to_string()),
            slide_image_path: None,
        })
        .collect();
    DocTree {
        title: "Vision Test Doc".to_string(),
        kind: "pdf".to_string(),
        lang: Some("en".to_string()),
        page_count: img_paths.len().max(1) as i32,
        sections: vec![DocSection {
            title: "Figures".to_string(),
            level: 1,
            page_start: 1,
            page_end: img_paths.len().max(1) as i32,
            blocks,
            children: vec![],
        }],
        warnings: vec![],
    }
}

fn write_pdf_with_embedded_image(dest: &Path, text_line: &str) {
    let w = 128u32;
    let h = 128u32;
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let checker = ((x / 16) + (y / 16)) % 2 == 0;
            let r = if checker { 230u8 } else { 25u8 };
            let g = ((x * 2) % 256) as u8;
            let b = if checker { 40u8 } else { ((y * 2) % 256) as u8 };
            rgb.push(r);
            rgb.push(g);
            rgb.push(b);
        }
    }

    let mut objects: Vec<Vec<u8>> = Vec::new();
    // 1: Catalog
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    // 2: Pages
    objects.push(b"<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_vec());
    // 3: Font
    objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    // 4: Image XObject (128x128 DeviceRGB raw, non-decorative)
    let mut img_obj = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        rgb.len()
    )
    .into_bytes();
    img_obj.extend_from_slice(&rgb);
    img_obj.extend_from_slice(b"\nendstream");
    objects.push(img_obj);
    // 5: Page (added after content)
    let stream = format!(
        "BT /F1 12 Tf 1 0 0 1 60 720 Tm ({text_line}) Tj ET\nq {w} 0 0 {h} 60 560 cm /Im1 Do Q\n"
    );
    let content_obj = format!(
        "<< /Length {} >>\nstream\n{stream}\nendstream",
        stream.len()
    )
    .into_bytes();
    objects.push(
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> /XObject << /Im1 4 0 R >> >> /Contents 6 0 R >>".to_vec(),
    );
    objects.push(content_obj);

    let mut buf = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![0usize];
    for (idx, body) in objects.iter().enumerate() {
        offsets.push(buf.len());
        buf.extend_from_slice(format!("{} 0 obj\n", idx + 1).as_bytes());
        buf.extend_from_slice(body);
        buf.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = buf.len();
    buf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for off in &offsets[1..] {
        buf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    buf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    std::fs::write(dest, buf).unwrap();
}

// ---------------------------------------------------------------------------
// M1-01: Material Import, SHA-256 Dedup & Cache (Tier 1: 6, Tier 2: 5)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m1_01_1_import_valid_file_into_explicit_course() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let c = course_create(&state.db.lock().unwrap(), "CS101", None).unwrap();
    let md = dir.path().join("lecture1.md");
    std::fs::write(&md, "# Intro\n\nBinary search trees run in O(log n).\n").unwrap();

    let events = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
    let ev_sink = Arc::clone(&events);
    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c.id.clone()),
        Some(false),
        move |ev| ev_sink.lock().unwrap().push(ev),
    )
    .await
    .unwrap();
    assert_eq!(mat.course_id, c.id);
    assert_eq!(mat.parse_status, ParseStatus::Ready);
    assert_eq!(mat.sha256.len(), 64);
    assert!(!events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn t1_m1_01_2_single_file_import_creates_implicit_course() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let txt = dir.path().join("quick.txt");
    std::fs::write(&txt, "Quick study note on eigenvalues.\n").unwrap();

    let mat = import_material(
        &state,
        txt.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let conn = state.db.lock().unwrap();
    assert!(course_list(&conn, false).unwrap().is_empty());
    let all = course_list(&conn, true).unwrap();
    assert_eq!(all.len(), 1);
    assert!(all[0].is_implicit);
    assert_eq!(mat.course_id, all[0].id);
}

#[tokio::test]
async fn t1_m1_01_3_duplicate_sha256_same_course_deduplicates() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let c = course_create(&state.db.lock().unwrap(), "Algorithms", None).unwrap();
    let md = dir.path().join("dup.md");
    std::fs::write(&md, "# Dedup\n\nIdentical content.\n").unwrap();

    let m1 = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let events = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
    let ev_sink = Arc::clone(&events);
    let m2 = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c.id.clone()),
        Some(false),
        move |ev| ev_sink.lock().unwrap().push(ev),
    )
    .await
    .unwrap();
    assert_eq!(m1.id, m2.id);
    assert_eq!(m1.sha256, m2.sha256);
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { material_id } if material_id == &m1.id))
    );
}

#[tokio::test]
async fn t1_m1_01_4_duplicate_sha256_cross_course_reuses_cache() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let c1 = course_create(&state.db.lock().unwrap(), "C1", None).unwrap();
    let c2 = course_create(&state.db.lock().unwrap(), "C2", None).unwrap();
    let md = dir.path().join("shared.md");
    std::fs::write(&md, "# Shared\n\nCached across courses.\n").unwrap();

    let m1 = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c1.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let events = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
    let ev_sink = Arc::clone(&events);
    let m2 = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c2.id.clone()),
        Some(false),
        move |ev| ev_sink.lock().unwrap().push(ev),
    )
    .await
    .unwrap();
    assert_eq!(m1.sha256, m2.sha256);
    assert_ne!(m1.id, m2.id);
    assert_eq!(m2.course_id, c2.id);
    assert_eq!(m2.parse_status, ParseStatus::Ready);
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { material_id } if material_id == &m2.id))
    );
}

#[tokio::test]
async fn t1_m1_01_5_material_list_and_get_detail() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let c = course_create(&state.db.lock().unwrap(), "Explicit", None).unwrap();
    let md1 = dir.path().join("a.md");
    let md2 = dir.path().join("b.md");
    std::fs::write(&md1, "# A\n\nAlpha\n").unwrap();
    std::fs::write(&md2, "# B\n\nBeta\n").unwrap();

    let m_exp = import_material(
        &state,
        md1.to_string_lossy().to_string(),
        Some(c.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let _m_imp = import_material(
        &state,
        md2.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let conn = state.db.lock().unwrap();
    assert_eq!(material_list(&conn, Some(&c.id), false).unwrap().len(), 1);
    assert_eq!(material_list(&conn, None, true).unwrap().len(), 1);
    let detail = material_get(&conn, &m_exp.id).unwrap();
    assert_eq!(detail.material.id, m_exp.id);
    assert!(!detail.sections.is_empty());
}

#[tokio::test]
async fn t1_m1_01_6_material_delete_cascades_and_cleans_artifacts() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("del.md");
    std::fs::write(&md, "# Delete Me\n\nKS_DELETE_TOKEN\n").unwrap();

    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    {
        let mut conn = state.db.lock().unwrap();
        material_delete(&mut conn, &m.id).unwrap();
        assert!(material_get(&conn, &m.id).is_err());
    }
    let hits = rag_search(&state, "KS_DELETE_TOKEN".to_string(), None, None, None, Some(5))
        .await
        .unwrap();
    assert!(hits.is_empty());
}

#[tokio::test]
async fn t2_m1_01_1_missing_source_path_returns_file_not_found() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let missing = dir.path().join("no_such_file.pdf");
    let err = import_material(
        &state,
        missing.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "file_not_found");
}

#[tokio::test]
async fn t2_m1_01_2_zero_byte_pdf_fails_cleanly_without_ready_orphan() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let empty_pdf = dir.path().join("zero.pdf");
    std::fs::write(&empty_pdf, b"").unwrap();
    let res = import_material(
        &state,
        empty_pdf.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await;
    assert!(res.is_err());
    let ready_count: i64 = state
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM material WHERE parse_status = 'ready'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ready_count, 0);
}

#[tokio::test]
async fn t2_m1_01_3_unsupported_extension_rejected() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let zip_file = dir.path().join("archive.zip");
    std::fs::write(&zip_file, b"PK\x03\x04").unwrap();
    let err = import_material(
        &state,
        zip_file.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "unsupported_format");
}

#[tokio::test]
async fn t2_m1_01_4_unicode_cjk_spaces_and_parentheses_path() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let nested = dir.path().join("课程资料 (2026)");
    std::fs::create_dir_all(&nested).unwrap();
    let file = nested.join("高数笔记 (Lecture 1).md");
    std::fs::write(&file, "# 高数笔记\n\n泰勒展开。\n").unwrap();

    let mat = import_material(
        &state,
        file.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(mat.parse_status, ParseStatus::Ready);
}

#[tokio::test]
async fn t2_m1_01_5_failed_import_is_not_treated_as_dedup_cache_hit() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let c = course_create(&state.db.lock().unwrap(), "RetryCourse", None).unwrap();
    let md = dir.path().join("retry.md");
    std::fs::write(&md, "# Retry\n\nValid content after failure.\n").unwrap();

    state
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('failed-1', ?1, 'md', 'retry.md', '', 'dummy', 0, 'failed', 1, 1)",
            [&c.id],
        )
        .unwrap();

    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(c.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(mat.parse_status, ParseStatus::Ready);
}

// ---------------------------------------------------------------------------
// M1-03-4: Rust Legacy Format Error Mapping
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m1_03_4_rust_import_maps_legacy_doc_without_soffice() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let doc = dir.path().join("legacy.doc");
    std::fs::write(&doc, b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1").unwrap();
    let err = import_material(
        &state,
        doc.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "legacy_format_needs_libreoffice");
}

// ---------------------------------------------------------------------------
// M1-05: Vision Role Bridge & Fallback (Tier 1: 1-4, Tier 2: 1-5)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m1_05_1_direct_vision_when_main_has_vision_cap() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Direct vision description" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    configure_vision_roles(
        &mut state.db.lock().unwrap(),
        &MemoryStore::new(),
        &server.uri(),
        true,
        false,
        true,
    );
    // Re-seed secrets on state.secrets
    {
        let mut conn = state.db.lock().unwrap();
        conn.execute("DELETE FROM provider_model", []).unwrap();
        conn.execute("DELETE FROM provider", []).unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "VisionMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["main-model".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "main-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id,
                model: "main-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let img = dir.path().join("fig.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(res.vision_used);
    assert!(res.vision_skipped_reason.is_none());
    assert_eq!(
        doctree.sections[0].blocks[0].source.as_deref(),
        Some("vision")
    );
    assert_eq!(
        doctree.sections[0].blocks[0].text.as_deref(),
        Some("Direct vision description")
    );
}

#[tokio::test]
async fn t1_m1_05_2_vision_role_bridge_when_main_lacks_vision() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Synthesized via vision role" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "VisionMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(
            &mut conn,
            &prov.id,
            &["main-model".to_string(), "vision-model".to_string()],
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "main-model",
            &ModelCaps {
                vision: false,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "vision-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "main-model".to_string(),
            },
        );
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "vision-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let img = dir.path().join("slide.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(res.vision_used);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        doctree.sections[0].blocks[0].text.as_deref(),
        Some("Synthesized via vision role")
    );
}

#[tokio::test]
async fn t1_m1_05_3_ocr_only_fallback_when_no_vision_capable_model() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let img = dir.path().join("scan.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(!res.vision_used);
    assert_eq!(res.vision_skipped_reason.as_deref(), Some("no_vision_model"));
    assert!(!res.warnings.is_empty());
}

#[tokio::test]
async fn t1_m1_05_4_enable_vision_false_makes_zero_http_calls() {
    let server = MockServer::start().await;
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "VisionMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["main-model".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "main-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id,
                model: "main-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }
    let img = dir.path().join("skip.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        false,
        |_, _| {},
    )
    .await;
    assert!(!res.vision_used);
    assert_eq!(res.vision_skipped_reason.as_deref(), Some("disabled"));
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn t2_m1_05_1_missing_api_key_falls_back_gracefully() {
    let server = MockServer::start().await;
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "NoKeyMock".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: server.uri(),
                api_key: None,
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["vision-model".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "vision-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "vision-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }
    let img = dir.path().join("nokey.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(!res.vision_used);
    assert_eq!(res.vision_skipped_reason.as_deref(), Some("missing_api_key"));
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn t2_m1_05_2_http_500_from_vision_endpoint_does_not_fail_import() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(500).set_body_string("upstream error"))
        .mount(&server)
        .await;

    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "Err500Mock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["vision-model".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "vision-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "vision-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }
    let img = dir.path().join("err500.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let mut doctree = sample_doctree_with_images(&[img]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(!res.vision_used);
    assert_eq!(res.vision_skipped_reason.as_deref(), Some("vision_failed"));
}

#[tokio::test]
async fn t2_m1_05_3_zero_images_makes_zero_vision_calls_and_no_false_warning() {
    let server = MockServer::start().await;
    let (_dir, state, _permit) = setup_m1_sidecar_state().await;
    let mut doctree = sample_doctree_with_images(&[]);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(!res.vision_used);
    assert!(res.vision_skipped_reason.is_none());
    assert!(res.warnings.is_empty());
    assert_eq!(server.received_requests().await.unwrap().len(), 0);
}

#[tokio::test]
async fn t2_m1_05_4_more_than_10_images_processed_cleanly() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Batch slide description" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "BatchVisionMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["vision-model".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "vision-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "vision-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let imgs: Vec<_> = (0..12)
        .map(|i| {
            let p = dir.path().join(format!("s{i}.png"));
            std::fs::write(&p, b"\x89PNG\r\n\x1a\n").unwrap();
            p
        })
        .collect();
    let mut doctree = sample_doctree_with_images(&imgs);

    let res = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut doctree,
        true,
        |_, _| {},
    )
    .await;
    assert!(res.vision_used);
    assert_eq!(server.received_requests().await.unwrap().len(), 12);
}

// Check the physical page and stored bytes for each one-page PNG fixture.
// Return the source revision, original image path and image digest for replay.
pub(super) fn local_page_image(
    state: &AppState,
    material: &knowstar_lib::materials::Material,
    source: &Path,
    expected_text: Option<&str>,
) -> (String, std::path::PathBuf, String) {
    use sha2::{Digest, Sha256};

    assert!(!material.vision_used);
    let original = std::fs::read(source).unwrap();
    assert_eq!(material.sha256, format!("{:x}", Sha256::digest(&original)));
    assert_eq!(std::fs::read(&material.file_path).unwrap(), original);
    let (revision, text, rel_path, sha, byte_len): (String, String, String, String, i64) = state
        .db_read()
        .unwrap()
        .query_one(
            "SELECT s.revision, p.local_text, i.rel_path, i.sha256, i.byte_len
             FROM rs_source s JOIN rs_page p USING(material_id,revision)
             JOIN rs_page_image pi USING(material_id,revision,page)
             JOIN rs_image i USING(material_id,image_id)
             WHERE s.material_id=?1 AND s.source_sha=?2 AND s.is_current=1 AND s.page_count=1
               AND p.page=1 AND p.reader_page=1 AND p.recognition_text IS NULL
               AND pi.role='embedded' AND i.mime='image/png'",
            [&material.id, &material.sha256],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    if let Some(label) = expected_text {
        assert!(text.contains(label));
    }
    let path = state.data_dir.join(rel_path);
    assert!(path.starts_with(Path::new(&material.file_path).with_extension("")));
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(bytes.len() as i64, byte_len);
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), sha);
    (revision, path, sha)
}

#[tokio::test]
async fn t2_m1_05_5_dedup_reimport_skips_second_vision_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Vision diagram summary KS_VISION_DEDUP" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "VisionDedupMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-vis".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(
            &mut conn,
            &prov.id,
            &["main-model".to_string(), "vision-model".to_string()],
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "main-model",
            &ModelCaps {
                vision: false,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "vision-model",
            &ModelCaps {
                vision: true,
                json: true,
                tools: true,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "main-model".to_string(),
            },
        );
        roles.insert(
            ModelRole::Vision,
            ModelRef {
                provider_id: prov.id,
                model: "vision-model".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: None,
                theme: Theme::Light,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let pdf = dir.path().join("figure_doc.pdf");
    write_pdf_with_embedded_image(&pdf, "Figure 1 Architecture Diagram");

    let m1 = import_material(
        &state,
        pdf.to_string_lossy().to_string(),
        None,
        Some(true),
        |_| {},
    )
    .await
    .unwrap();
    // Even a legacy true flag is not confirmation of a paid operation.
    let label = Some("Figure 1 Architecture Diagram");
    let first = local_page_image(&state, &m1, &pdf, label);
    assert!(server.received_requests().await.unwrap().is_empty());

    let m2 = import_material(
        &state,
        pdf.to_string_lossy().to_string(),
        Some(m1.course_id.clone()),
        Some(true),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(m1.id, m2.id);
    assert_eq!(m1.sha256, m2.sha256);
    assert_eq!(m1.file_path, m2.file_path);
    assert_eq!(local_page_image(&state, &m2, &pdf, label), first);
    assert!(server.received_requests().await.unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// M1-06: Structural Chunking (Tier 1: 1-5, Tier 2: 1-5)
// ---------------------------------------------------------------------------

fn mk_block(block_type: &str, text: &str, page: i32, bbox: Option<[f64; 4]>) -> DocBlock {
    DocBlock {
        block_type: block_type.to_string(),
        text: Some(text.to_string()),
        page,
        bbox,
        source: Some("native".to_string()),
        image_path: None,
        slide_image_path: None,
    }
}

#[test]
fn t1_m1_06_1_nested_headings_respect_section_boundaries() {
    let tree = DocTree {
        title: "Book".to_string(),
        kind: "md".to_string(),
        lang: Some("en".to_string()),
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "H1".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![mk_block("text", "Topic one.", 1, None)],
            children: vec![DocSection {
                title: "H2".to_string(),
                level: 2,
                page_start: 1,
                page_end: 1,
                blocks: vec![mk_block("text", "Subtopic one.", 1, None)],
                children: vec![],
            }],
        }],
    };
    let (sections, chunks) = chunk_doctree_default("m1", &tree);
    let h1_id = &sections.iter().find(|s| s.title == "H1").unwrap().id;
    let h2_id = &sections.iter().find(|s| s.title == "H2").unwrap().id;
    assert!(chunks.iter().any(|c| &c.section_id == h1_id && c.text.contains("Topic one.")));
    assert!(chunks.iter().any(|c| &c.section_id == h2_id && c.text.contains("Subtopic one.")));
}

#[test]
fn t1_m1_06_2_long_section_splits_with_overlap() {
    let tree = DocTree {
        title: "Long".to_string(),
        kind: "md".to_string(),
        lang: Some("en".to_string()),
        page_count: 3,
        warnings: vec![],
        sections: vec![DocSection {
            title: "Long".to_string(),
            level: 1,
            page_start: 1,
            page_end: 3,
            blocks: vec![mk_block(
                "text",
                &"Binary search tree complexity analysis. ".repeat(180),
                2,
                None,
            )],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree_default("m-long", &tree);
    assert!(chunks.len() >= 3);
    for (i, c) in chunks.iter().enumerate() {
        assert_eq!(c.ord, i as i64);
    }
}

#[test]
fn t1_m1_06_3_pptx_slides_preserve_page_and_speaker_notes() {
    let tree = DocTree {
        title: "Slides".to_string(),
        kind: "pptx".to_string(),
        lang: Some("en".to_string()),
        page_count: 3,
        warnings: vec![],
        sections: vec![DocSection {
            title: "Slide 3".to_string(),
            level: 1,
            page_start: 3,
            page_end: 3,
            blocks: vec![
                mk_block("text", "Slide body", 3, None),
                mk_block("notes", "Speaker note KS_NOTE_3", 3, None),
            ],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree_default("m-pptx", &tree);
    assert!(!chunks.is_empty());
    assert!(
        chunks
            .iter()
            .any(|c| c.page_start == 3 && c.page_end == 3 && c.text.contains("KS_NOTE_3"))
    );
}

#[test]
fn t1_m1_06_4_multipage_section_tracks_page_range_and_bbox() {
    let tree = DocTree {
        title: "Multi".to_string(),
        kind: "pdf".to_string(),
        lang: Some("en".to_string()),
        page_count: 5,
        warnings: vec![],
        sections: vec![DocSection {
            title: "Pages 3-5".to_string(),
            level: 1,
            page_start: 3,
            page_end: 5,
            blocks: vec![
                mk_block("text", "Page three.", 3, Some([1.0, 2.0, 3.0, 4.0])),
                mk_block("text", "Page five.", 5, None),
            ],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree_default("m-mp", &tree);
    assert!(chunks.iter().any(|c| c.page_start >= 3 && c.page_end <= 5));
    assert!(chunks[0].bbox_json.is_some());
}

#[test]
fn t1_m1_06_5_cjk_mixed_token_budget() {
    let tree = DocTree {
        title: "CJK".to_string(),
        kind: "md".to_string(),
        lang: Some("zh".to_string()),
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "中文".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![mk_block(
                "text",
                &"特征值分解与奇异值分解在推荐系统中的应用。".repeat(80),
                1,
                None,
            )],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree_default("m-cjk", &tree);
    assert!(chunks.len() >= 2, "CJK paragraph must split by CJK token budget");
}

#[test]
fn t2_m1_06_1_empty_doctree_produces_zero_chunks() {
    let tree = DocTree {
        title: "Empty".to_string(),
        kind: "txt".to_string(),
        lang: None,
        page_count: 1,
        warnings: vec![],
        sections: vec![],
    };
    let (_secs, chunks) = chunk_doctree_default("m-empty", &tree);
    assert!(chunks.is_empty());
}

#[test]
fn t2_m1_06_2_giant_unpunctuated_token_splits_safely() {
    let tree = DocTree {
        title: "Giant".to_string(),
        kind: "txt".to_string(),
        lang: None,
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "g".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![mk_block("text", &"A".repeat(6000), 1, None)],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree_default("m-giant", &tree);
    assert!(chunks.len() >= 2);
}

#[test]
fn t2_m1_06_3_short_one_sentence_section_not_dropped() {
    let tree = DocTree {
        title: "Short".to_string(),
        kind: "txt".to_string(),
        lang: None,
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "sh".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![mk_block("text", "Five short words here.", 1, None)],
            children: vec![],
        }],
    };
    let (_secs, c) = chunk_doctree_default("m-short", &tree);
    assert_eq!(c.len(), 1);
    assert!(c[0].token_count > 0);
}

#[test]
fn t2_m1_06_4_multibyte_utf8_emoji_latex_boundary_safe() {
    let tree = DocTree {
        title: "UTF8".to_string(),
        kind: "md".to_string(),
        lang: Some("zh".to_string()),
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "u".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![mk_block("text", &"🚀特征值$α+β$".repeat(400), 1, None)],
            children: vec![],
        }],
    };
    let (_secs, chunks) = chunk_doctree("m-utf8", &tree, 300, 45);
    assert!(chunks.len() >= 2);
    for c in chunks {
        assert!(!c.text.is_empty());
        assert!(c.text.is_char_boundary(c.text.len()));
    }
}

#[test]
fn t2_m1_06_5_deeply_nested_section_tree_preserves_leaf_and_ord() {
    let leaf = DocSection {
        title: "L4".to_string(),
        level: 4,
        page_start: 4,
        page_end: 4,
        blocks: vec![mk_block("text", "Deep leaf content.", 4, None)],
        children: vec![],
    };
    let l3 = DocSection {
        title: "L3".to_string(),
        level: 3,
        page_start: 3,
        page_end: 4,
        blocks: vec![],
        children: vec![leaf],
    };
    let l2 = DocSection {
        title: "L2".to_string(),
        level: 2,
        page_start: 2,
        page_end: 4,
        blocks: vec![],
        children: vec![l3],
    };
    let l1 = DocSection {
        title: "L1".to_string(),
        level: 1,
        page_start: 1,
        page_end: 4,
        blocks: vec![],
        children: vec![l2],
    };
    let (sections, chunks) = chunk_doctree_default(
        "m-deep",
        &DocTree {
            title: "Deep".to_string(),
            kind: "md".to_string(),
            lang: None,
            page_count: 4,
            warnings: vec![],
            sections: vec![l1],
        },
    );
    let l4_id = &sections.iter().find(|s| s.title == "L4").unwrap().id;
    assert_eq!(chunks.len(), 1);
    assert_eq!(&chunks[0].section_id, l4_id);
    assert_eq!(chunks[0].ord, 0);
}

// ---------------------------------------------------------------------------
// M1-08: SQLite M1 Schema, sqlite-vec & FTS5 (Tier 1: 1-5, Tier 2: 1-5)
// ---------------------------------------------------------------------------

#[test]
fn t1_m1_08_1_migration_0002_advances_version_and_is_idempotent() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("mig.db")).unwrap();
    let v: i32 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0)).unwrap();
    assert!(v >= 2);
    run_migrations(&mut conn).unwrap();
    let v2: i32 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0)).unwrap();
    assert_eq!(v, v2);
}

#[test]
fn t1_m1_08_2_all_m1_tables_and_virtual_tables_exist() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("tables.db")).unwrap();
    for t in [
        "course",
        "material",
        "section",
        "chunk",
        "chunk_fts",
        "chunk_vec",
        "study_plan",
        "plan_material",
    ] {
        let n: i32 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name=?1", [t], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "missing {t}");
    }
}

#[test]
fn t1_m1_08_3_material_delete_cascades_children() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("fk.db")).unwrap();
    conn.execute(
        "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES ('c1', 'C', 0, 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1', 'c1', 'md', 'M', '/tmp/m.md', 'aa', 1, 'ready', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
         VALUES ('s1', 'm1', 0, 1, 'S', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES ('k1', 's1', 'm1', 0, 'hello world', 1, 1, 2)",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM material WHERE id='m1'", []).unwrap();
    let sec_cnt: i32 = conn
        .query_row("SELECT COUNT(*) FROM section WHERE material_id='m1'", [], |r| r.get(0))
        .unwrap();
    let chk_cnt: i32 = conn
        .query_row("SELECT COUNT(*) FROM chunk WHERE material_id='m1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sec_cnt, 0);
    assert_eq!(chk_cnt, 0);
}

#[test]
fn t1_m1_08_4_fts5_trigram_matches_en_and_zh() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("fts.db")).unwrap();
    conn.execute(
        "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES ('c1', 'C', 0, 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m1', 'c1', 'md', 'M', '/tmp/m.md', 'aa', 1, 'ready', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, ord, level, title, page_start, page_end)
         VALUES ('s1', 'm1', 0, 1, 'S', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, token_count)
         VALUES ('k1', 's1', 'm1', 0, '梯度下降算法复杂度优化 eigenvalue optimization', 1, 1, 12)",
        [],
    )
    .unwrap();
    let zh_hits: i32 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"梯度下降\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let en_hits: i32 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunk_fts WHERE chunk_fts MATCH '\"eigenvalue\"'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(zh_hits, 1);
    assert_eq!(en_hits, 1);
}

#[test]
fn t1_m1_08_5_vec0_knn_returns_nearest_chunk() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("vec.db")).unwrap();
    let mut v1 = vec![0.0f32; 1024];
    v1[0] = 1.0;
    let mut v2 = vec![0.0f32; 1024];
    v2[1] = 1.0;
    let b1: Vec<u8> = v1.iter().flat_map(|f| f.to_le_bytes()).collect();
    let b2: Vec<u8> = v2.iter().flat_map(|f| f.to_le_bytes()).collect();
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('k1', 'm1', ?1)",
        [&b1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('k2', 'm1', ?1)",
        [&b2],
    )
    .unwrap();
    let nearest: String = conn
        .query_row(
            "SELECT chunk_id FROM chunk_vec WHERE embedding MATCH ?1 AND k = 1 ORDER BY distance",
            [&b1],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(nearest, "k1");
}

#[test]
fn t2_m1_08_1_wrong_vector_dimension_rejected() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("badvec.db")).unwrap();
    let bad: Vec<u8> = [0.1f32, 0.2, 0.3, 0.4]
        .iter()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    assert!(
        conn.execute(
            "INSERT INTO chunk_vec (chunk_id, material_id, embedding) VALUES ('k1', 'm1', ?1)",
            [bad]
        )
        .is_err()
    );
}

#[test]
fn t2_m1_08_2_missing_course_fk_rejected() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("fkerr.db")).unwrap();
    assert!(
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', 'nope', 'pdf', 'X', '/tmp/x', 'aa', 1, 'ready', 1, 1)",
            [],
        )
        .is_err()
    );
}

#[test]
fn t2_m1_08_3_wal_concurrent_read_during_write_no_busy() {
    let dir = tempdir().unwrap();
    let db_path = dir.path().join("wal_rw.db");
    let mut c_write = open_db(&db_path).unwrap();
    let c_read = open_db(&db_path).unwrap();
    let tx = c_write.transaction().unwrap();
    tx.execute(
        "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES ('cw', 'CW', 0, 1, 1)",
        [],
    )
    .unwrap();
    assert!(course_list(&c_read, true).is_ok());
    tx.commit().unwrap();
}

#[test]
fn t2_m1_08_4_deleted_entities_excluded_from_queries() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("softdel.db")).unwrap();
    let c = course_create(&conn, "Temp", None).unwrap();
    course_delete(&mut conn, &c.id).unwrap();
    assert!(course_list(&conn, true).unwrap().is_empty());
}

#[tokio::test]
async fn t2_m1_08_5_fts5_special_characters_escaped_safely() {
    let (_dir, state, _permit) = setup_m1_sidecar_state().await;
    for q in ["C++", "a*b", "foo:bar", "\"unclosed"] {
        assert!(
            rag_search(&state, q.to_string(), None, None, None, Some(5))
                .await
                .is_ok()
        );
    }
}

// ---------------------------------------------------------------------------
// M1-09: RRF Hybrid Retrieval (Tier 1: 1-5, Tier 2: 1-5)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn t1_m1_09_1_keyword_and_semantic_returns_exact_page_citation() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("cite.md");
    std::fs::write(
        &md,
        "# Ch1\n\nBellman-Ford relaxation finds shortest paths. KS_CITE_EXACT\n",
    )
    .unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let hits = rag_search(&state, "KS_CITE_EXACT".to_string(), None, None, None, Some(5))
        .await
        .unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].material_id, m.id);
    assert!(hits[0].page_start >= 1);
}

#[tokio::test]
async fn t1_m1_09_2_chinese_semantic_and_keyword_hit() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("zh_rag.md");
    std::fs::write(&md, "# 操作系统\n\n银行家算法用于避免死锁。\n").unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let hits = rag_search(&state, "银行家算法避免死锁".to_string(), None, None, None, Some(5))
        .await
        .unwrap();
    assert!(hits.iter().any(|h| h.material_id == m.id));
}

#[tokio::test]
async fn t1_m1_09_3_course_scoped_search_excludes_other_courses() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let (c1, c2) = {
        let conn = state.db.lock().unwrap();
        (
            course_create(&conn, "C1", None).unwrap(),
            course_create(&conn, "C2", None).unwrap(),
        )
    };
    let f1 = dir.path().join("c1.md");
    let f2 = dir.path().join("c2.md");
    std::fs::write(&f1, "# C1\n\nKS_SHARED_SCOPE_TOKEN\n").unwrap();
    std::fs::write(&f2, "# C2\n\nKS_SHARED_SCOPE_TOKEN\n").unwrap();
    import_material(
        &state,
        f1.to_string_lossy().to_string(),
        Some(c1.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    import_material(
        &state,
        f2.to_string_lossy().to_string(),
        Some(c2.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let hits = rag_search(
        &state,
        "KS_SHARED_SCOPE_TOKEN".to_string(),
        Some(c1.id.clone()),
        None,
        None,
        Some(10),
    )
    .await
    .unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h.course_id == c1.id));
}

#[tokio::test]
async fn t1_m1_09_4_material_and_plan_scoped_search() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let (c1, c2) = {
        let conn = state.db.lock().unwrap();
        (
            course_create(&conn, "Math", None).unwrap(),
            course_create(&conn, "History", None).unwrap(),
        )
    };
    let f1 = dir.path().join("m1.md");
    let f2 = dir.path().join("m2.md");
    std::fs::write(&f1, "# Math\n\nKS_PLAN_TOKEN Taylor series.\n").unwrap();
    std::fs::write(&f2, "# History\n\nKS_PLAN_TOKEN Renaissance.\n").unwrap();
    let m1 = import_material(
        &state,
        f1.to_string_lossy().to_string(),
        Some(c1.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let _m2 = import_material(
        &state,
        f2.to_string_lossy().to_string(),
        Some(c2.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let plan = plan_upsert(
        &mut state.db.lock().unwrap(),
        StudyPlanInput {
            id: None,
            title: "Math Exam".to_string(),
            goal: None,
            deadline: None,
            course_id: None,
            material_ids: vec![m1.id.clone()],
        },
    )
    .unwrap();

    let mat_hits = rag_search(
        &state,
        "KS_PLAN_TOKEN".to_string(),
        None,
        Some(m1.id.clone()),
        None,
        Some(10),
    )
    .await
    .unwrap();
    assert!(!mat_hits.is_empty());
    assert!(mat_hits.iter().all(|h| h.material_id == m1.id));

    let plan_hits = rag_search(
        &state,
        "KS_PLAN_TOKEN".to_string(),
        None,
        None,
        Some(plan.id.clone()),
        Some(10),
    )
    .await
    .unwrap();
    assert!(!plan_hits.is_empty());
    assert!(plan_hits.iter().all(|h| h.material_id == m1.id));
}

#[tokio::test]
async fn t1_m1_09_5_rrf_score_monotonic_and_limit_honored() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("rrf.md");
    std::fs::write(
        &md,
        "# RRF\n\n## S1\n\nDijkstra shortest path\n\n## S2\n\nDijkstra graph priority queue\n\n## S3\n\nCooking pasta\n",
    )
    .unwrap();
    import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let hits = rag_search(
        &state,
        "Dijkstra shortest path".to_string(),
        None,
        None,
        None,
        Some(2),
    )
    .await
    .unwrap();
    assert!(hits.len() <= 2);
    if hits.len() == 2 {
        assert!(hits[0].score >= hits[1].score);
    }
}

#[tokio::test]
async fn t2_m1_09_1_empty_whitespace_query_safe() {
    let (_dir, state, _permit) = setup_m1_sidecar_state().await;
    let res = rag_search(&state, "   ".to_string(), None, None, None, Some(5)).await;
    let hits = res.expect("whitespace query must succeed with empty hits");
    assert!(hits.is_empty());
}

#[tokio::test]
async fn t2_m1_09_2_short_sub3char_query_still_finds_hits() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("short_q.md");
    std::fs::write(&md, "# AI\n\nAI and 树 traversal.\n").unwrap();
    import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    assert!(
        !rag_search(&state, "AI".to_string(), None, None, None, Some(5))
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        !rag_search(&state, "树".to_string(), None, None, None, Some(5))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn t2_m1_09_3_limit_bounds_0_1_and_large() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("lim.md");
    std::fs::write(&md, "# Lim\n\nAlpha beta gamma.\n").unwrap();
    import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    // rag_search clamps limit to [1, 100]
    let lim0 = rag_search(&state, "Alpha".to_string(), None, None, None, Some(0))
        .await
        .unwrap();
    assert!(lim0.len() <= 1, "limit=0 clamps to 1");
    let lim1 = rag_search(&state, "Alpha".to_string(), None, None, None, Some(1))
        .await
        .unwrap();
    assert!(lim1.len() <= 1);
    let lim_big = rag_search(&state, "Alpha".to_string(), None, None, None, Some(500))
        .await
        .unwrap();
    assert!(lim_big.len() <= 100);
}

#[tokio::test]
async fn t2_m1_09_4_empty_or_unknown_scope_deterministic() {
    let (_dir, state, _permit) = setup_m1_sidecar_state().await;
    let c = course_create(&state.db.lock().unwrap(), "EmptyCourse", None).unwrap();
    assert!(
        rag_search(&state, "anything".to_string(), Some(c.id), None, None, Some(5))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn t2_m1_09_5_sql_injection_payload_safe() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("sqli.md");
    std::fs::write(&md, "# Safe\n\nNormal text.\n").unwrap();
    import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let res = rag_search(
        &state,
        "'; DROP TABLE chunk; --".to_string(),
        None,
        None,
        None,
        Some(5),
    )
    .await;
    assert!(res.is_ok());
    let cnt: i64 = state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM chunk", [], |r| r.get(0))
        .unwrap();
    assert!(cnt >= 1);
}

// ---------------------------------------------------------------------------
// M1-10: M1 IPC Domain Logic & Validation (Tier 1: 1-4, Tier 2: 1-5)
// ---------------------------------------------------------------------------

#[test]
fn t1_m1_10_1_course_crud_roundtrip() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("c_crud.db")).unwrap();
    let c = course_create(&conn, "OS", Some("Operating Systems")).unwrap();
    assert!(!c.is_implicit);
    let updated = course_update(&conn, &c.id, "OS 2026", None).unwrap();
    assert_eq!(updated.title, "OS 2026");
    assert_eq!(course_list(&conn, false).unwrap().len(), 1);
    course_delete(&mut conn, &c.id).unwrap();
    assert!(course_list(&conn, false).unwrap().is_empty());
}

#[tokio::test]
async fn t1_m1_10_2_course_promote_and_material_move() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("sf.md");
    std::fs::write(&md, "# SF\n\nSingle file.\n").unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let mut conn = state.db.lock().unwrap();
    let promoted = course_promote(&conn, &m.course_id, "Promoted", None).unwrap();
    assert!(!promoted.is_implicit);
    let target = course_create(&conn, "Target", None).unwrap();
    let moved = material_move_to_course(&mut conn, &m.id, &target.id).unwrap();
    assert_eq!(moved.course_id, target.id);
}

#[tokio::test]
async fn t1_m1_10_3_study_plan_crud() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("p.md");
    std::fs::write(&md, "# P\n\nPlan content.\n").unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let mut conn = state.db.lock().unwrap();
    let created = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: None,
            title: "Finals".to_string(),
            goal: Some("A+".to_string()),
            deadline: Some(1_900_000_000_000),
            course_id: None,
            material_ids: vec![m.id.clone()],
        },
    )
    .unwrap();
    let updated = plan_upsert(
        &mut conn,
        StudyPlanInput {
            id: Some(created.id.clone()),
            title: "Finals v2".to_string(),
            goal: None,
            deadline: None,
            course_id: None,
            material_ids: vec![m.id.clone()],
        },
    )
    .unwrap();
    assert_eq!(updated.title, "Finals v2");
    assert_eq!(plan_list(&conn).unwrap().len(), 1);
    plan_delete(&mut conn, &created.id).unwrap();
    assert!(plan_list(&conn).unwrap().is_empty());
}

#[tokio::test]
async fn t1_m1_10_4_material_read_bytes_returns_exact_file() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("bytes.md");
    let raw = b"# Bytes\n\nExact bytes check.\n";
    std::fs::write(&md, raw).unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let bytes = material_read_bytes(&state.db.lock().unwrap(), &state.data_dir, &m.id).unwrap();
    assert_eq!(bytes, raw);
}

#[test]
fn t2_m1_10_1_blank_course_title_rejected() {
    let dir = tempdir().unwrap();
    let conn = open_db(&dir.path().join("c_blank.db")).unwrap();
    assert_eq!(
        course_create(&conn, "   ", None).unwrap_err().code,
        "invalid_input"
    );
}

#[test]
fn t2_m1_10_2_unknown_uuids_return_not_found() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("nf.db")).unwrap();
    assert_eq!(
        course_delete(&mut conn, "missing").unwrap_err().code,
        "course_not_found"
    );
    assert_eq!(
        material_get(&conn, "missing").unwrap_err().code,
        "material_not_found"
    );
    assert_eq!(
        plan_delete(&mut conn, "missing").unwrap_err().code,
        "plan_not_found"
    );
}

#[test]
fn t2_m1_10_3_course_promote_validation_boundaries() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("prom_err.db")).unwrap();
    let c = course_create(&conn, "Explicit", None).unwrap();
    assert_eq!(
        course_promote(&conn, &c.id, "   ", None).unwrap_err().code,
        "invalid_input"
    );
    assert_eq!(
        course_promote(&conn, "nonexistent-course", "Valid Title", None)
            .unwrap_err()
            .code,
        "course_not_found"
    );
    course_delete(&mut conn, &c.id).unwrap();
    assert_eq!(
        course_promote(&conn, &c.id, "After Delete", None)
            .unwrap_err()
            .code,
        "course_not_found"
    );
}

#[tokio::test]
async fn t2_m1_10_4_read_slide_image_out_of_range_rejected() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;
    let md = dir.path().join("noslide.md");
    std::fs::write(&md, "# NoSlide\n\nText.\n").unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    assert!(material_read_slide_image(&state.db.lock().unwrap(), &state.data_dir, &m.id, 99).is_err());
}

#[test]
fn t2_m1_10_5_plan_upsert_with_unknown_material_rejected() {
    let dir = tempdir().unwrap();
    let mut conn = open_db(&dir.path().join("plan_fk.db")).unwrap();
    assert!(
        plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Bad Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: None,
                material_ids: vec!["nonexistent-mat".to_string()],
            }
        )
        .is_err()
    );
}

#[tokio::test]
async fn t5_g02_metalless_imports_preserve_file_stem_and_vision_upgrade_cleans_old_asset_dir() {
    let (dir, state, _permit) = setup_m1_sidecar_state().await;

    let txt_path = dir.path().join("my_lecture_notes.txt");
    std::fs::write(
        &txt_path,
        "Plain headingless paragraph about linear algebra and eigenvalues.\n",
    )
    .unwrap();

    let pdf_path = dir.path().join("clean_calculus_handout.pdf");
    write_pdf_with_embedded_image(&pdf_path, "Calculus Notes");

    let docx_path = dir.path().join("seminar_syllabus_notes.docx");
    let pptx_path = dir.path().join("vision_upgrade_deck.pptx");
    let original_png;
    {
        use std::io::Write as _;
        use zip::write::SimpleFileOptions;
        use zip::{CompressionMethod, ZipWriter};

        fn crc32_ieee(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFF_u32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if (crc & 1) != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }

        fn adler32(data: &[u8]) -> u32 {
            let mut s1 = 1_u32;
            let mut s2 = 0_u32;
            for &b in data {
                s1 = (s1 + u32::from(b)) % 65_521;
                s2 = (s2 + s1) % 65_521;
            }
            (s2 << 16) | s1
        }

        fn make_varied_rgb_png_64x64() -> Vec<u8> {
            let (w, h) = (64_u32, 64_u32);
            let mut raw = Vec::with_capacity(((w * 3 + 1) * h) as usize);
            for y in 0..h {
                raw.push(0); // PNG filter type 0 (None)
                for x in 0..w {
                    raw.push(((x * 37 + y * 13) % 251) as u8);
                    raw.push(((x * 19 + y * 43 + 70) % 241) as u8);
                    raw.push((((x ^ (y * 29)) + 140) % 239) as u8);
                }
            }
            assert!(raw.len() <= u16::MAX as usize);
            let len_u16 = raw.len() as u16;
            let nlen_u16 = !len_u16;
            let mut zlib_stream = Vec::with_capacity(raw.len() + 11);
            zlib_stream.extend_from_slice(&[0x78, 0x01, 0x01]);
            zlib_stream.extend_from_slice(&len_u16.to_le_bytes());
            zlib_stream.extend_from_slice(&nlen_u16.to_le_bytes());
            zlib_stream.extend_from_slice(&raw);
            zlib_stream.extend_from_slice(&adler32(&raw).to_be_bytes());

            let append_chunk = |out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]| {
                out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                let crc_start = out.len();
                out.extend_from_slice(tag);
                out.extend_from_slice(payload);
                let crc = crc32_ieee(&out[crc_start..]);
                out.extend_from_slice(&crc.to_be_bytes());
            };

            let mut png = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
            let mut ihdr = Vec::with_capacity(13);
            ihdr.extend_from_slice(&w.to_be_bytes());
            ihdr.extend_from_slice(&h.to_be_bytes());
            ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
            append_chunk(&mut png, b"IHDR", &ihdr);
            append_chunk(&mut png, b"IDAT", &zlib_stream);
            append_chunk(&mut png, b"IEND", &[]);
            png
        }

        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        // 1. Metadata-less .docx (no docProps/core.xml dc:title so file stem is preserved)
        {
            let f = std::fs::File::create(&docx_path).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("[Content_Types].xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#,
            )
            .unwrap();
            zw.start_file("_rels/.rels", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#,
            )
            .unwrap();
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>Metadata-less docx body</w:t></w:r></w:p>
  </w:body>
</w:document>"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }

        // 2. Metadata-less .pptx with 1 slide and an embedded varied-pixel 64x64 PNG
        {
            let f = std::fs::File::create(&pptx_path).unwrap();
            let mut zw = ZipWriter::new(f);
            zw.start_file("[Content_Types].xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="png" ContentType="image/png"/>
  <Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>
  <Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>
</Types>"#,
            )
            .unwrap();
            zw.start_file("ppt/presentation.xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
                xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>
</p:presentation>"#,
            )
            .unwrap();
            zw.start_file("ppt/_rels/presentation.xml.rels", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
</Relationships>"#,
            )
            .unwrap();
            zw.start_file("ppt/slides/slide1.xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:pic><p:blipFill><a:blip r:embed="rIdImg1"/></p:blipFill></p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#,
            )
            .unwrap();
            zw.start_file("ppt/slides/_rels/slide1.xml.rels", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>
</Relationships>"#,
            )
            .unwrap();
            zw.start_file("ppt/media/image1.png", opts).unwrap();
            original_png = make_varied_rgb_png_64x64();
            zw.write_all(&original_png).unwrap();
            zw.finish().unwrap();
        }
    }

    for (path, expected_stem) in [
        (&txt_path, "my_lecture_notes"),
        (&pdf_path, "clean_calculus_handout"),
        (&docx_path, "seminar_syllabus_notes"),
    ] {
        let mat = import_material(
            &state,
            path.to_string_lossy().to_string(),
            None,
            Some(false),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(mat.title, expected_stem);
        assert_ne!(mat.title, mat.id);
        let detail = material_get(&state.db.lock().unwrap(), &mat.id).unwrap();
        assert!(!detail.sections.is_empty());
        assert!(
            detail.sections.iter().all(|s| s.title != mat.id),
            "section title leaked run_id/mat.id for {expected_stem}: {:?}",
            detail.sections
        );
    }

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Vision summary" } }]
        })))
        .mount(&server)
        .await;
    {
        let mut conn = state.db.lock().unwrap();
        configure_vision_roles(
            &mut conn,
            state.secrets.as_ref(),
            &server.uri(),
            false,
            true,
            true,
        );
    }

    // The old flag cannot upgrade or discard the local source without confirmation.
    let first = import_material(
        &state,
        pptx_path.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let old_asset_dir = Path::new(&first.file_path).with_extension("");
    assert!(old_asset_dir.is_dir());
    let saved = local_page_image(&state, &first, &pptx_path, None);
    assert_eq!(std::fs::read(&saved.1).unwrap(), original_png);
    assert!(server.received_requests().await.unwrap().is_empty());

    let repeated = import_material(
        &state,
        pptx_path.to_string_lossy().to_string(),
        Some(first.course_id.clone()),
        Some(true),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(repeated.id, first.id);
    assert_eq!(repeated.sha256, first.sha256);
    assert_eq!(repeated.file_path, first.file_path);
    assert!(old_asset_dir.is_dir());
    assert_eq!(local_page_image(&state, &repeated, &pptx_path, None), saved);
    assert_eq!(std::fs::read(&saved.1).unwrap(), original_png);
    assert!(server.received_requests().await.unwrap().is_empty());
}
