//! Tier 3 Cross-Feature Rust E2E Tests (T3-03, T3-04, T3-05, T3-08, T3-10, T3-12, T3-15).
//!
//! Genuine multi-feature Rust workflows exercising `knowstar_lib` + real `SidecarManager`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use knowstar_lib::db::{open_db, run_migrations};
use knowstar_lib::llm::ModelCaps;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::llm::vision_bridge::enrich_doctree_with_vision;
use knowstar_lib::materials::import::import_material;
use knowstar_lib::materials::{
    ImportEvent, StudyPlanInput, course_create, course_list, course_promote, material_delete,
    material_get, material_list, material_move_to_course, plan_list, plan_upsert,
};
use knowstar_lib::providers::{
    ProviderInput, ProviderKind, list_providers, save_fetched_models, set_model_caps,
    upsert_provider,
};
use knowstar_lib::rag::search::rag_search;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, get_settings, set_settings};
use knowstar_lib::sidecar::{DocBlock, DocSection, DocTree, SidecarManager};
use knowstar_lib::state::AppState;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn setup_state() -> (tempfile::TempDir, Arc<AppState>) {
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
    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    objects.push(b"<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_vec());
    objects.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());

    let mut img_obj = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
        rgb.len()
    )
    .into_bytes();
    img_obj.extend_from_slice(&rgb);
    img_obj.extend_from_slice(b"\nendstream");
    objects.push(img_obj);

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

#[tokio::test]
async fn t3_03_single_file_promote_and_scoped_search() {
    let (dir, state) = setup_state();
    let md = dir.path().join("standalone_promote.md");
    std::fs::write(
        &md,
        "# Single File Theory\n\nKS_T3_03_PROMOTE_TOKEN is indexed before and after promotion.\n",
    )
    .unwrap();

    // 1. Import into single-file mode (implicit course)
    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    {
        let conn = state.db.lock().unwrap();
        assert!(course_list(&conn, false).unwrap().is_empty());
        assert_eq!(material_list(&conn, None, true).unwrap().len(), 1);
    }

    // Search before promotion
    let pre_hits = rag_search(
        &state,
        "KS_T3_03_PROMOTE_TOKEN".to_string(),
        Some(mat.course_id.clone()),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert_eq!(pre_hits.len(), 1);
    assert_eq!(pre_hits[0].page_start, 1);

    // 2. Promote implicit course to explicit course
    let promoted = course_promote(
        &state.db.lock().unwrap(),
        &mat.course_id,
        "Promoted Course T3-03",
        Some("From standalone"),
    )
    .unwrap();
    assert!(!promoted.is_implicit);
    assert_eq!(promoted.id, mat.course_id);

    {
        let conn = state.db.lock().unwrap();
        let explicit = course_list(&conn, false).unwrap();
        assert_eq!(explicit.len(), 1);
        assert_eq!(explicit[0].id, promoted.id);
        assert!(material_list(&conn, None, true).unwrap().is_empty());
    }

    // 3. Course-scoped rag_search still finds the material and page citation
    let post_hits = rag_search(
        &state,
        "KS_T3_03_PROMOTE_TOKEN".to_string(),
        Some(promoted.id.clone()),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert!(!post_hits.is_empty());
    assert_eq!(post_hits[0].material_id, mat.id);
    assert_eq!(post_hits[0].course_id, promoted.id);
    assert!(post_hits[0].page_start >= 1);
}

#[tokio::test]
async fn t3_04_single_file_move_to_explicit_course() {
    let (dir, state) = setup_state();
    let course_a = course_create(&state.db.lock().unwrap(), "Course A", None).unwrap();

    let f1 = dir.path().join("a1.md");
    let f2 = dir.path().join("sf_move.md");
    std::fs::write(&f1, "# A1\n\nExisting course material.\n").unwrap();
    std::fs::write(&f2, "# Standalone\n\nKS_T3_04_MOVE_TOKEN moved into Course A.\n").unwrap();

    import_material(
        &state,
        f1.to_string_lossy().to_string(),
        Some(course_a.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();
    let sf_mat = import_material(
        &state,
        f2.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    // Before move: Course A search must NOT include sf_mat
    let before_hits = rag_search(
        &state,
        "KS_T3_04_MOVE_TOKEN".to_string(),
        Some(course_a.id.clone()),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert!(!before_hits.iter().any(|h| h.material_id == sf_mat.id));

    // Move standalone material into Course A
    {
        let mut conn = state.db.lock().unwrap();
        let moved = material_move_to_course(&mut conn, &sf_mat.id, &course_a.id).unwrap();
        assert_eq!(moved.course_id, course_a.id);
        assert!(material_list(&conn, None, true).unwrap().is_empty());
        assert_eq!(
            material_list(&conn, Some(&course_a.id), false).unwrap().len(),
            2
        );
    }

    // After move: Course A search now returns sf_mat
    let after_hits = rag_search(
        &state,
        "KS_T3_04_MOVE_TOKEN".to_string(),
        Some(course_a.id.clone()),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert!(!after_hits.is_empty());
    assert!(after_hits.iter().any(|h| h.material_id == sf_mat.id));
}

#[tokio::test]
async fn t3_05_sha256_dedup_prevents_duplicate_vision_calls() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Vision graph explanation KS_T3_05_VISION" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state) = setup_state();
    let (c1, c2) = {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "VisionMockT305".to_string(),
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
        (
            course_create(&conn, "Course 1", None).unwrap(),
            course_create(&conn, "Course 2", None).unwrap(),
        )
    };

    let pdf = dir.path().join("vision_dedup.pdf");
    write_pdf_with_embedded_image(&pdf, "Figure T3-05");

    // Neither an ordinary import nor a legacy re-import may generate a description.
    use super::m1_e2e::local_page_image;
    let label = Some("Figure T3-05");
    let m1 = import_material(
        &state,
        pdf.to_string_lossy().to_string(),
        Some(c1.id.clone()),
        None,
        |_| {},
    )
    .await
    .unwrap();
    let first = local_page_image(&state, &m1, &pdf, label);
    assert!(server.received_requests().await.unwrap().is_empty());

    // Import 2 into same Course 1 -> same-course deduplicated, 0 new HTTP calls
    let evs_same = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
    let evs_same_sink = Arc::clone(&evs_same);
    let m2_same = import_material(
        &state,
        pdf.to_string_lossy().to_string(),
        Some(c1.id.clone()),
        Some(true),
        move |e| evs_same_sink.lock().unwrap().push(e),
    )
    .await
    .unwrap();
    assert_eq!(m2_same.id, m1.id);
    assert_eq!(m2_same.sha256, m1.sha256);
    assert_eq!(m2_same.file_path, m1.file_path);
    assert_eq!(local_page_image(&state, &m2_same, &pdf, label), first);
    assert!(
        evs_same
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { .. }))
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    // Import 3 into Course 2 -> cross-course SHA-256 cache reuse, 0 new HTTP calls
    let evs_cross = Arc::new(Mutex::new(Vec::<ImportEvent>::new()));
    let evs_cross_sink = Arc::clone(&evs_cross);
    let m3_cross = import_material(
        &state,
        pdf.to_string_lossy().to_string(),
        Some(c2.id.clone()),
        Some(true),
        move |e| evs_cross_sink.lock().unwrap().push(e),
    )
    .await
    .unwrap();
    assert_ne!(m3_cross.id, m1.id);
    assert_eq!(m3_cross.course_id, c2.id);
    assert_eq!(m3_cross.sha256, m1.sha256);
    let copied = local_page_image(&state, &m3_cross, &pdf, label);
    assert_ne!(copied.1, first.1);
    assert_eq!(copied.2, first.2);
    assert_eq!(local_page_image(&state, &m1, &pdf, label), first);
    assert!(
        evs_cross
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, ImportEvent::Deduplicated { .. }))
    );
    assert!(server.received_requests().await.unwrap().is_empty());

    let c2_hits = rag_search(
        &state,
        "Figure T3-05".to_string(),
        Some(c2.id.clone()),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert!(
        c2_hits.iter().any(|h| h.material_id == m3_cross.id
            && h.snippet.contains("T3-05")
            && !h.snippet.contains("KS_T3_05_VISION")),
        "Course 2 search must return the locally indexed figure label"
    );
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn t3_08_cross_course_study_plan_scoped_search() {
    let (dir, state) = setup_state();
    let (ca, cb) = {
        let conn = state.db.lock().unwrap();
        (
            course_create(&conn, "Course A", None).unwrap(),
            course_create(&conn, "Course B", None).unwrap(),
        )
    };

    let fa1 = dir.path().join("a1.md");
    let fa2 = dir.path().join("a2.md");
    let fb1 = dir.path().join("b1.md");
    let fs1 = dir.path().join("s1.md");
    std::fs::write(&fa1, "# A1\n\nKS_XCOURSE_PLAN alpha in A1.\n").unwrap();
    std::fs::write(&fa2, "# A2\n\nKS_XCOURSE_PLAN excluded A2.\n").unwrap();
    std::fs::write(&fb1, "# B1\n\nKS_XCOURSE_PLAN beta in B1.\n").unwrap();
    std::fs::write(&fs1, "# S1\n\nKS_XCOURSE_PLAN excluded standalone.\n").unwrap();

    let ma1 = import_material(&state, fa1.to_string_lossy().to_string(), Some(ca.id.clone()), Some(false), |_| {}).await.unwrap();
    let ma2 = import_material(&state, fa2.to_string_lossy().to_string(), Some(ca.id.clone()), Some(false), |_| {}).await.unwrap();
    let mb1 = import_material(&state, fb1.to_string_lossy().to_string(), Some(cb.id.clone()), Some(false), |_| {}).await.unwrap();
    let ms1 = import_material(&state, fs1.to_string_lossy().to_string(), None, Some(false), |_| {}).await.unwrap();

    let plan = plan_upsert(
        &mut state.db.lock().unwrap(),
        StudyPlanInput {
            id: None,
            title: "Cross-Course Finals".to_string(),
            goal: Some("Cover A1 and B1".to_string()),
            deadline: None,
            course_id: None,
            material_ids: vec![ma1.id.clone(), mb1.id.clone()],
        },
    )
    .unwrap();

    let hits = rag_search(
        &state,
        "KS_XCOURSE_PLAN".to_string(),
        None,
        None,
        Some(plan.id),
        Some(10),
    )
    .await
    .unwrap();
    let hit_ids: std::collections::HashSet<String> =
        hits.into_iter().map(|h| h.material_id).collect();
    assert!(hit_ids.contains(&ma1.id));
    assert!(hit_ids.contains(&mb1.id));
    assert!(!hit_ids.contains(&ma2.id));
    assert!(!hit_ids.contains(&ms1.id));
}

#[tokio::test]
async fn t3_10_delete_material_cascades_plan_and_search() {
    let (dir, state) = setup_state();
    let md = dir.path().join("cascade_plan.md");
    std::fs::write(&md, "# Cascade\n\nKS_T3_10_CASCADE_TOKEN linked to plan.\n").unwrap();
    let m = import_material(
        &state,
        md.to_string_lossy().to_string(),
        None,
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let plan = plan_upsert(
        &mut state.db.lock().unwrap(),
        StudyPlanInput {
            id: None,
            title: "Plan With Material".to_string(),
            goal: None,
            deadline: None,
            course_id: None,
            material_ids: vec![m.id.clone()],
        },
    )
    .unwrap();
    assert_eq!(plan.material_ids, vec![m.id.clone()]);

    let pre_hits = rag_search(
        &state,
        "KS_T3_10_CASCADE_TOKEN".to_string(),
        None,
        None,
        Some(plan.id.clone()),
        Some(5),
    )
    .await
    .unwrap();
    assert_eq!(pre_hits.len(), 1);

    {
        let mut conn = state.db.lock().unwrap();
        material_delete(&mut conn, &m.id).unwrap();
        assert_eq!(material_get(&conn, &m.id).unwrap_err().code, "material_not_found");

        let chunk_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM chunk WHERE material_id = ?1", [&m.id], |r| r.get(0))
            .unwrap();
        let vec_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM chunk_vec WHERE material_id = ?1", [&m.id], |r| r.get(0))
            .unwrap();
        let pm_cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM plan_material WHERE material_id = ?1", [&m.id], |r| r.get(0))
            .unwrap();
        assert_eq!(chunk_cnt, 0);
        assert_eq!(vec_cnt, 0);
        assert_eq!(pm_cnt, 0);

        let plans = plan_list(&conn).unwrap();
        assert_eq!(plans.len(), 1);
        assert!(plans[0].material_ids.is_empty());
    }

    let post_hits = rag_search(
        &state,
        "KS_T3_10_CASCADE_TOKEN".to_string(),
        None,
        None,
        Some(plan.id),
        Some(5),
    )
    .await
    .unwrap();
    assert!(post_hits.is_empty());
}

#[tokio::test]
async fn t3_12_model_caps_override_enables_direct_vision() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "choices": [{ "message": { "content": "Override direct vision ok" } }]
        })))
        .mount(&server)
        .await;

    let (dir, state) = setup_state();
    let prov_id = {
        let mut conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "CapOverrideMock".to_string(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: server.uri(),
                api_key: Some("sk-cap".to_string()),
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov.id, &["custom-main".to_string()]).unwrap();
        set_model_caps(
            &conn,
            &prov.id,
            "custom-main",
            &ModelCaps {
                vision: false,
                json: true,
                tools: false,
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
                model: "custom-main".to_string(),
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
        prov.id
    };

    let img = dir.path().join("diagram.png");
    std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
    let make_tree = || DocTree {
        title: "CapDoc".to_string(),
        kind: "pdf".to_string(),
        lang: Some("en".to_string()),
        page_count: 1,
        warnings: vec![],
        sections: vec![DocSection {
            title: "Fig".to_string(),
            level: 1,
            page_start: 1,
            page_end: 1,
            blocks: vec![DocBlock {
                block_type: "image".to_string(),
                text: None,
                page: 1,
                bbox: None,
                source: Some("native".to_string()),
                image_path: Some(img.to_string_lossy().to_string()),
                slide_image_path: None,
            }],
            children: vec![],
        }],
    };

    // 1. Before override: vision=false -> skipped, 0 HTTP calls
    let mut tree_before = make_tree();
    let out_before = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut tree_before,
        true,
        |_, _| {},
    )
    .await;
    assert!(!out_before.vision_used);
    assert_eq!(out_before.vision_skipped_reason.as_deref(), Some("no_vision_model"));
    assert_eq!(server.received_requests().await.unwrap().len(), 0);

    // 2. Override capability to vision=true & re-fetch models (user_edited must survive)
    {
        let mut conn = state.db.lock().unwrap();
        set_model_caps(
            &conn,
            &prov_id,
            "custom-main",
            &ModelCaps {
                vision: true,
                json: true,
                tools: false,
                reasoning: false,
                context_window: None,
            },
        )
        .unwrap();
        save_fetched_models(&mut conn, &prov_id, &["custom-main".to_string()]).unwrap();
        let providers = list_providers(&conn, state.secrets.as_ref()).unwrap();
        assert!(providers[0].models[0].caps.vision);
    }

    // 3. Re-run vision bridge -> direct vision call succeeds
    let mut tree_after = make_tree();
    let out_after = enrich_doctree_with_vision(
        &state.llm,
        &state.db,
        state.secrets.as_ref(),
        &mut tree_after,
        true,
        |_, _| {},
    )
    .await;
    assert!(out_after.vision_used);
    assert!(out_after.vision_skipped_reason.is_none());
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        tree_after.sections[0].blocks[0].text.as_deref(),
        Some("Override direct vision ok")
    );
}

#[tokio::test]
async fn t3_15_m0_playground_and_m1_import_db_coexistence() {
    let (dir, state) = setup_state();
    let prov_id = {
        let conn = state.db.lock().unwrap();
        let prov = upsert_provider(
            &conn,
            state.secrets.as_ref(),
            ProviderInput {
                id: None,
                name: "CoexistProvider".to_string(),
                kind: ProviderKind::Deepseek,
                base_url: "https://api.deepseek.com".to_string(),
                api_key: Some("sk-coexist".to_string()),
            },
        )
        .unwrap();
        let mut roles = HashMap::new();
        roles.insert(
            ModelRole::Main,
            ModelRef {
                provider_id: prov.id.clone(),
                model: "deepseek-chat".to_string(),
            },
        );
        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("zh-CN".to_string()),
                theme: Theme::Dark,
                roles,
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();
        prov.id
    };

    let course = course_create(&state.db.lock().unwrap(), "Coexist Course", None).unwrap();
    let md = dir.path().join("coexist.md");
    std::fs::write(&md, "# Coexist\n\nKS_T3_15_COEXISTENCE\n").unwrap();
    let mat = import_material(
        &state,
        md.to_string_lossy().to_string(),
        Some(course.id.clone()),
        Some(false),
        |_| {},
    )
    .await
    .unwrap();

    let plan = plan_upsert(
        &mut state.db.lock().unwrap(),
        StudyPlanInput {
            id: None,
            title: "Coexist Plan".to_string(),
            goal: None,
            deadline: None,
            course_id: Some(course.id.clone()),
            material_ids: vec![mat.id.clone()],
        },
    )
    .unwrap();

    // Re-running migrations must keep both M0 and M1 state intact
    {
        let mut conn = state.db.lock().unwrap();
        run_migrations(&mut conn).unwrap();
        let settings = get_settings(&conn).unwrap();
        assert_eq!(settings.theme, Theme::Dark);
        assert_eq!(settings.ui_lang, "en-US");
        let providers = list_providers(&conn, state.secrets.as_ref()).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, prov_id);
        assert!(providers[0].has_key);
        assert_eq!(
            state.secrets.get(&prov_id).unwrap().as_deref(),
            Some("sk-coexist")
        );
        assert_eq!(course_list(&conn, false).unwrap().len(), 1);
        assert_eq!(plan_list(&conn).unwrap()[0].id, plan.id);
    }

    let hits = rag_search(
        &state,
        "KS_T3_15_COEXISTENCE".to_string(),
        Some(course.id),
        None,
        None,
        Some(5),
    )
    .await
    .unwrap();
    assert_eq!(hits.len(), 1);
}
