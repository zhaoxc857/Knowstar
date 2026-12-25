//! Cross-stack Rust E2E suite verifying R1–R4 pure-Rust migrations:
//! - R1: `discovery::{resolve_pandoc_with_data_dir, resolve_typst_with_data_dir}` `{data_dir}/binaries` priority
//! - R2: Pure-Rust `.apkg` Anki v2 SQLite+ZIP exporter, pure-Rust non-PDF document parsers (`txt`, `md`, `docx`, `pptx`, `epub`, legacy `.doc`/`.ppt`), inline lexical reranker, and EXIF-aware `prepare_vision_image`
//! - R3: OS Native OCR (`knowstar_lib::ocr`) + `inject_pdf_ocr_pages` PDF point-space bbox scaling
//! - R4: Single-copy slimmed `sandbox_mermaid_js()` runtime availability via `export_markdown_html_with_bibliography`

use std::collections::HashMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use knowstar_lib::db::open_db;
use knowstar_lib::export::anki::{AnkiExportFormat, ExportAnkiRequest, export_anki};
use knowstar_lib::export::discovery::{
    resolve_pandoc_with_data_dir, resolve_typst_with_data_dir,
};
use knowstar_lib::export::html::export_markdown_html_with_bibliography;
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::materials::course_create;
use knowstar_lib::ocr::{
    OcrLineBlock, OcrPageOutput, PendingOcrPage, inject_pdf_ocr_pages, is_native_ocr_available,
    recognize_image_native,
};
use knowstar_lib::parsers::{parse_non_pdf_document, prepare_vision_image};
use knowstar_lib::rag::search::lexical_rerank_scores;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::AppSettings;
use knowstar_lib::sidecar::{DocSection, ParseParams, SidecarManager};
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use rusqlite::{Connection, params};
use serde_json::json;
use tempfile::tempdir;
use tokio_util::sync::CancellationToken;
use zip::ZipArchive;

fn collect_doctree_text(sections: &[DocSection], out: &mut String) {
    for sec in sections {
        out.push_str(&sec.title);
        out.push('\n');
        for blk in &sec.blocks {
            if let Some(ref t) = blk.text {
                out.push_str(t);
                out.push('\n');
            }
        }
        collect_doctree_text(&sec.children, out);
    }
}

#[tokio::test]
async fn r2_pure_rust_anki_apkg_exporter_writes_valid_collection_anki2_with_cjk_and_latex() {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let course = course_create(&conn, "高数与线性代数", None).unwrap();

    let now = 1_760_000_000_000_i64;
    for (idx, (front, back)) in [
        (
            "特征值与特征向量定义 <script>alert(1)</script>",
            "$\\det(A - \\lambda I) = 0$，且 $Ax = \\lambda x$",
        ),
        (
            "泰勒展开余项公式",
            "$f(x) = \\sum_{k=0}^n \\frac{f^{(k)}(x_0)}{k!}(x-x_0)^k + R_n(x)$",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let cid = format!("card_e2e_{idx}");
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, '[\"数学\"]', ?5, ?5)",
            params![cid, course.id, front, back, now],
        )
        .unwrap();
    }

    let http = knowstar_lib::http_client();
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http: http.clone(),
        llm: Arc::new(LlmGateway::new(http)),
        streams: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        tasks: Arc::new(Mutex::new(HashMap::<String, CancellationToken>::new())),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.4.0".to_string(),
    });

    let apkg_path = dir.path().join("nested").join("bilingual_stem.apkg");
    let res = export_anki(
        &state,
        ExportAnkiRequest {
            course_id: Some(course.id),
            material_id: None,
            plan_id: None,
            kp_id: None,
            card_ids: None,
            format: AnkiExportFormat::Apkg,
            title: None,
            deck_name: Some("高数与线性代数::第一章".to_string()),
            output_path: apkg_path.to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(res.card_count, 2);
    assert!(apkg_path.is_file());

    let zf_file = std::fs::File::open(&apkg_path).unwrap();
    let mut zip = ZipArchive::new(zf_file).unwrap();
    let mut db_bytes = Vec::new();
    zip.by_name("collection.anki2")
        .unwrap()
        .read_to_end(&mut db_bytes)
        .unwrap();
    let extracted_db = dir.path().join("extracted.anki2");
    std::fs::write(&extracted_db, &db_bytes).unwrap();

    let anki_conn = Connection::open(&extracted_db).unwrap();
    let card_count: i64 = anki_conn
        .query_row("SELECT COUNT(*) FROM cards", [], |r| r.get(0))
        .unwrap();
    assert_eq!(card_count, 2);

    let mut stmt = anki_conn.prepare("SELECT flds FROM notes").unwrap();
    let all_flds: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let joined = all_flds.join("\n");
    assert!(joined.contains("特征值与特征向量定义"));
    assert!(joined.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!joined.contains("<script>alert(1)</script>"));
    assert!(joined.contains("\\det(A - \\lambda I) = 0"));
    assert!(joined.contains("f^{(k)}(x_0)"));
}

#[test]
fn r1_r2_r3_r4_end_to_end_discovery_parsers_ocr_rerank_and_mermaid() {
    let dir = tempdir().unwrap();

    // 1. R1: `{data_dir}/binaries/` resolution priority & strict missing custom override
    let data_dir = dir.path().join("data");
    let bin_dir = data_dir.join("binaries");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let ext = std::env::consts::EXE_EXTENSION;
    let fake_pandoc = bin_dir.join(if ext.is_empty() {
        "pandoc".to_string()
    } else {
        format!("pandoc.{ext}")
    });
    let fake_typst = bin_dir.join(if ext.is_empty() {
        "typst".to_string()
    } else {
        format!("typst.{ext}")
    });
    std::fs::write(&fake_pandoc, b"fake-bin").unwrap();
    std::fs::write(&fake_typst, b"fake-bin").unwrap();

    let default_settings = AppSettings::default();
    assert_eq!(
        resolve_pandoc_with_data_dir(&default_settings, Some(dir.path()), Some(&data_dir)).unwrap(),
        fake_pandoc
    );
    assert_eq!(
        resolve_typst_with_data_dir(&default_settings, Some(dir.path()), Some(&data_dir)).unwrap(),
        fake_typst
    );

    let strict_override = AppSettings {
        pandoc_path: Some(dir.path().join("missing_pandoc").to_string_lossy().into_owned()),
        ..AppSettings::default()
    };
    assert_eq!(
        resolve_pandoc_with_data_dir(&strict_override, Some(dir.path()), Some(&data_dir))
            .unwrap_err()
            .code,
        "export_tool_missing"
    );

    // 2. R2: Pure-Rust non-PDF parsers + `prepare_vision_image` + inline `lexical_rerank_scores`
    let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../sidecar/tests/fixtures");
    for (fname, kind) in [
        ("sample.txt", "txt"),
        ("sample.md", "md"),
        ("sample.docx", "docx"),
        ("sample.epub", "epub"),
        ("sample.pptx", "pptx"),
    ] {
        let fpath = fixtures_dir.join(fname);
        assert!(fpath.is_file(), "Expected sidecar fixture {}", fpath.display());
        let slides_dir = dir.path().join(format!("slides_{kind}"));
        let dt = parse_non_pdf_document(
            &ParseParams {
                path: fpath.to_string_lossy().into_owned(),
                kind: Some(kind.to_string()),
                render_slides: Some(kind == "pptx"),
                slides_out_dir: if kind == "pptx" {
                    Some(slides_dir.to_string_lossy().into_owned())
                } else {
                    None
                },
                ..Default::default()
            },
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(dt.kind, kind);
        assert!(dt.page_count >= 1);
        let mut text = String::new();
        collect_doctree_text(&dt.sections, &mut text);
        assert!(!text.trim().is_empty(), "Empty text for {fname}");
    }

    let scores = lexical_rerank_scores(
        "特征值分解 eigenvalue",
        &[
            "无关段落：红黑树旋转平衡".to_string(),
            "矩阵的特征值分解 (eigenvalue decomposition) 定理证明".to_string(),
        ],
    );
    assert_eq!(scores.len(), 2);
    assert!(scores[1] > scores[0] && scores[1] > 0.7);

    // 3. R3: OS Native OCR + `inject_pdf_ocr_pages` point-space bbox scaling
    let ocr_png = fixtures_dir.join("ocr_sample.png");
    let prep = prepare_vision_image(&ocr_png, 1280).unwrap();
    assert!(!prep.data_base64.is_empty());

    if is_native_ocr_available() {
        let ocr_out = recognize_image_native(&ocr_png, 1).unwrap();
        assert!(
            ocr_out.text.to_ascii_uppercase().contains("KNOWSTAR")
                || ocr_out.text.to_ascii_uppercase().contains("OCR")
                || ocr_out.text.contains("机器学习")
        );
    }

    let mut pdf_dt = json!({
        "title": "Scanned",
        "kind": "pdf",
        "page_count": 1,
        "sections": [{
            "title": "Page 1",
            "level": 1,
            "page_start": 1,
            "page_end": 1,
            "blocks": [],
            "children": []
        }]
    });
    inject_pdf_ocr_pages(
        &mut pdf_dt,
        &[(
            PendingOcrPage {
                page: 1,
                image_path: ocr_png.to_string_lossy().into_owned(),
                page_width_pt: 600.0,
                page_height_pt: 800.0,
                pix_width: 1200,
                pix_height: 1600,
                replace_native_garbled: false,
            },
            OcrPageOutput {
                page: 1,
                text: "Chapter 1 Spectral Theory".to_string(),
                blocks: vec![OcrLineBlock {
                    text: "Chapter 1 Spectral Theory".to_string(),
                    bbox: [120.0, 160.0, 960.0, 240.0],
                    confidence: 0.96,
                }],
                backend: "windows_winrt",
            },
        )],
    );
    assert_eq!(pdf_dt["sections"][0]["title"], "Chapter 1 Spectral Theory");
    assert_eq!(
        pdf_dt["sections"][0]["blocks"][0]["bbox"],
        json!([60.0, 80.0, 480.0, 120.0])
    );

    // 4. R4: Offline HTML export embeds slimmed single-copy `mermaid.js`
    let html_out_path = dir.path().join("mermaid_check.html");
    let empty_chunks = HashMap::new();
    let html_res = export_markdown_html_with_bibliography(
        "Mermaid Check",
        "```mermaid\nflowchart TD\n  A --> B\n```",
        &empty_chunks,
        None,
        false,
        "zh-CN",
        &html_out_path,
        1,
        None,
    )
    .unwrap();
    assert!(html_res.bytes_written > 500_000 && html_res.bytes_written < 2_500_000);
    let html = std::fs::read_to_string(&html_out_path).unwrap();
    assert!(html.contains("language-mermaid"));
    assert!(
        html.len() > 500_000 && html.len() < 2_500_000,
        "Expected offline HTML with slimmed ~1.7 MiB Mermaid runtime (not 5.5 MiB duplicate), got {} bytes",
        html.len()
    );
}
