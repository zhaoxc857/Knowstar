pub mod anki;
pub mod discovery;
pub mod docx;
pub mod html;
pub mod image_util;
pub mod latex;
pub mod markdown;
pub mod mindmap;
pub mod obsidian;
pub mod pdf;
pub mod preprocess;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::{AcademicBibliography, build_academic_bibliography};
use crate::research::library::{
    research_paper_get, research_paper_get_by_material, research_paper_list,
};
use crate::research::types::{PaperListFilter, PaperView};
use crate::settings::get_settings;
use crate::state::AppState;
use crate::tasks::{ArtifactDetail, ResolvedChunk, artifact_get};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Markdown,
    MarkdownZip,
    Docx,
    Pdf,
    Html,
    LatexZip,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcademicVenue {
    #[default]
    Generic,
    Neurips,
    Iclr,
    Acl,
    Ieee,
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
    #[serde(default, alias = "academicVenue")]
    pub venue: Option<AcademicVenue>,
    #[serde(default, alias = "researchProjectId")]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportResult {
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

pub(crate) fn collect_linked_academic_bibliography(
    conn: &Connection,
    artifacts: &[ArtifactDetail],
    explicit_project_id: Option<&str>,
    include_citations: bool,
) -> AppResult<Option<AcademicBibliography>> {
    if !include_citations {
        return Ok(None);
    }

    let mut project_ids: Vec<String> = Vec::new();
    let mut seen_projects: HashSet<String> = HashSet::new();
    let mut paper_ids: Vec<String> = Vec::new();
    let mut seen_papers: HashSet<String> = HashSet::new();
    let mut material_ids: Vec<String> = Vec::new();
    let mut seen_materials: HashSet<String> = HashSet::new();

    let push_project = |pid: &str, list: &mut Vec<String>, seen: &mut HashSet<String>| {
        let trimmed = pid.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            list.push(trimmed.to_string());
        }
    };
    let push_paper = |pid: &str, list: &mut Vec<String>, seen: &mut HashSet<String>| {
        let trimmed = pid.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            list.push(trimmed.to_string());
        }
    };
    let push_material = |mid: &str, list: &mut Vec<String>, seen: &mut HashSet<String>| {
        let trimmed = mid.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            list.push(trimmed.to_string());
        }
    };

    if let Some(pid) = explicit_project_id {
        push_project(pid, &mut project_ids, &mut seen_projects);
    }

    let mut has_research_artifact = explicit_project_id
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());

    for art in artifacts {
        if art.summary.stage == "research" {
            has_research_artifact = true;
        }
        if let Some(ref mid) = art.summary.material_id {
            push_material(mid, &mut material_ids, &mut seen_materials);
        }
        for chunk in art.citations.values() {
            push_material(&chunk.material_id, &mut material_ids, &mut seen_materials);
        }
        if let Ok(meta) = serde_json::from_str::<serde_json::Value>(&art.metadata_json) {
            if let Some(pid) = meta.get("researchProjectId").and_then(|v| v.as_str()) {
                push_project(pid, &mut project_ids, &mut seen_projects);
                has_research_artifact = true;
            }
            if let Some(pid) = meta.get("paperId").and_then(|v| v.as_str()) {
                push_paper(pid, &mut paper_ids, &mut seen_papers);
                has_research_artifact = true;
            }
            if let Some(arr) = meta.get("paperIds").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(pid) = item.as_str() {
                        push_paper(pid, &mut paper_ids, &mut seen_papers);
                        has_research_artifact = true;
                    }
                }
            }
        }
        if let Some(ref tid) = art.summary.task_id
            && let Some((scope_kind, scope_id)) = conn
                .query_row(
                    "SELECT scope_kind, scope_id FROM task WHERE id = ?1",
                    [tid],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?
        {
            match scope_kind.as_str() {
                "research_project" => {
                    push_project(&scope_id, &mut project_ids, &mut seen_projects);
                    has_research_artifact = true;
                }
                "paper" => {
                    push_paper(&scope_id, &mut paper_ids, &mut seen_papers);
                    has_research_artifact = true;
                }
                _ => {}
            }
        }
    }

    let mut papers: Vec<PaperView> = Vec::new();
    let mut loaded_paper_ids: HashSet<String> = HashSet::new();

    for pid in &project_ids {
        if let Ok(resp) = research_paper_list(
            conn,
            Some(PaperListFilter {
                project_id: Some(pid.clone()),
                limit: Some(500),
                offset: Some(0),
                ..Default::default()
            }),
        ) {
            for p in resp.items {
                if loaded_paper_ids.insert(p.id.clone()) {
                    papers.push(p);
                }
            }
        }
    }

    for pid in &paper_ids {
        if !loaded_paper_ids.contains(pid)
            && let Ok(p) = research_paper_get(conn, pid)
            && loaded_paper_ids.insert(p.id.clone())
        {
            papers.push(p);
        }
    }

    for mid in &material_ids {
        if let Ok(Some(p)) = research_paper_get_by_material(conn, mid)
            && loaded_paper_ids.insert(p.id.clone())
        {
            papers.push(p);
        }
    }

    // If this is a research artifact or contains `@citekey` markers and we haven't found linked
    // papers yet, check library papers whose citekey appears in the markdown.
    if papers.is_empty()
        && (has_research_artifact || artifacts.iter().any(|a| a.content_md.contains('@')))
        && let Ok(resp) = research_paper_list(
            conn,
            Some(PaperListFilter {
                limit: Some(500),
                offset: Some(0),
                ..Default::default()
            }),
        )
    {
        let full_bib = build_academic_bibliography(&resp.items);
        let matched_ids: HashSet<&str> = full_bib
            .entries
            .iter()
            .filter(|entry| {
                let key_pat = format!("@{}", entry.citekey);
                artifacts.iter().any(|a| {
                    a.content_md.contains(&key_pat)
                        || entry
                            .aliases
                            .iter()
                            .any(|al| a.content_md.contains(&format!("@{al}")))
                })
            })
            .map(|e| e.paper_id.as_str())
            .collect();
        for p in resp.items {
            if matched_ids.contains(p.id.as_str()) && loaded_paper_ids.insert(p.id.clone()) {
                papers.push(p);
            }
        }
    }

    if papers.is_empty() {
        Ok(None)
    } else {
        Ok(Some(build_academic_bibliography(&papers)))
    }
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

    let (settings, artifacts, academic_bib) = {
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
        let bib = if has_interactive {
            None
        } else {
            collect_linked_academic_bibliography(
                &conn,
                &loaded,
                req.project_id.as_deref(),
                req.include_citations,
            )?
        };
        (settings, loaded, bib)
    };

    // Validate required external tools BEFORE creating any directories or touching output_path.
    match req.format {
        ExportFormat::Docx => {
            discovery::resolve_pandoc_with_data_dir(
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )?;
        }
        ExportFormat::Pdf => {
            discovery::resolve_pandoc_with_data_dir(
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )?;
            discovery::resolve_typst_with_data_dir(
                &settings,
                state.resource_dir.as_deref(),
                Some(&state.data_dir),
            )?;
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

    match req.format {
        ExportFormat::Markdown => markdown::export_markdown_with_bibliography(
            &combined_md,
            &merged_citations,
            academic_bib.as_ref(),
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
            academic_bib.as_ref(),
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
                academic_bib.as_ref(),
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
                academic_bib.as_ref(),
                req.venue,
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
        ExportFormat::LatexZip => latex::export_latex_zip(
            &doc_title,
            &combined_md,
            &merged_citations,
            academic_bib.as_ref(),
            req.include_citations,
            req.venue.unwrap_or_default(),
            &out_lang,
            &output_path,
            artifact_count,
            Some(&state.data_dir),
        ),
        ExportFormat::Html => {
            if artifacts.len() == 1 && artifacts[0].summary.output_type == "interactive_html" {
                html::export_interactive_html(&artifacts[0].content_md, &output_path, artifact_count)
            } else {
                html::export_markdown_html_with_bibliography(
                    &doc_title,
                    &combined_md,
                    &merged_citations,
                    academic_bib.as_ref(),
                    req.include_citations,
                    &out_lang,
                    &output_path,
                    artifact_count,
                    Some(&state.data_dir),
                )
            }
        }
    }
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

    fn make_state(data_dir: &std::path::Path) -> Arc<AppState> {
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

    fn seed_artifact(state: &AppState, id: &str, title: &str, content_md: &str) {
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
                venue: None,
                project_id: None,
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
                venue: None,
                project_id: None,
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
                venue: None,
                project_id: None,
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
                    venue: None,
                    project_id: None,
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
                venue: None,
                project_id: None,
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
                venue: None,
                project_id: None,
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

        // 3. LatexZip
        let out_latex = dir.path().join("out_latex.zip");
        let res_latex = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec![aid.clone()],
                format: ExportFormat::LatexZip,
                output_path: out_latex.to_string_lossy().into_owned(),
                include_citations: false,
                title: None,
                venue: Some(AcademicVenue::Neurips),
                project_id: None,
            },
        )
        .await
        .unwrap();
        assert!(res_latex.warnings.contains(&"asset_skipped".to_string()));
        let mut lza = ZipArchive::new(std::fs::File::open(&out_latex).unwrap()).unwrap();
        for i in 0..lza.len() {
            let mut entry = lza.by_index(i).unwrap();
            let name = entry.name().unwrap().to_string();
            assert!(!name.contains("ks.db"), "ks.db must not be bundled in latex zip: {name}");
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf).unwrap();
            assert!(!buf.windows(18).any(|w| w == b"SECRET_SQLITE_LEAK"));
        }

        // 4. Docx (when pandoc is available)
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
                    venue: None,
                    project_id: None,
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
                venue: None,
                project_id: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[test]
    fn export_request_serde_is_backward_compatible_and_supports_latex_zip_and_venues() {
        let legacy: ExportArtifactRequest = serde_json::from_str(
            r#"{"artifactIds":["a1"],"format":"pdf","outputPath":"out.pdf"}"#,
        )
        .unwrap();
        assert_eq!(legacy.format, ExportFormat::Pdf);
        assert!(legacy.include_citations);
        assert_eq!(legacy.venue, None);
        assert_eq!(legacy.project_id, None);

        let academic: ExportArtifactRequest = serde_json::from_str(
            r#"{"artifactIds":["a1"],"format":"latex_zip","outputPath":"paper.zip","venue":"neurips","projectId":"proj_1"}"#,
        )
        .unwrap();
        assert_eq!(academic.format, ExportFormat::LatexZip);
        assert_eq!(academic.venue, Some(AcademicVenue::Neurips));
        assert_eq!(academic.project_id.as_deref(), Some("proj_1"));
    }

    #[tokio::test]
    async fn export_artifact_resolves_research_project_bib_for_latex_zip_and_pdf() {
        use std::io::Read;
        use zip::ZipArchive;

        use crate::research::library::{research_paper_create, research_paper_link_material, research_project_upsert};
        use crate::research::types::{PaperCreateInput, ResearchProjectInput};

        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        let project_id;
        {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "Research Library", None).unwrap();
            let proj = research_project_upsert(
                &conn,
                ResearchProjectInput {
                    title: "Transformers Survey".to_string(),
                    ..Default::default()
                },
            )
            .unwrap();
            project_id = proj.id.clone();

            conn.execute(
                "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
                 VALUES ('mat_vaswani', ?1, 'pdf', 'Attention.pdf', 'att.pdf', 'abc', 'ready', ?2, ?2)",
                params![course.id, now],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO section (id, material_id, title, level, ord, page_start, page_end)
                 VALUES ('sec_vaswani', 'mat_vaswani', 'Scaled Dot-Product Attention', 1, 1, 3, 4)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO chunk (id, material_id, section_id, ord, text, page_start, page_end, token_count)
                 VALUES ('ck_vaswani', 'mat_vaswani', 'sec_vaswani', 1, 'Attention maps queries and keys.', 3, 3, 10)",
                [],
            )
            .unwrap();

            let paper = research_paper_create(
                &conn,
                PaperCreateInput {
                    project_id: Some(proj.id.clone()),
                    title: "Attention Is All You Need".to_string(),
                    authors: Some(vec!["Ashish Vaswani".to_string(), "Noam Shazeer".to_string()]),
                    year: Some(2017),
                    venue: Some("NeurIPS".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            research_paper_link_material(&conn, &paper.id, "mat_vaswani").unwrap();

            let md = "# Literature Review\n\nSelf-attention improves parallelism [[cite:ck_vaswani|p.3]]. Also see @vaswani2017attention.\n";
            conn.execute(
                "INSERT INTO artifact (id, course_id, material_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_res_1', ?1, NULL, 'ks.research.literature-review', 'research', 'document', 'Survey Draft', 'en-US', 'standard', ?2, ?3, ?4, ?4)",
                params![
                    course.id,
                    md,
                    format!(r#"{{"researchProjectId":"{}"}}"#, proj.id),
                    now
                ],
            )
            .unwrap();
        }

        // 1. LaTeX ZIP with NeurIPS venue
        let out_zip = dir.path().join("survey_neurips.zip");
        let res_zip = export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_res_1".to_string()],
                format: ExportFormat::LatexZip,
                output_path: out_zip.to_string_lossy().into_owned(),
                include_citations: true,
                title: None,
                venue: Some(AcademicVenue::Neurips),
                project_id: Some(project_id.clone()),
            },
        )
        .await
        .unwrap();
        assert_eq!(res_zip.format, ExportFormat::LatexZip);
        assert_eq!(res_zip.missing_citations, 0);

        let mut za = ZipArchive::new(std::fs::File::open(&out_zip).unwrap()).unwrap();
        let mut main_tex = String::new();
        let mut refs_bib = String::new();
        za.by_name("main.tex").unwrap().read_to_string(&mut main_tex).unwrap();
        za.by_name("references.bib").unwrap().read_to_string(&mut refs_bib).unwrap();
        assert!(main_tex.contains(r"\citep[p.~3]{vaswani2017attention}"));
        assert!(main_tex.contains(r"\citet{vaswani2017attention}"));
        assert!(refs_bib.contains("@inproceedings{vaswani2017attention,"));

        // 2. PDF via Pandoc+Typst with academic bibliography enabled (when tools present)
        let settings = crate::settings::AppSettings::default();
        if discovery::resolve_pandoc(&settings, None).is_ok()
            && discovery::resolve_typst(&settings, None).is_ok()
        {
            let out_pdf = dir.path().join("survey.pdf");
            let res_pdf = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec!["art_res_1".to_string()],
                    format: ExportFormat::Pdf,
                    output_path: out_pdf.to_string_lossy().into_owned(),
                    include_citations: true,
                    title: None,
                    venue: Some(AcademicVenue::Ieee),
                    project_id: Some(project_id.clone()),
                },
            )
            .await
            .unwrap();
            assert_eq!(res_pdf.format, ExportFormat::Pdf);
            assert_eq!(res_pdf.missing_citations, 0);
            let pdf_bytes = std::fs::read(&out_pdf).unwrap();
            assert!(pdf_bytes.starts_with(b"%PDF-"));
        }

        // 3. Markdown & HTML academic bibliography appendix and @citekey anchor links
        let out_md = dir.path().join("survey.md");
        export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_res_1".to_string()],
                format: ExportFormat::Markdown,
                output_path: out_md.to_string_lossy().into_owned(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: Some(project_id.clone()),
            },
        )
        .await
        .unwrap();
        let md_out = std::fs::read_to_string(&out_md).unwrap();
        assert!(md_out.contains("[@vaswani2017attention](#ref-vaswani2017attention)"));
        assert!(md_out.contains("- **[vaswani2017attention]**"));
        assert!(md_out.contains("*Attention Is All You Need*"));

        let out_html = dir.path().join("survey.html");
        export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["art_res_1".to_string()],
                format: ExportFormat::Html,
                output_path: out_html.to_string_lossy().into_owned(),
                include_citations: true,
                title: None,
                venue: None,
                project_id: Some(project_id.clone()),
            },
        )
        .await
        .unwrap();
        let html_out = std::fs::read_to_string(&out_html).unwrap();
        assert!(html_out.contains("<a href=\"#ref-vaswani2017attention\">@vaswani2017attention</a>"));
        assert!(html_out.contains("<li id=\"ref-vaswani2017attention\">"));

        // 4. DOCX with Pandoc --citeproc (when pandoc is available)
        if discovery::resolve_pandoc(&settings, None).is_ok() {
            let out_docx = dir.path().join("survey.docx");
            let res_docx = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec!["art_res_1".to_string()],
                    format: ExportFormat::Docx,
                    output_path: out_docx.to_string_lossy().into_owned(),
                    include_citations: true,
                    title: None,
                    venue: None,
                    project_id: Some(project_id),
                },
            )
            .await
            .unwrap();
            assert_eq!(res_docx.format, ExportFormat::Docx);
            let mut dza = ZipArchive::new(std::fs::File::open(&out_docx).unwrap()).unwrap();
            let mut doc_xml = String::new();
            dza.by_name("word/document.xml")
                .unwrap()
                .read_to_string(&mut doc_xml)
                .unwrap();
            assert!(doc_xml.contains("Attention Is All You Need"));
            assert!(doc_xml.contains("Vaswani"));
        }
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
                venue: None,
                project_id: None,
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
