pub mod anki;
pub mod bibliography;
pub mod discovery;
pub mod docx;
pub mod html;
pub mod image_util;
mod latex;
pub mod markdown;
pub mod mindmap;
pub mod obsidian;
pub mod pdf;
pub mod preprocess;
mod review;

use std::collections::{HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::settings::get_settings;
use crate::state::AppState;
use crate::tasks::{ResolvedChunk, artifact_get};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Markdown,
    MarkdownZip,
    Docx,
    Pdf,
    Html,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportArtifactRequest {
    pub artifact_ids: Vec<String>,
    pub format: ExportFormat,
    pub output_path: String,
    #[serde(default = "default_true")]
    pub include_citations: bool,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_engine: Option<&'static str>,
    pub output_path: String,
    pub format: ExportFormat,
    pub bytes_written: u64,
    pub artifact_count: usize,
    pub missing_citations: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportToolsStatus {
    pub pandoc_available: bool,
    pub pandoc_path: Option<String>,
    pub pandoc_version: Option<String>,
    pub xelatex_available: bool,
    pub xelatex_path: Option<String>,
    pub typst_available: bool,
    pub typst_path: Option<String>,
    pub typst_version: Option<String>,
    pub fonts_available: bool,
    pub cjk_fonts: Vec<String>,
}

pub(crate) fn ensure_output_parent_dir(output_path: &Path) -> AppResult<&Path> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create export directory {}: {e}",
                parent.display()
            ))
        })?;
        Ok(parent)
    } else {
        Ok(Path::new("."))
    }
}

pub(crate) fn atomic_write_file<F>(output_path: &Path, write_fn: F) -> AppResult<u64>
where
    F: FnOnce(&mut std::fs::File) -> AppResult<()>,
{
    let parent = ensure_output_parent_dir(output_path)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".ks-export-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create temporary export file in {}: {e}",
                parent.display()
            ))
        })?;
    write_fn(tmp.as_file_mut())?;
    tmp.as_file_mut().flush().map_err(|e| {
        AppError::export_failed(format!(
            "Failed to flush temporary export file for {}: {e}",
            output_path.display()
        ))
    })?;
    let temp_path = tmp.into_temp_path();
    temp_path.persist(output_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to persist export output {}: {}",
            output_path.display(),
            e.error
        ))
    })?;
    Ok(std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0))
}

pub(crate) fn atomic_write_bytes(output_path: &Path, bytes: &[u8]) -> AppResult<u64> {
    atomic_write_file(output_path, |file| {
        file.write_all(bytes).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to write export output {}: {e}",
                output_path.display()
            ))
        })
    })
}

pub(crate) fn atomic_copy_file(src_path: &Path, output_path: &Path) -> AppResult<u64> {
    atomic_write_file(output_path, |dst_file| {
        let mut src_file = std::fs::File::open(src_path).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to open staged export file {}: {e}",
                src_path.display()
            ))
        })?;
        std::io::copy(&mut src_file, dst_file).map_err(|e| {
            AppError::export_failed(format!(
                "Failed to copy export output {}: {e}",
                output_path.display()
            ))
        })?;
        Ok(())
    })
}

pub async fn export_check_tools(state: &AppState) -> AppResult<ExportToolsStatus> {
    let settings = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        get_settings(&conn)?
    };
    Ok(discovery::check_tools_with_data_dir(
        &settings,
        state.resource_dir.as_deref(),
        Some(&state.data_dir),
    )
    .await)
}

pub async fn export_artifact(
    state: &AppState,
    req: ExportArtifactRequest,
) -> AppResult<ExportResult> {
    export_artifact_with_mermaid(state, req, None).await
}

pub async fn export_artifact_with_mermaid(
    state: &AppState,
    req: ExportArtifactRequest,
    mermaid_images: Option<&HashMap<String, String>>,
) -> AppResult<ExportResult> {
    if req.artifact_ids.is_empty() {
        return Err(AppError::invalid_input("artifactIds must not be empty"));
    }
    let output_trimmed = req.output_path.trim();
    if output_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let output_path = PathBuf::from(output_trimmed);
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            output_path.display()
        )));
    }

    let (settings, mut artifacts) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let settings = get_settings(&conn)?;
        let mut loaded = Vec::with_capacity(req.artifact_ids.len());
        for id in &req.artifact_ids {
            loaded.push(artifact_get(&conn, id)?);
        }
        let has_interactive = loaded
            .iter()
            .any(|a| a.summary.output_type == "interactive_html");
        if has_interactive {
            if req.format != ExportFormat::Html {
                return Err(AppError::invalid_input(
                    "Interactive HTML artifacts can only be exported as HTML",
                ));
            }
            if loaded.len() > 1 {
                return Err(AppError::invalid_input(
                    "Interactive HTML artifacts must be exported individually",
                ));
            }
        }
        (settings, loaded)
    };

    // Validate required external tools BEFORE creating any directories or touching output_path.
    match req.format {
        ExportFormat::Docx | ExportFormat::Pdf => {
            discovery::resolve_pandoc_with_data_dir(
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )?;
            // Lite can use a system XeLaTeX installation on its own. The PDF
            // writer resolves Typst again if this document needs the fallback.
            if req.format == ExportFormat::Pdf && discovery::resolve_xelatex().is_none() {
                discovery::resolve_typst_with_data_dir(
                    &settings,
                    state.resource_dir.as_deref(),
                    Some(&state.data_dir),
                )?;
            }
        }
        _ => {}
    }

    let artifact_count = artifacts.len();
    let out_lang = artifacts
        .first()
        .map(|a| a.summary.out_lang.clone())
        .unwrap_or_else(|| settings.ui_lang.clone());

    let doc_title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            if artifacts.len() == 1 {
                artifacts[0].summary.title.clone()
            } else {
                "KnowStar Export".to_string()
            }
        });

    // Source keys have artifact-local meaning, even in a multi-document export.
    let mut missing_figures = 0;
    let mut sheets = review::Budget::default();
    for art in &mut artifacts {
        if let Some(rendered) =
            review::resolve_export(state, art, req.include_citations, &mut sheets).await
        {
            missing_figures += rendered.missing;
            art.content_md = rendered.markdown;
        }
    }

    let mut merged_citations: HashMap<String, ResolvedChunk> = HashMap::new();
    for art in &artifacts {
        for (k, v) in &art.citations {
            merged_citations.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    let combined_md = if artifacts.len() == 1 {
        artifacts[0].content_md.clone()
    } else {
        let mut parts = Vec::with_capacity(artifacts.len() + 1);
        if let Some(custom_title) = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("# {custom_title}"));
        }
        for art in &artifacts {
            let trimmed = art.content_md.trim();
            if trimmed.starts_with("# ") {
                parts.push(trimmed.to_string());
            } else {
                parts.push(format!("# {}\n\n{trimmed}", art.summary.title));
            }
        }
        parts.join("\n\n---\n\n")
    };

    let doc_stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&doc_title);

    let mut result = match req.format {
        ExportFormat::Markdown => markdown::export_markdown_with_bibliography(
            &combined_md,
            &merged_citations,
            None,
            req.include_citations,
            &out_lang,
            &output_path,
            artifact_count,
            Some(&state.data_dir),
        ),
        ExportFormat::MarkdownZip => markdown::export_markdown_zip_with_bibliography(
            doc_stem,
            &combined_md,
            &merged_citations,
            None,
            req.include_citations,
            &out_lang,
            &output_path,
            artifact_count,
            Some(&state.data_dir),
        ),
        ExportFormat::Docx => {
            docx::export_docx_with_options(
                &combined_md,
                &merged_citations,
                None,
                req.include_citations,
                &out_lang,
                &output_path,
                artifact_count,
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
                mermaid_images,
            )
            .await
        }
        ExportFormat::Pdf => {
            pdf::export_pdf_with_options(
                &doc_title,
                &combined_md,
                &merged_citations,
                None,
                req.include_citations,
                &out_lang,
                &output_path,
                artifact_count,
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
                mermaid_images,
            )
            .await
        }
        ExportFormat::Html => {
            if artifacts.len() == 1 && artifacts[0].summary.output_type == "interactive_html" {
                html::export_interactive_html(&artifacts[0].content_md, &output_path, artifact_count)
            } else {
                html::export_markdown_html_with_bibliography(
                    &doc_title,
                    &combined_md,
                    &merged_citations,
                    None,
                    req.include_citations,
                    &out_lang,
                    &output_path,
                    artifact_count,
                    Some(&state.data_dir),
                )
            }
        }
    }?;
    review::warn_missing(&mut result.warnings, missing_figures, &out_lang);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use std::sync::{Arc, Mutex};
    use tempfile::tempdir;

    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::settings::{AppSettings, set_settings};
    use crate::sidecar::SidecarManager;

    use super::*;

    pub(super) fn make_state(data_dir: &std::path::Path) -> Arc<AppState> {
        let conn = open_memory().unwrap();
        let http = crate::http_client();
        Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub(super) fn seed_artifact(state: &AppState, id: &str, title: &str, content_md: &str) {
        let conn = state.db.lock().unwrap();
        let now = now_millis();
        let course = course_create(&conn, "Test Course", None).unwrap();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
             VALUES (?1, ?2, 'ks.learn.lecture-notes', 'learn', 'document', ?3, 'en-US', 'standard', ?4, '{}', ?5, ?5)",
            params![id, course.id, title, content_md, now],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn export_artifact_returns_export_tool_missing_when_override_invalid() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_artifact(&state, "art_1", "Notes", "# Hello\n\nBody.");

        {
            let conn = state.db.lock().unwrap();
            set_settings(
                &conn,
                &AppSettings {
                    pandoc_path: Some("/nonexistent/pandoc_bin".to_string()),
                    ..AppSettings::default()
                },
            )
            .unwrap();
        }

        let err = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_1".to_string()],
                format: ExportFormat::Docx,
                output_path: dir.path().join("out.docx").to_string_lossy().into_owned(),
                include_citations: true,
                title: None,


            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "export_tool_missing");
    }

    #[tokio::test]
    async fn export_artifact_merges_multiple_artifacts_to_markdown() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_artifact(&state, "art_1", "Part One", "First section body.");
        seed_artifact(&state, "art_2", "Part Two", "# Custom Heading\n\nSecond body.");

        let out_md = dir.path().join("merged.md");
        let res = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_1".to_string(), "art_2".to_string()],
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: false,
                title: Some("Combined Study Guide".to_string()),


            },
        )
        .await
        .unwrap();

        assert_eq!(res.artifact_count, 2);
        let text = std::fs::read_to_string(&out_md).unwrap();
        assert!(text.contains("# Combined Study Guide"));
        assert!(text.contains("# Part One"));
        assert!(text.contains("# Custom Heading"));
        assert!(text.contains("\n---\n"));
    }

    #[tokio::test]
    async fn export_artifact_rejects_directory_output_path() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_artifact(&state, "art_dir", "Notes", "# Hello");

        let out_dir = dir.path().join("dir_target");
        std::fs::create_dir_all(&out_dir).unwrap();
        let err = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_dir".to_string()],
                format: ExportFormat::Markdown,
                output_path: out_dir.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,


            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[tokio::test]
    async fn export_artifact_rejects_artifact_of_deleted_course_material_or_plan() {
        use crate::materials::{StudyPlanInput, course_delete, material_delete, plan_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        {
            let mut conn = state.db.lock().unwrap();
            let now = now_millis();
            let c_del = course_create(&conn, "Del Course", None).unwrap();
            let c_act = course_create(&conn, "Act Course", None).unwrap();
            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
                 VALUES ('mat_del', ?1, 'pdf', 'MDel.pdf', 'mdel.pdf', 'a', 'ready', ?2, ?2)",
                params![c_act.id, now],
            )
            .unwrap();
            let p_del = plan_upsert(
                &mut conn,
                StudyPlanInput {
                    id: None,
                    title: "Plan Del".to_string(),
                    goal: None,
                    deadline: None,
                    course_id: Some(c_act.id.clone()),
                    material_ids: vec![],
                },
            )
            .unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, plan_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_cdel', ?1, NULL, NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'CDel', 'en-US', 'brief', '# CDel', '{}', ?4, ?4),
                        ('art_mdel', ?2, 'mat_del', NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'MDel', 'en-US', 'brief', '# MDel', '{}', ?4, ?4),
                        ('art_pdel', ?2, NULL, ?3, 'ks.review.cram-sheet', 'review', 'document', 'PDel', 'en-US', 'brief', '# PDel', '{}', ?4, ?4)",
                params![c_del.id, c_act.id, p_del.id, now],
            )
            .unwrap();

            course_delete(&mut conn, &c_del.id).unwrap();
            material_delete(&mut conn, "mat_del").unwrap();
            plan_delete(&mut conn, &p_del.id).unwrap();
        }

        for hidden_id in ["art_cdel", "art_mdel", "art_pdel"] {
            let err = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec![hidden_id.to_string()],
                    format: ExportFormat::Markdown,
                    output_path: dir.path().join(format!("{hidden_id}.md")).to_string_lossy().into_owned(),
                    include_citations: false,
                    title: None,


                },
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, "artifact_not_found", "expected artifact_not_found for {hidden_id}");
        }
    }

    #[tokio::test]
    async fn export_artifact_blocks_ks_db_exfiltration_across_all_formats() {
        use std::io::Read;
        use zip::ZipArchive;

        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        let db_leak_target = state.data_dir.join("ks.db");
        std::fs::write(&db_leak_target, b"SQLite format 3\x00SECRET_SQLITE_LEAK").unwrap();
        let valid_img = state.data_dir.join("valid_chart.png");
        std::fs::write(&valid_img, VALID_1X1_PNG).unwrap();

        let md = format!(
            concat!(
                "# Export Security Test\n\n",
                "DB: ![DbSecret]({})\n\n",
                "BadData: ![BadData](data:image/png;base64,AAAA)\n\n",
                "Good: ![ValidChart]({})\n",
            ),
            db_leak_target.display(),
            valid_img.display(),
        );

        let aid = "art_sec_1".to_string();
        seed_artifact(&state, &aid, "Security Note", &md);

        // 1. Markdown
        let out_md = dir.path().join("out.md");
        let res_md = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec![aid.clone()],
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,


            },
        )
        .await
        .unwrap();
        assert!(res_md.warnings.contains(&"asset_skipped".to_string()));
        let md_text = std::fs::read_to_string(&out_md).unwrap();
        assert!(md_text.contains("[DbSecret]"));
        assert!(!md_text.contains("ks.db"));
        assert!(md_text.contains("valid_chart.png"));

        // 2. MarkdownZip
        let out_zip = dir.path().join("out.zip");
        let res_zip = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec![aid.clone()],
                format: ExportFormat::MarkdownZip,
                output_path: out_zip.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,


            },
        )
        .await
        .unwrap();
        assert!(res_zip.warnings.contains(&"asset_skipped".to_string()));
        let mut za = ZipArchive::new(std::fs::File::open(&out_zip).unwrap()).unwrap();
        assert_eq!(za.len(), 2);
        for i in 0..za.len() {
            let mut entry = za.by_index(i).unwrap();
            let name = entry.name().unwrap().to_string();
            assert!(!name.contains("ks.db"), "ks.db must not be bundled in zip: {name}");
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).unwrap();
            assert!(!buf.windows(18).any(|w| w == b"SECRET_SQLITE_LEAK"));
        }

        // 3. Docx (when pandoc is available)
        let settings = crate::settings::AppSettings::default();
        if discovery::resolve_pandoc(&settings, None).is_ok() {
            let out_docx = dir.path().join("out.docx");
            let res_docx = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec![aid],
                    format: ExportFormat::Docx,
                    output_path: out_docx.to_string_lossy().into_owned(),
                    include_citations: false,
                    title: None,


                },
            )
            .await
            .unwrap();
            assert!(res_docx.warnings.contains(&"asset_skipped".to_string()));
            let mut dza = ZipArchive::new(std::fs::File::open(&out_docx).unwrap()).unwrap();
            let mut media = Vec::new();
            for i in 0..dza.len() {
                let mut entry = dza.by_index(i).unwrap();
                let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
                if name.starts_with("word/media/") {
                    let mut buf = Vec::new();
                    entry.read_to_end(&mut buf).unwrap();
                    assert!(!buf.windows(18).any(|w| w == b"SECRET_SQLITE_LEAK"));
                    media.push(name);
                }
            }
            assert_eq!(media.len(), 1);
        }
    }

    #[tokio::test]
    async fn export_artifact_rejects_multi_artifact_html_containing_interactive_html() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_artifact(&state, "art_doc", "Notes", "# Doc");
        {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "Interactive Course", None).unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_int', ?1, 'interactive.custom', 'learn', 'interactive_html', 'Sim', 'en-US', NULL, '<html><body>hi</body></html>', '{}', ?2, ?2)",
                params![course.id, now],
            )
            .unwrap();
        }

        let err = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_doc".to_string(), "art_int".to_string()],
                format: ExportFormat::Html,
                output_path: dir.path().join("combined.html").to_string_lossy().into_owned(),
                include_citations: false,
                title: None,


            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[tokio::test]
    async fn export_artifact_rejects_interactive_html_as_markdown_before_creating_parent_dir() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "Interactive Guard", None).unwrap();
            conn.execute(
                "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_ihtml', ?1, 'interactive.custom', 'learn', 'interactive_html', 'Sim', 'en-US', NULL, '<html><body>Sim</body></html>', '{}', ?2, ?2)",
                params![course.id, now],
            )
            .unwrap();
        }

        let uncreated_parent = dir.path().join("should_not_exist_dir");
        let bad_target = uncreated_parent.join("sim.md");
        let err = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_ihtml".to_string()],
                format: ExportFormat::Markdown,
                output_path: bad_target.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,


            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
        assert!(
            !uncreated_parent.exists(),
            "failed artifact-type validation must not create target parent directory"
        );
    }
}
