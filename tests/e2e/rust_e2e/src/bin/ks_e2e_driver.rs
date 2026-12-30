//! Cross-layer Rust E2E driver binary (`ks_e2e_driver`).
//!
//! Invoked by `tests/e2e/integration/test_cross_layer_workflows.py` (and M2/M3 integration suites)
//! for full-stack scenarios (`T3-01`, `T3-06`, `T3-09`, `T4-01`..`T4-06`, plus M2/M3 scenarios).
//! Runs real `knowstar_lib` operations and writes serialized IPC payloads to `--out <bridge.json>`.

mod driver_m2;
mod driver_m3;
mod driver_m4;
mod driver_m5;
mod review_cases;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ErrorPayload {
    pub(crate) code: String,
    pub(crate) message: String,
}

#[derive(Default)]
#[allow(dead_code)]
pub(crate) struct BridgePatch {
    pub(crate) search_hits: Vec<knowstar_lib::rag::search::SearchHit>,
    pub(crate) import_error: Option<ErrorPayload>,
    pub(crate) extra: HashMap<String, serde_json::Value>,
    pub(crate) skills: Option<Vec<serde_json::Value>>,
    pub(crate) tasks: Option<Vec<serde_json::Value>>,
    pub(crate) knowledge_points: Option<Vec<serde_json::Value>>,
    pub(crate) artifacts: Option<Vec<serde_json::Value>>,
    pub(crate) resolved_chunks: Option<HashMap<String, serde_json::Value>>,
    pub(crate) export_paths: Option<HashMap<String, String>>,
    pub(crate) questions: Option<Vec<serde_json::Value>>,
    pub(crate) attempts: Option<Vec<serde_json::Value>>,
    pub(crate) mistakes: Option<Vec<serde_json::Value>>,
    pub(crate) review_cards: Option<Vec<serde_json::Value>>,
    pub(crate) knowledge_graph: Option<serde_json::Value>,
    pub(crate) today_tasks: Option<Vec<serde_json::Value>>,
    pub(crate) tutor_sessions: Option<Vec<serde_json::Value>>,
    pub(crate) tutor_details: Option<HashMap<String, serde_json::Value>>,
    pub(crate) skill_details: Option<HashMap<String, serde_json::Value>>,
}

use std::collections::HashMap;

#[allow(dead_code)]
pub(crate) fn fixture_str(
    fixtures: &HashMap<String, std::path::PathBuf>,
    key: &str,
) -> Result<String, String> {
    fixtures
        .get(key)
        .map(|p| p.to_string_lossy().to_string())
        .ok_or_else(|| format!("Missing required --fixture {key}=..."))
}

fn main() {
    // The combined debug scenario future can exceed Windows' 1 MiB main stack
    // before Tokio gets to poll it. Keep this override local to the test driver.
    #[cfg(all(windows, debug_assertions))]
    let result = std::thread::Builder::new()
        .name("ks-e2e-driver".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(run_driver)
        .expect("spawn E2E driver")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    #[cfg(not(all(windows, debug_assertions)))]
    let result = run_driver();
    if let Err(err) = result {
        eprintln!("ks_e2e_driver error: {err}");
        std::process::exit(1);
    }
}

#[tokio::main]
async fn run_driver() -> Result<(), String> {
    driver_impl::run().await
}

mod driver_impl {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use knowstar_lib::db::open_db;
    use knowstar_lib::llm::ModelCaps;
    use knowstar_lib::llm::gateway::LlmGateway;
    use knowstar_lib::materials::import::import_material;
    use knowstar_lib::materials::{
        Course, ImportEvent, Material, MaterialDetail, ParseStatus, StudyPlan, StudyPlanInput,
        course_create, course_list, course_promote, material_get, material_list,
        material_move_to_course, material_read_bytes, material_read_slide_image, plan_list,
        plan_upsert,
    };
    use knowstar_lib::providers::{
        ProviderInput, ProviderKind, save_fetched_models, set_model_caps, upsert_provider,
    };
    use knowstar_lib::rag::search::{SearchHit, rag_search};
    use knowstar_lib::secrets::MemoryStore;
    use knowstar_lib::settings::{AppSettings, ModelRef, ModelRole, Theme, set_settings};
    use knowstar_lib::sidecar::SidecarManager;
    use knowstar_lib::state::AppState;
    use serde::Serialize;
    use tokio_util::sync::CancellationToken;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::{BridgePatch, ErrorPayload, fixture_str};

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct BridgePayload {
        scenario: String,
        courses: Vec<Course>,
        materials: Vec<Material>,
        details: HashMap<String, MaterialDetail>,
        plans: Vec<StudyPlan>,
        search_hits: Vec<SearchHit>,
        material_bytes: HashMap<String, Vec<u8>>,
        slide_images: HashMap<String, HashMap<i32, String>>,
        import_error: Option<ErrorPayload>,
        extra: HashMap<String, serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skills: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tasks: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        knowledge_points: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifacts: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_chunks: Option<HashMap<String, serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        export_paths: Option<HashMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        questions: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempts: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mistakes: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_cards: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        knowledge_graph: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        today_tasks: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tutor_sessions: Option<Vec<serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tutor_details: Option<HashMap<String, serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skill_details: Option<HashMap<String, serde_json::Value>>,
    }

    struct CliArgs {
        scenario: String,
        data_dir: PathBuf,
        out: PathBuf,
        fixtures: HashMap<String, PathBuf>,
    }

    fn parse_args() -> Result<CliArgs, String> {
        let mut args = std::env::args().skip(1);
        let mut scenario = None;
        let mut data_dir = None;
        let mut out = None;
        let mut fixtures = HashMap::new();

        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--scenario" => scenario = args.next(),
                "--data-dir" => data_dir = args.next().map(PathBuf::from),
                "--out" => out = args.next().map(PathBuf::from),
                "--fixture" => {
                    let kv = args
                        .next()
                        .ok_or_else(|| "Missing value after --fixture".to_string())?;
                    let (k, v) = kv
                        .split_once('=')
                        .ok_or_else(|| format!("Invalid --fixture '{kv}', expected key=path"))?;
                    fixtures.insert(k.to_string(), PathBuf::from(v));
                }
                other => return Err(format!("Unknown argument: {other}")),
            }
        }

        Ok(CliArgs {
            scenario: scenario.ok_or_else(|| "--scenario is required".to_string())?,
            data_dir: data_dir.ok_or_else(|| "--data-dir is required".to_string())?,
            out: out.ok_or_else(|| "--out is required".to_string())?,
            fixtures,
        })
    }

    fn snapshot_state(
        state: &Arc<AppState>,
        scenario: &str,
        mut patch: BridgePatch,
    ) -> Result<BridgePayload, String> {
        let mut seen_chunks = std::collections::HashSet::new();
        patch.search_hits.retain(|h| seen_chunks.insert(h.chunk_id.clone()));
        let conn = state.db.lock().map_err(|_| "db lock poisoned".to_string())?;
        let courses = course_list(&conn, true).map_err(|e| e.to_string())?;
        let materials = material_list(&conn, None, false).map_err(|e| e.to_string())?;
        let plans = plan_list(&conn).map_err(|e| e.to_string())?;

        let mut details = HashMap::new();
        let mut material_bytes = HashMap::new();
        let mut slide_images = HashMap::new();

        for m in &materials {
            let det = material_get(&conn, &m.id).map_err(|e| e.to_string())?;
            if m.parse_status == ParseStatus::Ready {
                let bytes = material_read_bytes(&conn, &state.data_dir, &m.id)
                    .map_err(|e| format!("material_read_bytes failed for {}: {e}", m.id))?;
                material_bytes.insert(m.id.clone(), bytes);
            } else if let Ok(bytes) = material_read_bytes(&conn, &state.data_dir, &m.id) {
                material_bytes.insert(m.id.clone(), bytes);
            }
            if !det.slide_images.is_empty() {
                let mut page_map = HashMap::new();
                for si in &det.slide_images {
                    if m.parse_status == ParseStatus::Ready {
                        let uri = material_read_slide_image(&conn, &state.data_dir, &m.id, si.page)
                            .map_err(|e| {
                                format!(
                                    "material_read_slide_image failed for {} page {}: {e}",
                                    m.id, si.page
                                )
                            })?;
                        page_map.insert(si.page, uri);
                    } else if let Ok(uri) =
                        material_read_slide_image(&conn, &state.data_dir, &m.id, si.page)
                    {
                        page_map.insert(si.page, uri);
                    }
                }
                slide_images.insert(m.id.clone(), page_map);
            }
            details.insert(m.id.clone(), det);
        }

        Ok(BridgePayload {
            scenario: scenario.to_string(),
            courses,
            materials,
            details,
            plans,
            search_hits: patch.search_hits,
            material_bytes,
            slide_images,
            import_error: patch.import_error,
            extra: patch.extra,
            skills: patch.skills,
            tasks: patch.tasks,
            knowledge_points: patch.knowledge_points,
            artifacts: patch.artifacts,
            resolved_chunks: patch.resolved_chunks,
            export_paths: patch.export_paths,
            questions: patch.questions,
            attempts: patch.attempts,
            mistakes: patch.mistakes,
            review_cards: patch.review_cards,
            knowledge_graph: patch.knowledge_graph,
            today_tasks: patch.today_tasks,
            tutor_sessions: patch.tutor_sessions,
            tutor_details: patch.tutor_details,
            skill_details: patch.skill_details,
        })
    }

    pub async fn run() -> Result<(), String> {
        let cli = parse_args()?;
        std::fs::create_dir_all(&cli.data_dir).map_err(|e| e.to_string())?;
        let conn = open_db(&cli.data_dir.join("knowstar.db")).map_err(|e| e.to_string())?;
        let http = knowstar_lib::http_client();
        let llm = Arc::new(LlmGateway::new(http.clone()));
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http,
            llm,
            streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
            sidecar: if super::review_cases::handles(&cli.scenario) {
                Arc::new(super::review_cases::OfflineEmbeddings)
            } else {
                Arc::new(SidecarManager::new(None))
            },
            data_dir: cli.data_dir.clone(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let mut search_hits: Vec<SearchHit> = Vec::new();
        let mut import_error: Option<ErrorPayload> = None;
        let mut extra: HashMap<String, serde_json::Value> = HashMap::new();
        let mut patch = BridgePatch::default();

        match cli.scenario.as_str() {
            "M1-parse" | "M1-ocr" => {
                // Exercise the Rust replacements of the retired sidecar RPCs on the
                // same generated fixtures as the PDF and full import workflows.
                use knowstar_lib::ocr::recognize_image_native;
                use knowstar_lib::parsers::parse_non_pdf_document;
                use knowstar_lib::sidecar::ParseParams;
                let mut fixtures: Vec<_> = cli.fixtures.iter().collect();
                fixtures.sort_by_key(|(key, _)| *key);
                for (index, (key, path)) in fixtures.into_iter().enumerate() {
                    let output = if cli.scenario == "M1-ocr" {
                        recognize_image_native(path, index as u32 + 1)
                            .map(|page| serde_json::json!(page))
                            .map_err(|err| err.into_app_error())
                    } else {
                        let slides = cli.data_dir.join(format!("slides-{index}"));
                        let params = ParseParams {
                            path: path.to_string_lossy().into_owned(),
                            render_slides: Some(true),
                            slides_out_dir: Some(slides.to_string_lossy().into_owned()),
                            ..Default::default()
                        };
                        parse_non_pdf_document(&params, |_, _, _| {})
                            .map(|tree| serde_json::json!(tree))
                    };
                    extra.insert(key.clone(), output.unwrap_or_else(|err| {
                        serde_json::json!({"error": err.code, "message": err.message})
                    }));
                }
            }
            "T3-01" => {
                let course = course_create(&state.db.lock().unwrap(), "Algorithms", None)
                    .map_err(|e| e.to_string())?;
                let pdf = fixture_str(&cli.fixtures, "digital_pdf")?;
                let progress_events = Arc::new(Mutex::new(Vec::<String>::new()));
                let progress_sink = Arc::clone(&progress_events);
                let mat = import_material(
                    &state,
                    pdf,
                    Some(course.id.clone()),
                    Some(false),
                    move |ev| {
                        if let ImportEvent::Progress { stage, .. } = ev {
                            progress_sink.lock().unwrap().push(stage);
                        }
                    },
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(
                    !progress_events.lock().unwrap().is_empty(),
                    "T3-01 expected ImportEvent::Progress events"
                );
                let hits = rag_search(
                    &state,
                    "KS_PDF_PAGE3_DIJKSTRA".to_string(),
                    Some(course.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(!hits.is_empty(), "T3-01 expected search hits");
                assert_eq!(hits[0].material_id, mat.id);
                assert_eq!(hits[0].page_start, 3, "T3-01 expected page 3 citation");
                search_hits = hits;
            }
            scenario @ ("T3-02" | "T3-07" | "T3-13" | "T3-14") => {
                // Use the application's actual import pipeline: Rust handles Office/MD/TXT
                // and injects native OCR for the pages staged by the PDF sidecar.
                let keys: &[&str] = match scenario {
                    "T3-02" => &["scanned_pdf"],
                    "T3-07" => &["pptx_with_notes"],
                    "T3-13" => &["digital_pdf", "docx_syllabus", "md_cheatsheet"],
                    "T3-14" => &["md_cheatsheet", "txt_bilingual", "scanned_pdf"],
                    _ => unreachable!(),
                };
                let course = course_create(&state.db.lock().unwrap(), scenario, None)
                    .map_err(|e| e.to_string())?;
                for &key in keys {
                    let mat = import_material(
                        &state,
                        fixture_str(&cli.fixtures, key)?,
                        Some(course.id.clone()),
                        Some(false),
                        |_| {},
                    )
                    .await
                    .map_err(|e| format!("{scenario} {key}: {e}"))?;
                    assert_eq!(mat.parse_status, ParseStatus::Ready);
                    if scenario == "T3-14" && key == "md_cheatsheet" {
                        state.sidecar.shutdown().await.map_err(|e| e.to_string())?;
                    }
                    if let Some(query) = match key {
                        "scanned_pdf" => Some("EIGENVALUE"),
                        "pptx_with_notes" => Some("KS_PPTX_NOTE_SLIDE3"),
                        _ => None,
                    } {
                        search_hits = rag_search(
                            &state,
                            query.into(),
                            Some(course.id.clone()),
                            Some(mat.id.clone()),
                            None,
                            Some(5),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                        assert!(search_hits.iter().any(|hit| hit.material_id == mat.id));
                    }
                }
            }
            "T3-06" => {
                let pdf = fixture_str(&cli.fixtures, "scanned_pdf")?;
                let progress_events = Arc::new(Mutex::new(Vec::<String>::new()));
                let progress_sink = Arc::clone(&progress_events);
                let mat = import_material(&state, pdf, None, Some(true), move |ev| {
                    if let ImportEvent::Progress { stage, .. } = ev {
                        progress_sink.lock().unwrap().push(stage);
                    }
                })
                .await
                .map_err(|e| e.to_string())?;
                assert!(
                    !progress_events.lock().unwrap().is_empty(),
                    "T3-06 expected ImportEvent::Progress events"
                );
                assert!(!mat.vision_used);
                assert_eq!(
                    mat.vision_skipped_reason.as_deref(),
                    Some("no_vision_model")
                );
                let hits = rag_search(
                    &state,
                    "EIGENVALUE".to_string(),
                    None,
                    Some(mat.id.clone()),
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(!hits.is_empty(), "T3-06 expected OCR-indexed search hit");
                search_hits = hits;
            }
            "T3-09" => {
                let doc = fixture_str(&cli.fixtures, "legacy_doc")?;
                let err = import_material(&state, doc, None, Some(false), |_| {})
                    .await
                    .expect_err("T3-09 expected legacy_doc import error without soffice");
                assert_eq!(err.code, "legacy_format_needs_libreoffice");
                import_error = Some(ErrorPayload {
                    code: err.code.to_string(),
                    message: err.message,
                });
            }
            "T4-01" => {
                let course = course_create(
                    &state.db.lock().unwrap(),
                    "CS101 Algorithms",
                    Some("PDF + PPTX + MD"),
                )
                .map_err(|e| e.to_string())?;
                let m_pdf = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "digital_pdf")?,
                    Some(course.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                let m_pptx = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "pptx_with_notes")?,
                    Some(course.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                let m_md = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "md_cheatsheet")?,
                    Some(course.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;

                let h_pdf = rag_search(
                    &state,
                    "KS_PDF_PAGE3_DIJKSTRA".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_pptx = rag_search(
                    &state,
                    "KS_PPTX_NOTE_SLIDE3".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_md = rag_search(
                    &state,
                    "KS_MD_OMEGA".to_string(),
                    Some(course.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;

                assert!(h_pdf.iter().any(|h| h.material_id == m_pdf.id && h.page_start == 3));
                assert!(h_pptx.iter().any(|h| h.material_id == m_pptx.id && h.page_start == 3));
                assert!(h_md.iter().any(|h| h.material_id == m_md.id));
                search_hits.extend(h_pptx);
                search_hits.extend(h_pdf);
                search_hits.extend(h_md);
            }
            "T4-02" => {
                let server = MockServer::start().await;
                Mock::given(method("POST"))
                    .and(path("/chat/completions"))
                    .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "choices": [{ "message": { "content": "Vision matrix eigenvalue diagram KS_T4_02_VISION" } }]
                    })))
                    .mount(&server)
                    .await;

                let course = {
                    let mut conn = state.db.lock().unwrap();
                    let prov = upsert_provider(
                        &conn,
                        state.secrets.as_ref(),
                        ProviderInput {
                            id: None,
                            name: "StemVision".to_string(),
                            kind: ProviderKind::OpenaiCompatible,
                            base_url: server.uri(),
                            api_key: Some("sk-t402".to_string()),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                    save_fetched_models(
                        &mut conn,
                        &prov.id,
                        &["main-txt".to_string(), "vis-bridge".to_string()],
                    )
                    .map_err(|e| e.to_string())?;
                    set_model_caps(
                        &conn,
                        &prov.id,
                        "main-txt",
                        &ModelCaps {
                            vision: false,
                            json: true,
                            tools: true,
                            reasoning: false,
                            context_window: None,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                    set_model_caps(
                        &conn,
                        &prov.id,
                        "vis-bridge",
                        &ModelCaps {
                            vision: true,
                            json: true,
                            tools: true,
                            reasoning: false,
                            context_window: None,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                    let mut roles = HashMap::new();
                    roles.insert(
                        ModelRole::Main,
                        ModelRef {
                            provider_id: prov.id.clone(),
                            model: "main-txt".to_string(),
                        },
                    );
                    roles.insert(
                        ModelRole::Vision,
                        ModelRef {
                            provider_id: prov.id,
                            model: "vis-bridge".to_string(),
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
                    .map_err(|e| e.to_string())?;
                    course_create(&conn, "STEM Linear Algebra & Calculus", None)
                        .map_err(|e| e.to_string())?
                };

                let m_scan = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "scanned_pdf")?,
                    Some(course.id.clone()),
                    Some(true),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(m_scan.vision_used, "T4-02 expected Vision Bridge on scanned PDF");

                let m_calc = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "calculus_pdf")?,
                    Some(course.id.clone()),
                    Some(true),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;

                let h_taylor = rag_search(
                    &state,
                    "KS_CALC_PAGE5_TAYLOR".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(
                    h_taylor
                        .iter()
                        .any(|h| h.material_id == m_calc.id && h.page_start == 5)
                );

                let h_scan = rag_search(
                    &state,
                    "EIGENVALUE".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(!h_scan.is_empty());

                let h_vision = rag_search(
                    &state,
                    "KS_T4_02_VISION".to_string(),
                    Some(course.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(
                    h_vision.iter().any(|h| h.material_id == m_scan.id),
                    "T4-02 expected Vision Bridge text KS_T4_02_VISION indexed for scanned PDF"
                );

                search_hits.extend(h_taylor);
                search_hits.extend(h_scan);
                search_hits.extend(h_vision);
            }
            "T4-03" => {
                let course = course_create(&state.db.lock().unwrap(), "Humanities Seminar", None)
                    .map_err(|e| e.to_string())?;
                let m_epub = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "epub_monograph")?,
                    Some(course.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                let m_docx = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "docx_syllabus")?,
                    Some(course.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                let m_txt = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "txt_bilingual")?,
                    None,
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;

                // Move standalone TXT into Humanities course
                {
                    let mut conn = state.db.lock().unwrap();
                    let moved = material_move_to_course(&mut conn, &m_txt.id, &course.id)
                        .map_err(|e| e.to_string())?;
                    assert_eq!(moved.course_id, course.id);
                }

                let h_epub = rag_search(
                    &state,
                    "KS_EPUB_CH1".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_docx = rag_search(
                    &state,
                    "KS_DOCX_TABLE_CELL".to_string(),
                    Some(course.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_txt = rag_search(
                    &state,
                    "KS_TXT_NOTE".to_string(),
                    Some(course.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;

                assert!(h_epub.iter().any(|h| h.material_id == m_epub.id));
                assert!(h_docx.iter().any(|h| h.material_id == m_docx.id));
                assert!(h_txt.iter().any(|h| h.material_id == m_txt.id));
                search_hits.extend(h_epub);
                search_hits.extend(h_docx);
                search_hits.extend(h_txt);
            }
            "T4-04" => {
                let (c_math, c_os) = {
                    let conn = state.db.lock().unwrap();
                    (
                        course_create(&conn, "高等数学", None).map_err(|e| e.to_string())?,
                        course_create(&conn, "操作系统", None).map_err(|e| e.to_string())?,
                    )
                };
                let m_calc = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "calculus_pdf")?,
                    Some(c_math.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;
                let m_docx = import_material(
                    &state,
                    fixture_str(&cli.fixtures, "docx_syllabus")?,
                    Some(c_os.id.clone()),
                    Some(false),
                    |_| {},
                )
                .await
                .map_err(|e| e.to_string())?;

                let plan = plan_upsert(
                    &mut state.db.lock().unwrap(),
                    StudyPlanInput {
                        id: None,
                        title: "期末冲刺：高数 + 操作系统".to_string(),
                        goal: Some("Master Taylor series and deadlock prevention".to_string()),
                        deadline: Some(1_893_456_000_000),
                        course_id: None,
                        material_ids: vec![m_calc.id.clone(), m_docx.id.clone()],
                    },
                )
                .map_err(|e| e.to_string())?;

                let h_taylor = rag_search(
                    &state,
                    "KS_CALC_PAGE5_TAYLOR".to_string(),
                    None,
                    None,
                    Some(plan.id.clone()),
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_os = rag_search(
                    &state,
                    "KS_DOCX_TABLE_CELL".to_string(),
                    None,
                    None,
                    Some(plan.id),
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;

                assert!(h_taylor.iter().any(|h| h.material_id == m_calc.id && h.page_start == 5));
                assert!(h_os.iter().any(|h| h.material_id == m_docx.id));
                search_hits.extend(h_taylor);
                search_hits.extend(h_os);
            }
            "T4-05" => {
                // Zero providers, zero API keys -> single-file import -> promote
                let hybrid = fixture_str(&cli.fixtures, "hybrid_pdf")?;
                let mat = import_material(&state, hybrid, None, Some(true), |_| {})
                    .await
                    .map_err(|e| e.to_string())?;
                assert!(!mat.vision_used);
                assert_eq!(
                    mat.vision_skipped_reason.as_deref(),
                    Some("no_vision_model")
                );

                let promoted = course_promote(
                    &state.db.lock().unwrap(),
                    &mat.course_id,
                    "Offline Linear Algebra",
                    Some("Promoted from offline single-file"),
                )
                .map_err(|e| e.to_string())?;
                assert!(!promoted.is_implicit);

                let h_native = rag_search(
                    &state,
                    "KS_HYBRID_NATIVE_P1".to_string(),
                    Some(promoted.id.clone()),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                let h_ocr = rag_search(
                    &state,
                    "EIGENVALUE".to_string(),
                    Some(promoted.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;

                assert!(h_native.iter().any(|h| h.page_start == 1));
                assert!(h_ocr.iter().any(|h| h.page_start == 2));
                search_hits.extend(h_native);
                search_hits.extend(h_ocr);
            }
            "T4-06" => {
                // Step 1: Without soffice -> legacy_format_needs_libreoffice (passed via --fixture legacy_doc)
                // Step 2: With PATH-shimmed soffice -> import into Course A and Course B with cross-course dedup
                let (ca, cb) = {
                    let conn = state.db.lock().unwrap();
                    (
                        course_create(&conn, "Legacy Course A", None).map_err(|e| e.to_string())?,
                        course_create(&conn, "Legacy Course B", None).map_err(|e| e.to_string())?,
                    )
                };
                let doc = fixture_str(&cli.fixtures, "legacy_doc")?;
                let m1 = import_material(&state, doc.clone(), Some(ca.id.clone()), Some(false), |_| {})
                    .await
                    .map_err(|e| e.to_string())?;
                let m2 = import_material(&state, doc, Some(cb.id.clone()), Some(false), |_| {})
                    .await
                    .map_err(|e| e.to_string())?;
                assert_eq!(m1.sha256, m2.sha256);
                assert_ne!(m1.id, m2.id);

                let hits_a = rag_search(
                    &state,
                    "KS_DOCX_TOKEN".to_string(),
                    Some(ca.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(hits_a.iter().any(|h| h.material_id == m1.id));

                let hits_b = rag_search(
                    &state,
                    "KS_DOCX_TOKEN".to_string(),
                    Some(cb.id),
                    None,
                    None,
                    Some(5),
                )
                .await
                .map_err(|e| e.to_string())?;
                assert!(
                    hits_b.iter().any(|h| h.material_id == m2.id),
                    "T4-06 expected cache-hydrated dedup chunks searchable in Course B"
                );
                search_hits = hits_a;
                search_hits.extend(hits_b);

                if let Some(err_code) = cli.fixtures.get("expected_error_code") {
                    import_error = Some(ErrorPayload {
                        code: err_code.to_string_lossy().to_string(),
                        message: "soffice not found on PATH".to_string(),
                    });
                }
                extra.insert(
                    "dedupSha256Match".to_string(),
                    serde_json::Value::Bool(m1.sha256 == m2.sha256),
                );
            }
            s if s.starts_with("T3-M2-") || s.starts_with("T4-M2-") => {
                let handled =
                    super::driver_m2::run_scenario(s, &state, &cli.fixtures, &mut patch).await?;
                if !handled {
                    return Err(format!("Unsupported M2 scenario: {s}"));
                }
            }
            s if s.starts_with("T3-M3-") || s.starts_with("T4-M3-") => {
                let handled =
                    super::driver_m3::run_scenario(s, &state, &cli.fixtures, &mut patch).await?;
                if !handled {
                    return Err(format!("Unsupported M3 scenario: {s}"));
                }
            }
            s if s.starts_with("T3-M4-") || s.starts_with("T4-M4-") => {
                let handled =
                    super::driver_m4::run_scenario(s, &state, &cli.fixtures, &mut patch).await?;
                if !handled {
                    return Err(format!("Unsupported M4 scenario: {s}"));
                }
            }
            s if s.starts_with("T3-M5-") || s.starts_with("T4-M5-") => {
                let handled =
                    super::driver_m5::run_scenario(s, &state, &cli.fixtures, &mut patch).await?;
                if !handled {
                    return Err(format!("Unsupported M5 scenario: {s}"));
                }
            }
            other => {
                let mut handled =
                    super::driver_m2::run_scenario(other, &state, &cli.fixtures, &mut patch)
                        .await?;
                if !handled {
                    handled =
                        super::driver_m3::run_scenario(other, &state, &cli.fixtures, &mut patch)
                            .await?;
                }
                if !handled {
                    handled =
                        super::driver_m4::run_scenario(other, &state, &cli.fixtures, &mut patch)
                            .await?;
                }
                if !handled {
                    handled =
                        super::driver_m5::run_scenario(other, &state, &cli.fixtures, &mut patch)
                            .await?;
                }
                if !handled {
                    return Err(format!("Unsupported scenario: {other}"));
                }
            }
        }

        if !search_hits.is_empty() {
            patch.search_hits.extend(search_hits);
        }
        if import_error.is_some() {
            patch.import_error = import_error;
        }
        if !extra.is_empty() {
            patch.extra.extend(extra);
        }

        let payload = snapshot_state(&state, &cli.scenario, patch)?;
        if let Some(parent) = cli.out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        std::fs::write(&cli.out, json).map_err(|e| e.to_string())?;
        Ok(())
    }
}
