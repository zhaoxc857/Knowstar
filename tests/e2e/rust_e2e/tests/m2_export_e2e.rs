//! M2-D Rust E2E Tests: Markdown Export (M2-12), DOCX Export (M2-13),
//! PDF Export via Pandoc + Typst (M2-14), and Binary Discovery & IPC Contracts (M2-15).
//!
//! Every test invokes the real `knowstar_lib::export` APIs (`export_artifact`,
//! `export_check_tools`, `discovery::{check_tools, resolve_pandoc, resolve_typst}`,
//! `ExportFormat`, `ExportArtifactRequest`, `ExportResult`, `ExportToolsStatus`)
//! against SQLite-persisted courses, materials, sections, chunks, and artifacts.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use knowstar_lib::db::{now_millis, open_db};
use knowstar_lib::error::AppError;
use knowstar_lib::export::discovery::{check_tools, resolve_pandoc, resolve_typst};
use knowstar_lib::export::{
    ExportArtifactRequest, ExportFormat, ExportResult, ExportToolsStatus, export_artifact,
    export_check_tools,
};
use knowstar_lib::llm::gateway::{LlmGateway, RetryConfig};
use knowstar_lib::llm::transport::DirectHttpTransport;
use knowstar_lib::materials::course_create;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::settings::{AppSettings, set_settings};
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::skills::seed_builtin_skills;
use knowstar_lib::state::AppState;
use knowstar_lib::tasks::artifact_delete;
use rusqlite::params;
use tempfile::tempdir;
use uuid::Uuid;
use zip::ZipArchive;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .canonicalize()
        .expect("repo root should resolve")
}

fn src_tauri_dir() -> PathBuf {
    repo_root().join("apps").join("desktop").join("src-tauri")
}

fn setup_m2d_state() -> (tempfile::TempDir, Arc<AppState>) {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("app_data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let conn = open_db(&data_dir.join("knowstar.db")).unwrap();
    seed_builtin_skills(&conn).unwrap();
    let http = knowstar_lib::http_client();
    let llm = Arc::new(LlmGateway::with_transport(
        Arc::new(DirectHttpTransport::new(http.clone())),
        RetryConfig::no_retry(),
        4,
    ));
    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        secrets: Arc::new(MemoryStore::new()),
        http,
        llm,
        streams: Arc::new(Mutex::new(HashMap::new())),
        tasks: Arc::new(Mutex::new(HashMap::new())),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir,
        resource_dir: None,
        app_version: "0.1.0".to_string(),
        import_locks: Arc::new(Mutex::new(HashMap::new())),
    });
    (dir, state)
}

fn seed_course_and_chunk(state: &AppState, page: i32, snippet: &str) -> (String, String) {
    let conn = state.db.lock().unwrap();
    let course = course_create(&conn, "Linear Algebra", Some("M2-D Export Course")).unwrap();
    let now = now_millis();
    let mat_id = Uuid::now_v7().to_string();
    let sec_id = Uuid::now_v7().to_string();
    let chk_id = Uuid::now_v7().to_string();

    conn.execute(
        "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, warnings_json, created_at, updated_at)
         VALUES (?1, ?2, 'pdf', 'Textbook.pdf', '/data/tb.pdf', ?3, 200, 'ready', '[]', ?4, ?4)",
        params![mat_id, course.id, Uuid::now_v7().to_string(), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
         VALUES (?1, ?2, NULL, 0, 1, 'Chapter 1', 1, 20)",
        params![sec_id, mat_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chunk (id, material_id, section_id, ord, page_start, page_end, text, token_count)
         VALUES (?1, ?2, ?3, 0, ?4, ?4, ?5, 30)",
        params![chk_id, mat_id, sec_id, page, snippet],
    )
    .unwrap();
    (course.id, chk_id)
}

fn seed_artifact(state: &AppState, course_id: &str, title: &str, content_md: &str) -> String {
    let conn = state.db.lock().unwrap();
    let now = now_millis();
    let aid = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, detail_tier, created_at, updated_at)
         VALUES (?1, ?2, 'ks.learn.lecture-notes', 'learn', 'document', ?3, ?4, 'en-US', 'standard', ?5, ?5)",
        params![aid, course_id, title, content_md, now],
    )
    .unwrap();
    aid
}

fn minimal_png_bytes() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ]
}

fn create_dummy_executable(dir: &Path, stem: &str) -> PathBuf {
    let name = if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_string()
    };
    let p = dir.join(name);
    std::fs::write(&p, b"#!/bin/sh\nexit 0\n").unwrap();
    p
}

// ===========================================================================
// M2-12: Markdown Export (`.md` cite rewrite + `.zip` with images) — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_12_1_markdown_export_rewrites_inline_citations_and_appends_references() {
    let (dir, state) = setup_m2d_state();
    let (course_id, chk_id) = seed_course_and_chunk(&state, 12, "Eigenvalue proof theorem.");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Linear Algebra Notes",
        &format!("# Notes\n\nTheorem [[cite:{chk_id}|p.12]]."),
    );

    let out_path = dir.path().join("notes.md");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(res.format, ExportFormat::Markdown);
    assert!(res.bytes_written > 0);
    let exported = std::fs::read_to_string(&out_path).unwrap();
    assert!(!exported.contains("[[cite:"));
    assert!(exported.contains("[p.12]"));
    assert!(exported.contains("[1]"));
    assert!(exported.contains("## References"));
    assert!(exported.contains("Eigenvalue proof theorem."));
    assert!(!exported.contains(&chk_id));
}

#[tokio::test]
async fn t1_m2_12_2_markdown_zip_bundles_images_and_validates_archive() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Diagram section");
    let img_dir = state.data_dir.join("materials");
    std::fs::create_dir_all(&img_dir).unwrap();
    let img_path = img_dir.join("fig1.png");
    let png_bytes = minimal_png_bytes();
    std::fs::write(&img_path, &png_bytes).unwrap();

    let aid = seed_artifact(
        &state,
        &course_id,
        "ZIP Notes",
        &format!("# Lecture Notes\n\n![Diagram]({})\n", img_path.display()),
    );
    let zip_path = dir.path().join("notes.zip");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::MarkdownZip,
            artifact_ids: vec![aid],
            output_path: zip_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(res.format, ExportFormat::MarkdownZip);
    assert!(res.warnings.is_empty(), "unexpected warnings: {:?}", res.warnings);
    assert!(zip_path.is_file());

    let mut za = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    assert!(za.len() >= 2);
    let mut md_entry_name = None;
    let mut png_entry_name = None;
    for i in 0..za.len() {
        let name = za.by_index(i).unwrap().name().unwrap().into_owned();
        if name.ends_with(".md") {
            md_entry_name = Some(name);
        } else if name.ends_with(".png") {
            png_entry_name = Some(name);
        }
    }
    let md_name = md_entry_name.expect("ZIP must contain .md file");
    let png_name = png_entry_name.expect("ZIP must contain bundled .png image");

    let mut md_content = String::new();
    za.by_name(&md_name)
        .unwrap()
        .read_to_string(&mut md_content)
        .unwrap();
    assert!(md_content.contains(&png_name) || md_content.contains("fig1.png"));

    let mut bundled = Vec::new();
    za.by_name(&png_name)
        .unwrap()
        .read_to_end(&mut bundled)
        .unwrap();
    assert_eq!(bundled, png_bytes);
}

#[tokio::test]
async fn t1_m2_12_3_markdown_export_preserves_math_mermaid_and_callouts() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 2, "Matrix rank");
    let raw = concat!(
        "# Ch1\n\n",
        "> [!NOTE]\n",
        "> Key identity: $\\det(A - \\lambda I) = 0$.\n\n",
        "```mermaid\ngraph TD;\n  A-->B;\n```\n\n",
        "| Matrix | Rank |\n|---|---|\n| I_3 | 3 |\n"
    );
    let aid = seed_artifact(&state, &course_id, "Rich MD", raw);
    let out_path = dir.path().join("rich.md");

    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let exported = std::fs::read_to_string(&out_path).unwrap();
    assert!(exported.contains("> [!NOTE]"));
    assert!(exported.contains("$\\det(A - \\lambda I) = 0$"));
    assert!(exported.contains("```mermaid"));
    assert!(exported.contains("| Matrix | Rank |"));
}

#[tokio::test]
async fn t1_m2_12_4_markdown_multi_artifact_bundle_export() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Multi");
    let aid1 = seed_artifact(&state, &course_id, "Part 1", "# Part 1\nBody 1");
    let aid2 = seed_artifact(&state, &course_id, "Part 2", "# Part 2\nBody 2");

    let out_path = dir.path().join("bundle.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid1, aid2],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    let out = std::fs::read_to_string(&out_path).unwrap();
    assert!(out.contains("Part 1") && out.contains("Body 1"));
    assert!(out.contains("Part 2") && out.contains("Body 2"));
}

#[tokio::test]
async fn t1_m2_12_5_markdown_export_exclude_citations_strips_ref_table() {
    let (dir, state) = setup_m2d_state();
    let (course_id, chk_id) = seed_course_and_chunk(&state, 5, "Citation body");
    let aid = seed_artifact(
        &state,
        &course_id,
        "No Refs",
        &format!("Text [[cite:{chk_id}|p.5]]."),
    );

    let out_path = dir.path().join("no_refs.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let exported = std::fs::read_to_string(&out_path).unwrap();
    assert!(!exported.contains("[p.5]"));
    assert!(!exported.contains("[[cite:"));
    assert!(!exported.contains("## References"));
    assert!(!exported.contains(&chk_id));
    assert!(exported.contains("Text"));
}

#[tokio::test]
async fn t2_m2_12_1_markdown_export_missing_bundled_image_handled_cleanly() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Missing image");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Missing Img",
        "# Notes\n\n![Missing](/nonexistent/path/fig.png)\n",
    );

    let zip_path = dir.path().join("missing_img.zip");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::MarkdownZip,
            artifact_ids: vec![aid],
            output_path: zip_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(res.bytes_written > 0);
    let za = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    assert!(za.file_names().any(|n| n.is_ok_and(|s| s.ends_with(".md"))));
}

#[tokio::test]
async fn t2_m2_12_2_markdown_export_unlinked_or_deleted_citation_fallback() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Chunk");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Deleted Cite",
        "Claim [[cite:deleted-chunk-99|p.99]].",
    );

    let out_path = dir.path().join("del_cite.md");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    let exported = std::fs::read_to_string(&out_path).unwrap();
    assert!(!exported.contains("[[cite:"));
    assert!(exported.contains("[p.99]"));
}

#[tokio::test]
async fn t2_m2_12_3_markdown_export_empty_artifact_content_and_unicode_filename() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Empty");
    let aid = seed_artifact(&state, &course_id, "线性代数讲义", "");
    let out_path = dir.path().join("线性代数讲义 (2026).md");

    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(out_path.is_file());
    assert!(res.bytes_written <= 1);
    assert!(std::fs::read_to_string(&out_path).unwrap().trim().is_empty());
}

#[tokio::test]
async fn t2_m2_12_4_markdown_export_zip_path_traversal_sanitized() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Traversal");
    let sub = state.data_dir.join("nested");
    std::fs::create_dir_all(&sub).unwrap();
    let real_img = sub.join("safe_pic.png");
    std::fs::write(&real_img, minimal_png_bytes()).unwrap();
    let outside_img = dir.path().join("outside.png");
    std::fs::write(&outside_img, minimal_png_bytes()).unwrap();

    let aid = seed_artifact(
        &state,
        &course_id,
        "Traversal Test",
        &format!(
            "# Notes\n\n![Evil](../../etc/passwd.png)\n\n![Outside]({})\n\n![Rel]({})\n",
            outside_img.display(),
            real_img.display()
        ),
    );
    let zip_path = dir.path().join("sanitized.zip");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::MarkdownZip,
            artifact_ids: vec![aid],
            output_path: zip_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(res.warnings.iter().any(|w| w == "asset_skipped"));
    let za = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    assert!(za.file_names().any(|n| n.is_ok_and(|s| s.ends_with("safe_pic.png"))));
    assert!(!za.file_names().any(|n| n.is_ok_and(|s| s.ends_with("outside.png"))));
    for name in za.file_names() {
        let name = name.expect("ZIP entry name must be valid UTF-8");
        assert!(!name.contains(".."), "ZIP entry must not contain '..': {name}");
        assert!(
            !name.starts_with('/') && !name.starts_with('\\'),
            "ZIP entry must be relative: {name}"
        );
        assert!(
            !name.contains(':'),
            "ZIP entry must not contain drive prefix: {name}"
        );
    }
}

#[tokio::test]
async fn t2_m2_12_5_markdown_export_soft_deleted_artifact_rejected() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Deleted");
    let aid = seed_artifact(&state, &course_id, "Gone", "# Gone");
    {
        let conn = state.db.lock().unwrap();
        artifact_delete(&conn, &aid).unwrap();
    }

    let out_path = dir.path().join("gone.md");
    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: out_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "artifact_not_found");
}

// ===========================================================================
// M2-13: DOCX Export (`pandoc` + `reference.docx` -> `<m:oMath>`) — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_13_1_pandoc_and_reference_docx_asset_available() {
    let (_dir, state) = setup_m2d_state();
    let ref_docx = src_tauri_dir().join("assets").join("reference.docx");
    assert!(
        ref_docx.is_file(),
        "Missing assets/reference.docx at {}",
        ref_docx.display()
    );
    let za = ZipArchive::new(std::fs::File::open(&ref_docx).unwrap()).unwrap();
    assert!(za.file_names().any(|n| n.is_ok_and(|s| s == "word/document.xml")));

    let status = export_check_tools(&state).await.unwrap();
    assert!(
        status.pandoc_available && status.pandoc_path.is_some(),
        "export_check_tools must detect pandoc: {status:?}"
    );
}

#[tokio::test]
async fn t1_m2_13_2_docx_export_emits_valid_zip_with_word_document_xml() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Docx basic");
    let aid = seed_artifact(&state, &course_id, "Lecture 1", "# Lecture 1\n\nClean paragraph.\n");

    let docx_path = dir.path().join("out.docx");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(res.format, ExportFormat::Docx);
    assert!(res.bytes_written > 0);
    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Lecture 1"));
    assert!(xml.contains("Clean paragraph."));
}

#[tokio::test]
async fn t1_m2_13_3_docx_export_renders_native_word_omml_math() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Math");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Equations",
        "# Equations\n\nInline $a^2 + b^2 = c^2$ and block:\n\n$$\\det(A - \\lambda I) = 0$$\n",
    );

    let docx_path = dir.path().join("math.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(
        xml.contains("<m:oMath>") || xml.contains("<m:oMathPara>"),
        "word/document.xml must contain native Word OMML (<m:oMath>)"
    );
}

#[tokio::test]
async fn t1_m2_13_4_docx_export_preserves_preprocessed_github_callouts() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Callouts");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Callout Notes",
        "> [!WARNING]\n> Watch singular matrices.\n",
    );

    let docx_path = dir.path().join("callout.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(
        xml.contains("CalloutWarning"),
        "expected CalloutWarning style in DOCX XML"
    );
    assert!(xml.contains("Warning"));
    assert!(xml.contains("Watch singular matrices."));
}

#[tokio::test]
async fn t1_m2_13_5_docx_export_citation_labels_link_to_their_source() {
    let (dir, state) = setup_m2d_state();
    let (course_id, chk_id) = seed_course_and_chunk(&state, 42, "Spectral theorem");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Citations DOCX",
        &format!("Spectral theorem [[cite:{chk_id}|p.42]]."),
    );

    let docx_path = dir.path().join("cites.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("[p.42]"));
    assert!(xml.contains("w:anchor=\"ks_ref1\""));
    assert!(xml.contains("w:name=\"ks_ref1\""));
    assert!(xml.contains("References"));
}

#[tokio::test]
async fn t2_m2_13_1_docx_export_cjk_plus_omml_mixed_paragraphs() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "CJK OMML");
    let aid = seed_artifact(
        &state,
        &course_id,
        "特征值与特征向量",
        "# 特征值与特征向量\n\n满足 $Ax = \\lambda x$ 的非零向量 $x$ 称为特征向量。\n",
    );

    let docx_path = dir.path().join("cjk_math.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("特征值与特征向量"));
    assert!(xml.contains("<m:oMath>"));
}

#[tokio::test]
async fn t2_m2_13_2_docx_export_missing_pandoc_yields_export_tool_missing() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Missing pandoc");
    let aid = seed_artifact(&state, &course_id, "Docx", "# Heading\n");

    {
        let conn = state.db.lock().unwrap();
        set_settings(
            &conn,
            &AppSettings {
                pandoc_path: Some(
                    dir.path()
                        .join("nonexistent-pandoc-bin")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let docx_path = dir.path().join("missing_pandoc.docx");
    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "export_tool_missing");
}

#[tokio::test]
async fn t2_m2_13_3_docx_export_empty_content_produces_valid_docx_archive() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Empty DOCX");
    let aid = seed_artifact(&state, &course_id, "Empty", "");

    let docx_path = dir.path().join("empty.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    assert!(za.file_names().any(|n| n.is_ok_and(|s| s == "word/document.xml")));
}

#[tokio::test]
async fn t2_m2_13_4_docx_export_special_xml_chars_escaped() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "XML escape");
    let aid = seed_artifact(
        &state,
        &course_id,
        "XML",
        "Edge check: a < b && c > d & \"quoted\".",
    );

    let docx_path = dir.path().join("xml.docx");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let mut za = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut xml = String::new();
    za.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("&lt;") && xml.contains("&amp;"));
}

#[tokio::test]
async fn t2_m2_13_5_docx_export_unwritable_output_path_rejected() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Unwritable");
    let aid = seed_artifact(&state, &course_id, "Doc", "# Content");

    // Create a regular file as the parent path so creating a child file fails even with create_dir_all.
    let blocker = dir.path().join("regular_file_blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let bad_out = blocker.join("out.docx");

    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: bad_out.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert!(!err.code.is_empty());
}

// ===========================================================================
// M2-14: PDF Export (`pandoc` -> `.typ` -> `typst compile` + Noto CJK) — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_14_1_typst_template_asset_and_binary_available() {
    let (_dir, state) = setup_m2d_state();
    let typst_dir = src_tauri_dir().join("assets").join("typst");
    assert!(typst_dir.is_dir(), "Missing assets/typst directory");
    let has_typ = std::fs::read_dir(&typst_dir)
        .unwrap()
        .flatten()
        .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("typ"));
    assert!(has_typ, "Missing .typ template under assets/typst/");

    let status = export_check_tools(&state).await.unwrap();
    assert!(
        status.pandoc_available && status.typst_available && status.fonts_available,
        "export_check_tools must report pandoc, typst, and fonts available: {status:?}"
    );
}

#[tokio::test]
async fn t1_m2_14_2_pandoc_to_typst_intermediate_preserves_structure() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Structure");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Structure",
        "# Chapter 1\n\n* Bullet A\n* Bullet B\n",
    );

    let pdf_path = dir.path().join("structure.pdf");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    assert_eq!(res.format, ExportFormat::Pdf);
    let bytes = std::fs::read(&pdf_path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(bytes.len() > 1000);
}

#[tokio::test]
async fn t1_m2_14_3_typst_compile_produces_valid_pdf_bytes() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "PDF bytes");
    let aid = seed_artifact(
        &state,
        &course_id,
        "KnowStar Lecture Notes",
        "# KnowStar Lecture Notes\n\nSample theorem and proof.\n",
    );

    let pdf_path = dir.path().join("doc.pdf");
    let res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(res.bytes_written > 1000);
    let bytes = std::fs::read(&pdf_path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "Expected %PDF- header");
}

#[tokio::test]
async fn t1_m2_14_4_pdf_export_cjk_and_noto_fonts_configured() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "CJK PDF");
    let aid = seed_artifact(
        &state,
        &course_id,
        "线性代数讲义",
        "# 线性代数讲义\n\n特征值方程与正交对角化。\n",
    );

    let status = export_check_tools(&state).await.unwrap();
    assert!(status.fonts_available, "Noto CJK fonts must be available");

    let pdf_path = dir.path().join("cjk.pdf");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let bytes = std::fs::read(&pdf_path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    // xdvipdfmx can compress the font dictionary inside an object stream.
    // Its embedded CJK CFF font program still declares its subtype directly.
    let cjk_font = b"/CIDFontType0C";
    assert!(
        bytes.windows(5).any(|w| w == b"/Font")
            || bytes.windows(cjk_font.len()).any(|w| w == cjk_font),
        "missing PDF font resources or embedded CID font program"
    );
}

#[tokio::test]
async fn t1_m2_14_5_pdf_export_math_equations_and_callouts_compile() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Calculus PDF");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Calculus",
        "# Calculus\n\n> [!TIP]\n> Taylor expansion.\n\n$$f(x+h) = f(x) + h f'(x)$$\n",
    );

    let pdf_path = dir.path().join("full.pdf");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    let bytes = std::fs::read(&pdf_path).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(bytes.len() > 1000);
}

#[tokio::test]
async fn t2_m2_14_1_pdf_export_cjk_mixed_with_latex_math_boundary() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "CJK + LaTeX");
    let aid = seed_artifact(
        &state,
        &course_id,
        "数值优化",
        "# 数值优化\n\n梯度下降迭代：$x_{k+1} = x_k - \\alpha \\nabla f(x_k)$。\n\n| 参数 | 含义 |\n|---|---|\n| alpha | 步长 |\n",
    );

    let pdf_path = dir.path().join("mix.pdf");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(std::fs::read(&pdf_path).unwrap().starts_with(b"%PDF-"));
}

#[tokio::test]
async fn t2_m2_14_2_pdf_export_missing_typst_preserves_output_when_fallback_is_required() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Missing typst");
    // The restricted XeLaTeX writer rejects unsupported math. Without the
    // fallback compiler this must fail without touching a previous export.
    let aid = seed_artifact(&state, &course_id, "PDF", r"$\unknownmathcommand{x}$");

    {
        let conn = state.db.lock().unwrap();
        set_settings(
            &conn,
            &AppSettings {
                pandoc_path: None,
                typst_path: Some(
                    dir.path()
                        .join("nonexistent-typst-bin")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let pdf_path = dir.path().join("no_typst.pdf");
    std::fs::write(&pdf_path, b"previous export").unwrap();
    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "export_tool_missing");
    assert_eq!(std::fs::read(pdf_path).unwrap(), b"previous export");
}

#[tokio::test]
async fn pdf_export_uses_xelatex_without_typst_when_available() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Lite export");
    let aid = seed_artifact(&state, &course_id, "Notes", r"时序 $Q_{3}^{n+1}=D_3$");
    set_settings(
        &state.db.lock().unwrap(),
        &AppSettings {
            typst_path: Some(
                dir.path()
                    .join("absent-typst")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..AppSettings::default()
        },
    )
    .unwrap();
    let tools = export_check_tools(&state).await.unwrap();
    assert!(tools.pandoc_available && !tools.typst_available);
    let path = dir.path().join("notes.pdf");
    let result = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: path.to_string_lossy().into_owned(),
            include_citations: false,
            title: None,
        },
    )
    .await;
    if tools.xelatex_available {
        assert_eq!(result.unwrap().pdf_engine, Some("xelatex"));
        assert!(std::fs::read(path).unwrap().starts_with(b"%PDF-"));
    } else {
        assert_eq!(result.unwrap_err().code, "export_tool_missing");
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn t2_m2_14_3_pdf_export_special_typst_characters_escaped() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Special Typst chars");
    let aid = seed_artifact(
        &state,
        &course_id,
        "Special",
        "Special tokens: #tag \\@ref @ 50 $cost [box] a < b > c & a * b *literal*.\n",
    );

    let pdf_path = dir.path().join("special.pdf");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(std::fs::read(&pdf_path).unwrap().starts_with(b"%PDF-"));
}

#[tokio::test]
async fn t2_m2_14_4_pdf_export_empty_document_compiles_cleanly() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Empty PDF");
    let aid = seed_artifact(&state, &course_id, "Empty PDF", "");

    let pdf_path = dir.path().join("empty.pdf");
    export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap();

    assert!(std::fs::read(&pdf_path).unwrap().starts_with(b"%PDF-"));
}

#[tokio::test]
async fn t2_m2_14_5_pdf_export_missing_pandoc_prevents_typ_generation() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Missing pandoc before typst");
    let aid = seed_artifact(&state, &course_id, "PDF", "# PDF\n");
    let fake_typst = create_dummy_executable(dir.path(), "typst");

    {
        let conn = state.db.lock().unwrap();
        set_settings(
            &conn,
            &AppSettings {
                pandoc_path: Some(
                    dir.path()
                        .join("nonexistent-pandoc-bin")
                        .to_string_lossy()
                        .into_owned(),
                ),
                typst_path: Some(fake_typst.to_string_lossy().into_owned()),
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let pdf_path = dir.path().join("no_pandoc.pdf");
    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "export_tool_missing");
}

#[tokio::test]
async fn t2_m2_14_6_pdf_and_docx_export_unescaped_at_identifiers_and_bracket_labels() {
    let (dir, state) = setup_m2d_state();
    let (course_id, chk_id) = seed_course_and_chunk(&state, 6, "At identifier export");
    let md = format!(
        concat!(
            "# Python & Java Annotations\n\n",
            "Use @dataclass and @property in Python, and @Override in Java [[cite:{chk_id}|p.6]].\n\n",
            "Review [@todo] and email support@example.com with math $x^2 + y^2 = z^2$.\n"
        ),
        chk_id = chk_id,
    );
    let aid = seed_artifact(&state, &course_id, "At Identifiers", &md);

    let pdf_path = dir.path().join("at_identifiers.pdf");
    let pdf_res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid.clone()],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .expect("PDF export must not fail on unescaped @identifier or [@label]");
    assert!(pdf_res.bytes_written > 2000);
    let pdf_bytes = std::fs::read(&pdf_path).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let docx_path = dir.path().join("at_identifiers.docx");
    let docx_res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .expect("DOCX export must succeed on unescaped @identifier or [@label]");
    assert!(docx_res.bytes_written > 1000);
    let mut zf = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut doc_xml = String::new();
    zf.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut doc_xml)
        .unwrap();
    assert!(doc_xml.contains("@dataclass"));
    assert!(doc_xml.contains("[@todo]"));
}

#[tokio::test]
async fn t2_m2_14_7_pdf_and_docx_export_leading_thematic_break_without_yaml_error() {
    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 7, "Leading divider export");
    let md = "---\nNote: Title: Subtitle\nRange: [0, 1)\n---\n\nBody paragraph.";
    let aid = seed_artifact(&state, &course_id, "Leading Divider", md);

    let pdf_path = dir.path().join("leading_hr.pdf");
    let pdf_res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Pdf,
            artifact_ids: vec![aid.clone()],
            output_path: pdf_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .expect("PDF export must not fail on leading --- divider with yaml-like prose");
    assert!(pdf_res.bytes_written > 1000);
    let pdf_bytes = std::fs::read(&pdf_path).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let docx_path = dir.path().join("leading_hr.docx");
    let docx_res = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: docx_path.to_string_lossy().to_string(),
            include_citations: false,
            title: None,
        },
    )
    .await
    .expect("DOCX export must not fail on leading --- divider with yaml-like prose");
    assert!(docx_res.bytes_written > 1000);
    let mut zf = ZipArchive::new(std::fs::File::open(&docx_path).unwrap()).unwrap();
    let mut doc_xml = String::new();
    zf.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut doc_xml)
        .unwrap();
    assert!(doc_xml.contains("Note: Title: Subtitle"));
    assert!(doc_xml.contains("Range: [0, 1)"));
    assert!(doc_xml.contains("Body paragraph."));
}

// ===========================================================================
// M2-15: Export Binary Discovery, Acquisition & Contracts — 5 T1 + 5 T2
// ===========================================================================

#[tokio::test]
async fn t1_m2_15_1_export_check_tools_command_and_struct_registered() {
    let (_dir, state) = setup_m2d_state();
    let status: ExportToolsStatus = export_check_tools(&state).await.unwrap();
    let status_val = serde_json::to_value(&status).unwrap();
    for key in [
        "pandocAvailable",
        "pandocPath",
        "pandocVersion",
        "typstAvailable",
        "typstPath",
        "typstVersion",
        "fontsAvailable",
        "cjkFonts",
    ] {
        assert!(status_val.get(key).is_some(), "Missing camelCase key {key}");
    }

    let req: ExportArtifactRequest = serde_json::from_value(serde_json::json!({
        "format": "markdown",
        "artifactIds": ["art-1"],
        "outputPath": "out.md",
        "includeCitations": true,
        "title": "Custom Title"
    }))
    .unwrap();
    assert_eq!(req.format, ExportFormat::Markdown);
    assert_eq!(req.artifact_ids, vec!["art-1".to_string()]);
    assert_eq!(req.output_path, "out.md");
    assert!(req.include_citations);
    assert_eq!(req.title.as_deref(), Some("Custom Title"));

    for (fmt, expected_json) in [
        (ExportFormat::Markdown, "markdown"),
        (ExportFormat::MarkdownZip, "markdown_zip"),
        (ExportFormat::Docx, "docx"),
        (ExportFormat::Pdf, "pdf"),
    ] {
        let val = serde_json::to_value(fmt).unwrap();
        assert_eq!(val, serde_json::json!(expected_json));
        let back: ExportFormat = serde_json::from_value(val).unwrap();
        assert_eq!(back, fmt);
    }

    let res = ExportResult {
        pdf_engine: None,
        output_path: "out.md".to_string(),
        format: ExportFormat::Markdown,
        bytes_written: 42,
        artifact_count: 1,
        missing_citations: 0,
        warnings: vec![],
    };
    let res_val = serde_json::to_value(&res).unwrap();
    assert!(res_val.get("pdfEngine").is_none());
    let pdf = ExportResult {
        format: ExportFormat::Pdf,
        output_path: "out.pdf".to_string(),
        pdf_engine: Some("xelatex"),
        ..res
    };
    assert_eq!(serde_json::to_value(&pdf).unwrap()["pdfEngine"], "xelatex");
    for key in [
        "outputPath",
        "format",
        "bytesWritten",
        "artifactCount",
        "missingCitations",
        "warnings",
    ] {
        assert!(res_val.get(key).is_some(), "Missing ExportResult key {key}");
    }
}

#[tokio::test]
async fn t1_m2_15_2_layered_discovery_prefers_resource_dir_then_settings_then_path() {
    let dir = tempdir().unwrap();
    let res_root = dir.path().join("res");
    let res_bins = res_root.join("binaries");
    let settings_dir = dir.path().join("settings");
    std::fs::create_dir_all(&res_bins).unwrap();
    std::fs::create_dir_all(&settings_dir).unwrap();

    let res_pandoc = create_dummy_executable(&res_bins, "pandoc");
    let res_typst = create_dummy_executable(&res_bins, "typst");
    let set_pandoc = create_dummy_executable(&settings_dir, "pandoc");
    let set_typst = create_dummy_executable(&settings_dir, "typst");

    // 1) Explicit settings override takes precedence over resource_dir/binaries and PATH
    let s1 = AppSettings {
        pandoc_path: Some(set_pandoc.to_string_lossy().into_owned()),
        typst_path: Some(set_typst.to_string_lossy().into_owned()),
        ..AppSettings::default()
    };
    assert_eq!(resolve_pandoc(&s1, Some(&res_root)).unwrap(), set_pandoc);
    assert_eq!(resolve_typst(&s1, Some(&res_root)).unwrap(), set_typst);
    let c1 = check_tools(&s1, Some(&res_root)).await;
    // The selected overrides are dummy files without a valid --version response.
    // Never hide the repair action or silently fall back to another installation.
    assert!(!c1.pandoc_available && !c1.typst_available);
    assert!(c1.pandoc_version.is_none() && c1.typst_version.is_none());
    assert_eq!(PathBuf::from(c1.pandoc_path.unwrap()), set_pandoc);
    assert_eq!(PathBuf::from(c1.typst_path.unwrap()), set_typst);

    // 2) resource_dir/binaries is used when settings overrides are None or whitespace
    let s2 = AppSettings {
        pandoc_path: Some("   ".to_string()),
        typst_path: None,
        ..AppSettings::default()
    };
    assert_eq!(resolve_pandoc(&s2, Some(&res_root)).unwrap(), res_pandoc);
    assert_eq!(resolve_typst(&s2, Some(&res_root)).unwrap(), res_typst);

    // 3) Without settings override or custom resource_dir, falls back to dev binaries / PATH / OS
    let s3 = AppSettings::default();
    assert!(resolve_pandoc(&s3, None).is_ok());
    assert!(resolve_typst(&s3, None).is_ok());
}

#[tokio::test]
async fn t1_m2_15_3_fetch_export_bins_script_and_license_third_party_exist() {
    let (_dir, state) = setup_m2d_state();
    let scripts_dir = repo_root().join("scripts");
    let has_fetch = std::fs::read_dir(&scripts_dir)
        .unwrap()
        .flatten()
        .any(|e| {
            e.path()
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.starts_with("fetch-export-bins."))
        });
    assert!(has_fetch, "Missing scripts/fetch-export-bins.*");

    let notice = repo_root().join("LICENSE-THIRD-PARTY.md");
    assert!(notice.is_file(), "Missing LICENSE-THIRD-PARTY.md");
    let txt = std::fs::read_to_string(&notice).unwrap().to_lowercase();
    assert!(txt.contains("pandoc") && txt.contains("typst"));
    assert!(txt.contains("noto") || txt.contains("ofl"));

    let _status = export_check_tools(&state).await.unwrap();
}

#[tokio::test]
async fn t1_m2_15_4_export_check_tools_detects_installed_binaries() {
    let (_dir, state) = setup_m2d_state();
    let status = export_check_tools(&state).await.unwrap();
    assert!(
        status.pandoc_available && status.typst_available,
        "Expected pandoc and typst to be discoverable: {status:?}"
    );
    assert!(status.pandoc_path.is_some_and(|p| !p.is_empty()));
    assert!(status.typst_path.is_some_and(|p| !p.is_empty()));
    assert!(status.pandoc_version.is_some_and(|v| !v.is_empty()));
    assert!(status.typst_version.is_some_and(|v| !v.is_empty()));
}

#[tokio::test]
async fn t1_m2_15_5_export_artifact_supports_all_four_formats() {
    let (dir, state) = setup_m2d_state();
    let (course_id, chk_id) = seed_course_and_chunk(&state, 4, "All 4 formats");
    let aid = seed_artifact(
        &state,
        &course_id,
        "All Formats",
        &format!("# All Formats\n\nIdentity $a^2+b^2=c^2$ [[cite:{chk_id}|p.4]].\n"),
    );

    for (fmt, fmt_json, ext) in [
        (ExportFormat::Markdown, "markdown", "md"),
        (ExportFormat::MarkdownZip, "markdown_zip", "zip"),
        (ExportFormat::Docx, "docx", "docx"),
        (ExportFormat::Pdf, "pdf", "pdf"),
    ] {
        let roundtrip: ExportFormat =
            serde_json::from_value(serde_json::json!(fmt_json)).unwrap();
        assert_eq!(roundtrip, fmt);
        let out_path = dir.path().join(format!("all_{fmt_json}.{ext}"));
        let res = export_artifact(
            &state,
            ExportArtifactRequest {
                format: fmt,
                artifact_ids: vec![aid.clone()],
                output_path: out_path.to_string_lossy().to_string(),
                include_citations: true,
                title: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(res.format, fmt);
        assert!(out_path.is_file());
        assert!(res.bytes_written > 0);
    }
}

#[tokio::test]
async fn t2_m2_15_1_empty_path_returns_unavailable_without_panic() {
    let missing_settings = AppSettings {
        pandoc_path: Some("/nonexistent-knowstar-bin/pandoc".to_string()),
        typst_path: Some("/nonexistent-knowstar-bin/typst".to_string()),
        ..AppSettings::default()
    };
    let status = check_tools(&missing_settings, None).await;
    assert!(!status.pandoc_available);
    assert!(status.pandoc_path.is_none());
    assert!(!status.typst_available);
    assert!(status.typst_path.is_none());

    // Whitespace-only overrides normalize cleanly to None without panicking.
    let blank_settings = AppSettings {
        pandoc_path: Some("   \t\n ".to_string()),
        typst_path: Some("   ".to_string()),
        ..AppSettings::default()
    };
    let _blank_status = check_tools(&blank_settings, None).await;
}

#[tokio::test]
async fn t2_m2_15_2_export_tool_missing_error_code_defined_in_error_rs() {
    let direct = AppError::export_tool_missing("pandoc");
    assert_eq!(direct.code, "export_tool_missing");

    let (dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Missing tool error");
    let aid = seed_artifact(&state, &course_id, "Notes", "# Notes\n");

    {
        let conn = state.db.lock().unwrap();
        set_settings(
            &conn,
            &AppSettings {
                pandoc_path: Some("/nonexistent-knowstar-bin/pandoc".to_string()),
                ..AppSettings::default()
            },
        )
        .unwrap();
    }

    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: dir.path().join("err.docx").to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "export_tool_missing");
}

#[tokio::test]
async fn t2_m2_15_3_invalid_export_format_rejected() {
    let bad_fmt: Result<ExportFormat, _> = serde_json::from_str("\"epub_invalid\"");
    assert!(bad_fmt.is_err());

    let bad_req: Result<ExportArtifactRequest, _> = serde_json::from_value(serde_json::json!({
        "format": "epub_invalid",
        "artifactIds": ["art-1"],
        "outputPath": "bad.epub",
        "includeCitations": true
    }));
    assert!(bad_req.is_err());

    let (_dir, state) = setup_m2d_state();
    let (course_id, _) = seed_course_and_chunk(&state, 1, "Blank output path");
    let aid = seed_artifact(&state, &course_id, "Notes", "# Notes\n");

    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: vec![aid],
            output_path: "   ".to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_input");
}

#[tokio::test]
async fn t2_m2_15_4_settings_override_nonexistent_binary_falls_back_or_errors() {
    let (dir, state) = setup_m2d_state();
    let strict_settings = AppSettings {
        pandoc_path: Some("/nonexistent/bin/pandoc".to_string()),
        typst_path: Some("/nonexistent/bin/typst".to_string()),
        ..AppSettings::default()
    };
    let status_no_fallback = check_tools(&strict_settings, None).await;
    assert!(!status_no_fallback.pandoc_available);
    assert!(status_no_fallback.pandoc_path.is_none());
    assert!(!status_no_fallback.typst_available);
    assert!(status_no_fallback.typst_path.is_none());
    assert_eq!(
        resolve_pandoc(&strict_settings, None).unwrap_err().code,
        "export_tool_missing"
    );
    assert_eq!(
        resolve_typst(&strict_settings, None).unwrap_err().code,
        "export_tool_missing"
    );

    // Whitespace-only overrides normalize to None and fall back to bundled/PATH discovery.
    let whitespace_settings = AppSettings {
        pandoc_path: Some("   ".to_string()),
        typst_path: Some("   ".to_string()),
        ..AppSettings::default()
    };
    let status_with_fallback = check_tools(&whitespace_settings, None).await;
    assert!(status_with_fallback.pandoc_available);
    assert!(status_with_fallback.typst_available);

    let (course_id, _) = seed_course_and_chunk(&state, 1, "Bad override");
    let aid = seed_artifact(&state, &course_id, "Notes", "# Notes\n");
    {
        let conn = state.db.lock().unwrap();
        set_settings(&conn, &strict_settings).unwrap();
    }

    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Docx,
            artifact_ids: vec![aid],
            output_path: dir.path().join("bad.docx").to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "export_tool_missing");
}

#[tokio::test]
async fn t2_m2_15_5_empty_artifact_ids_list_rejected() {
    let (dir, state) = setup_m2d_state();
    let err = export_artifact(
        &state,
        ExportArtifactRequest {
            format: ExportFormat::Markdown,
            artifact_ids: Vec::new(),
            output_path: dir.path().join("empty.md").to_string_lossy().to_string(),
            include_citations: true,
            title: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid_input");
}
