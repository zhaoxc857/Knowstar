use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};
use crate::export::image_util::read_bounded_local_image;
use crate::export::preprocess::{PreprocessTarget, preprocess_knowstar_doc_with_bib};
use crate::export::{atomic_write_bytes, collect_linked_academic_bibliography};
use crate::settings::get_settings;
use crate::state::AppState;
use crate::tasks::{ArtifactDetail, artifact_get};

const MAX_SCAN_NOTES_FOR_ID: usize = 500;
const FRONTMATTER_PEEK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianPushRequest {
    pub artifact_ids: Vec<String>,
    #[serde(default)]
    pub vault_path: Option<String>,
    #[serde(default)]
    pub subfolder: Option<String>,
    #[serde(default)]
    pub assets_dir: Option<String>,
    #[serde(default)]
    pub include_citations: Option<bool>,
    #[serde(default)]
    pub use_wikilink_embeds: Option<bool>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianPushResult {
    pub vault_path: String,
    pub note_paths: Vec<String>,
    pub updated_existing_count: usize,
    pub created_count: usize,
    pub copied_assets_count: usize,
    pub bytes_written: u64,
    pub warnings: Vec<String>,
}

fn validate_safe_relative_subpath(raw: &str, field_name: &str) -> AppResult<PathBuf> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_matches('/');
    if trimmed.is_empty() {
        return Ok(PathBuf::new());
    }
    let mut out = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.contains('\0') || s == "." || s == ".." {
                    return Err(AppError::invalid_input(format!(
                        "{field_name} contains unsafe path segment: '{raw}'"
                    )));
                }
                out.push(seg);
            }
            _ => {
                return Err(AppError::invalid_input(format!(
                    "{field_name} must be a relative path inside the Obsidian vault: '{raw}'"
                )));
            }
        }
    }
    Ok(out)
}

fn ensure_dir_inside_vault(vault_root: &Path, rel: &Path) -> AppResult<PathBuf> {
    let mut cur = vault_root.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        if let Ok(meta) = std::fs::symlink_metadata(&cur)
            && meta.file_type().is_symlink()
        {
            return Err(AppError::invalid_input(
                "Target directory inside Obsidian vault must not be a symlink",
            ));
        }
    }
    let target = if rel.as_os_str().is_empty() {
        vault_root.to_path_buf()
    } else {
        vault_root.join(rel)
    };
    std::fs::create_dir_all(&target).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to create Obsidian target directory {}: {e}",
            target.display()
        ))
    })?;
    let target_meta = std::fs::symlink_metadata(&target).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to inspect Obsidian target directory {}: {e}",
            target.display()
        ))
    })?;
    if target_meta.file_type().is_symlink() {
        return Err(AppError::invalid_input(
            "Target directory inside Obsidian vault must not be a symlink",
        ));
    }
    let canon = std::fs::canonicalize(&target).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to resolve Obsidian target directory {}: {e}",
            target.display()
        ))
    })?;
    if !canon.starts_with(vault_root) {
        return Err(AppError::invalid_input(
            "Target directory escapes configured Obsidian vault root",
        ));
    }
    Ok(canon)
}

fn ensure_safe_vault_file_target(dest: &Path, vault_root: &Path) -> AppResult<bool> {
    match std::fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AppError::invalid_input(format!(
                    "Refusing to overwrite symlink inside Obsidian vault: {}",
                    dest.display()
                )));
            }
            if meta.is_dir() {
                return Err(AppError::invalid_input(format!(
                    "Target Obsidian file path is a directory: {}",
                    dest.display()
                )));
            }
            let canon = std::fs::canonicalize(dest).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to resolve Obsidian file {}: {e}",
                    dest.display()
                ))
            })?;
            if !canon.starts_with(vault_root) {
                return Err(AppError::invalid_input(
                    "Target Obsidian file escapes configured vault root",
                ));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dest.parent() {
                let p_meta = std::fs::symlink_metadata(parent).map_err(|err| {
                    AppError::export_failed(format!(
                        "Failed to inspect Obsidian parent directory {}: {err}",
                        parent.display()
                    ))
                })?;
                if p_meta.file_type().is_symlink() {
                    return Err(AppError::invalid_input(
                        "Target parent directory inside Obsidian vault must not be a symlink",
                    ));
                }
                let canon_parent = std::fs::canonicalize(parent).map_err(|err| {
                    AppError::export_failed(format!(
                        "Failed to resolve Obsidian parent directory {}: {err}",
                        parent.display()
                    ))
                })?;
                if !canon_parent.starts_with(vault_root) {
                    return Err(AppError::invalid_input(
                        "Target directory escapes configured Obsidian vault root",
                    ));
                }
            }
            Ok(false)
        }
        Err(e) => Err(AppError::export_failed(format!(
            "Failed to inspect Obsidian target {}: {e}",
            dest.display()
        ))),
    }
}

fn is_windows_reserved_device_stem(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_matches(|c: char| c == ' ' || c == '.');
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM\u{00b9}"
            | "COM\u{00b2}"
            | "COM\u{00b3}"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT\u{00b9}"
            | "LPT\u{00b2}"
            | "LPT\u{00b3}"
    )
}

fn sanitize_note_filename(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '#' | '^' | '[' | ']') {
                '-'
            } else {
                c
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c| c == '.' || c == ' ')
        .chars()
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "KnowStar Note".to_string()
    } else if is_windows_reserved_device_stem(&cleaned) {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

fn sanitize_frontmatter_scalar(raw: &str) -> String {
    let mut mapped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            mapped.push(' ');
        } else if !ch.is_control() {
            mapped.push(ch);
        }
    }
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sanitize_yaml_value(val: serde_yaml_ng::Value) -> serde_yaml_ng::Value {
    match val {
        serde_yaml_ng::Value::String(s) => {
            serde_yaml_ng::Value::String(sanitize_frontmatter_scalar(&s))
        }
        serde_yaml_ng::Value::Sequence(seq) => {
            serde_yaml_ng::Value::Sequence(seq.into_iter().map(sanitize_yaml_value).collect())
        }
        serde_yaml_ng::Value::Mapping(map) => {
            let mut clean_map = serde_yaml_ng::Mapping::new();
            for (k, v) in map {
                clean_map.insert(sanitize_yaml_value(k), sanitize_yaml_value(v));
            }
            serde_yaml_ng::Value::Mapping(clean_map)
        }
        other => other,
    }
}

fn short_sha8(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}

fn format_iso_date(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%d").to_string())
}

fn format_iso_timestamp(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_else(|| Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn split_existing_frontmatter(md: &str) -> (Option<serde_yaml_ng::Mapping>, String) {
    let normalized = md.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut lines = normalized.lines();
    let Some(first) = lines.next() else {
        return (None, String::new());
    };
    if first.trim() != "---" {
        return (None, normalized);
    }
    let mut fm_lines = Vec::new();
    let mut closed = false;
    for line in &mut lines {
        let t = line.trim();
        if t == "---" || t == "..." {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }
    if !closed {
        return (None, normalized);
    }
    let fm_str = fm_lines.join("\n");
    match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&fm_str) {
        Ok(serde_yaml_ng::Value::Mapping(m)) => {
            let body = lines.collect::<Vec<_>>().join("\n");
            (Some(m), body.trim_start_matches('\n').to_string())
        }
        _ => (None, normalized),
    }
}

fn extract_knowstar_artifact_id_from_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(4096);
    file.take(FRONTMATTER_PEEK_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    let head = String::from_utf8_lossy(&buf);
    let (fm_opt, _) = split_existing_frontmatter(&head);
    let map = fm_opt?;
    let raw_id = map
        .get(serde_yaml_ng::Value::String(
            "knowstar_artifact_id".to_string(),
        ))
        .and_then(|v| v.as_str())?;
    let cleaned = sanitize_frontmatter_scalar(raw_id);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn find_existing_note_by_artifact_id(dir: &Path, artifact_id: &str) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|res| res.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .collect();
    entries.sort();
    entries
        .into_iter()
        .take(MAX_SCAN_NOTES_FOR_ID)
        .find(|path| extract_knowstar_artifact_id_from_file(path).as_deref() == Some(artifact_id))
}

fn compute_relative_posix_path(from_dir: &Path, to_file: &Path) -> String {
    let from_comps: Vec<_> = from_dir.components().collect();
    let to_comps: Vec<_> = to_file.components().collect();
    let mut common = 0usize;
    while common < from_comps.len()
        && common < to_comps.len()
        && from_comps[common] == to_comps[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &to_comps[common..] {
        parts.push(comp.as_os_str().to_string_lossy().to_string());
    }
    parts.join("/")
}

fn rewrite_obsidian_asset_links(
    markdown: &str,
    asset_rewrites: &HashMap<String, (String, String)>,
    use_wikilink_embeds: bool,
) -> String {
    let mut out = markdown.to_string();
    for (archive_rel, (file_name, rel_posix)) in asset_rewrites {
        if use_wikilink_embeds {
            // Rewrite `![alt](assets/1_img.png)` -> `![[abcd1234_img.png]]`
            let mut next = String::with_capacity(out.len());
            let mut rest = out.as_str();
            let needle = format!("]({archive_rel})");
            while let Some(end_idx) = rest.find(&needle) {
                if let Some(open_img) = rest[..end_idx].rfind("![")
                    && !rest[open_img + 2..end_idx].contains('\n')
                {
                    next.push_str(&rest[..open_img]);
                    next.push_str(&format!("![[{file_name}]]"));
                    rest = &rest[end_idx + needle.len()..];
                    continue;
                }
                next.push_str(&rest[..end_idx + needle.len()]);
                rest = &rest[end_idx + needle.len()..];
            }
            next.push_str(rest);
            out = next;
        } else {
            let encoded = rel_posix.replace(' ', "%20");
            out = out.replace(&format!("({archive_rel})"), &format!("({encoded})"));
        }
    }
    out
}

fn build_obsidian_frontmatter_document(
    artifact: &ArtifactDetail,
    body_markdown: &str,
    course_title: Option<&str>,
    project_title: Option<&str>,
    extra_tags: &[String],
) -> String {
    let (existing_fm, clean_body) = split_existing_frontmatter(body_markdown);
    let mut map = match existing_fm {
        Some(m) => match sanitize_yaml_value(serde_yaml_ng::Value::Mapping(m)) {
            serde_yaml_ng::Value::Mapping(cleaned) => cleaned,
            _ => serde_yaml_ng::Mapping::new(),
        },
        None => serde_yaml_ng::Mapping::new(),
    };

    map.insert(
        serde_yaml_ng::Value::String("title".to_string()),
        serde_yaml_ng::Value::String(sanitize_frontmatter_scalar(&artifact.summary.title)),
    );
    map.insert(
        serde_yaml_ng::Value::String("knowstar_artifact_id".to_string()),
        serde_yaml_ng::Value::String(sanitize_frontmatter_scalar(&artifact.summary.id)),
    );
    map.insert(
        serde_yaml_ng::Value::String("knowstar_stage".to_string()),
        serde_yaml_ng::Value::String(sanitize_frontmatter_scalar(&artifact.summary.stage)),
    );
    map.insert(
        serde_yaml_ng::Value::String("knowstar_skill".to_string()),
        serde_yaml_ng::Value::String(sanitize_frontmatter_scalar(&artifact.summary.skill_id)),
    );
    if let Some(ct) = course_title
        .map(sanitize_frontmatter_scalar)
        .filter(|s| !s.is_empty())
    {
        map.insert(
            serde_yaml_ng::Value::String("course".to_string()),
            serde_yaml_ng::Value::String(ct),
        );
    }
    if let Some(pt) = project_title
        .map(sanitize_frontmatter_scalar)
        .filter(|s| !s.is_empty())
    {
        map.insert(
            serde_yaml_ng::Value::String("research_project".to_string()),
            serde_yaml_ng::Value::String(pt),
        );
    }
    map.insert(
        serde_yaml_ng::Value::String("created".to_string()),
        serde_yaml_ng::Value::String(format_iso_date(artifact.summary.created_at)),
    );
    map.insert(
        serde_yaml_ng::Value::String("updated".to_string()),
        serde_yaml_ng::Value::String(format_iso_timestamp(artifact.summary.updated_at)),
    );

    let mut tag_set: Vec<String> = Vec::new();
    let mut seen_tags: HashSet<String> = HashSet::new();
    let mut push_tag = |raw: &str| {
        let cleaned = sanitize_frontmatter_scalar(raw)
            .trim_start_matches('#')
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        if !cleaned.is_empty() && seen_tags.insert(cleaned.to_ascii_lowercase()) {
            tag_set.push(cleaned);
        }
    };
    if let Some(serde_yaml_ng::Value::Sequence(seq)) =
        map.get(serde_yaml_ng::Value::String("tags".to_string()))
    {
        for item in seq {
            if let Some(s) = item.as_str() {
                push_tag(s);
            }
        }
    }
    push_tag("knowstar");
    push_tag(&artifact.summary.stage);
    for t in extra_tags {
        push_tag(t);
    }
    map.insert(
        serde_yaml_ng::Value::String("tags".to_string()),
        serde_yaml_ng::Value::Sequence(
            tag_set
                .into_iter()
                .map(serde_yaml_ng::Value::String)
                .collect(),
        ),
    );

    let fm_yaml = serde_yaml_ng::to_string(&serde_yaml_ng::Value::Mapping(map)).unwrap_or_default();
    format!("---\n{}---\n\n{}\n", fm_yaml, clean_body.trim())
}

pub fn obsidian_push_artifacts(
    state: &AppState,
    req: ObsidianPushRequest,
) -> AppResult<ObsidianPushResult> {
    if req.artifact_ids.is_empty() {
        return Err(AppError::invalid_input("artifactIds must not be empty"));
    }

    let include_citations = req.include_citations.unwrap_or(true);
    let use_wikilink_embeds = req.use_wikilink_embeds.unwrap_or(true);
    let extra_tags = req.tags.unwrap_or_default();

    let (settings, artifacts, course_titles, project_titles, academic_bib) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let settings = get_settings(&conn)?;
        let mut loaded = Vec::with_capacity(req.artifact_ids.len());
        let mut c_titles: HashMap<String, String> = HashMap::new();
        let mut p_titles: HashMap<String, String> = HashMap::new();

        for id in &req.artifact_ids {
            let art = artifact_get(&conn, id)?;
            if art.summary.output_type == "interactive_html" {
                return Err(AppError::invalid_input(
                    "Interactive HTML artifacts cannot be pushed to Obsidian Markdown vault",
                ));
            }
            if let Some(ref cid) = art.summary.course_id
                && !c_titles.contains_key(cid)
                && let Ok(Some(title)) = conn
                    .query_row(
                        "SELECT title FROM course WHERE id = ?1 AND is_implicit = 0 AND deleted_at IS NULL",
                        [cid],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()
            {
                c_titles.insert(cid.clone(), title);
            }
            if let Ok(meta) = serde_json::from_str::<serde_json::Value>(&art.metadata_json)
                && let Some(pid) = meta.get("researchProjectId").and_then(|v| v.as_str())
                && !p_titles.contains_key(pid)
                && let Ok(Some(title)) = conn
                    .query_row(
                        "SELECT title FROM research_project WHERE id = ?1 AND deleted_at IS NULL",
                        [pid],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()
            {
                p_titles.insert(pid.to_string(), title);
            }
            loaded.push(art);
        }

        if let Some(ref pid) = req.project_id
            && !p_titles.contains_key(pid)
            && let Ok(Some(title)) = conn
                .query_row(
                    "SELECT title FROM research_project WHERE id = ?1 AND deleted_at IS NULL",
                    [pid],
                    |r| r.get::<_, String>(0),
                )
                .optional()
        {
            p_titles.insert(pid.clone(), title);
        }

        let bib = collect_linked_academic_bibliography(
            &conn,
            &loaded,
            req.project_id.as_deref(),
            include_citations,
        )?;
        (settings, loaded, c_titles, p_titles, bib)
    };

    let raw_vault = req
        .vault_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(settings.obsidian_vault_path.as_deref())
        .ok_or_else(|| AppError::invalid_input("Obsidian vault path is not configured"))?;

    let vault_path_buf = PathBuf::from(raw_vault);
    let vault_meta = std::fs::symlink_metadata(&vault_path_buf)
        .map_err(|_| AppError::file_not_found(raw_vault))?;
    if vault_meta.file_type().is_symlink() {
        return Err(AppError::invalid_input(
            "Obsidian vault path must not be a symlink",
        ));
    }
    if !vault_meta.is_dir() {
        return Err(AppError::file_not_found(raw_vault));
    }
    let vault_root = std::fs::canonicalize(&vault_path_buf).map_err(|e| {
        AppError::export_failed(format!("Failed to resolve Obsidian vault directory: {e}"))
    })?;

    let rel_subfolder = validate_safe_relative_subpath(
        req.subfolder.as_deref().unwrap_or(""),
        "subfolder",
    )?;
    let rel_assets = validate_safe_relative_subpath(
        req.assets_dir
            .as_deref()
            .or(settings.obsidian_assets_dir.as_deref())
            .unwrap_or("assets"),
        "assetsDir",
    )?;

    let target_note_dir = ensure_dir_inside_vault(&vault_root, &rel_subfolder)?;
    let target_assets_dir = ensure_dir_inside_vault(&vault_root, &rel_assets)?;

    let mut note_paths = Vec::with_capacity(artifacts.len());
    let mut updated_existing_count = 0usize;
    let mut created_count = 0usize;
    let mut copied_assets_count = 0usize;
    let mut bytes_written = 0u64;
    let mut warnings: Vec<String> = Vec::new();
    let mut seen_warnings: HashSet<String> = HashSet::new();

    for art in &artifacts {
        let out_lang = if art.summary.out_lang.trim().is_empty() {
            settings.ui_lang.as_str()
        } else {
            art.summary.out_lang.as_str()
        };
        let preprocessed = preprocess_knowstar_doc_with_bib(
            &art.content_md,
            &art.citations,
            academic_bib.as_ref(),
            include_citations,
            out_lang,
            PreprocessTarget::ObsidianMarkdown,
            Some(&state.data_dir),
        );
        for w in preprocessed.warnings {
            if seen_warnings.insert(w.clone()) {
                warnings.push(w);
            }
        }

        let mut asset_rewrites: HashMap<String, (String, String)> = HashMap::new();
        for asset in &preprocessed.assets {
            let bytes = if let Some(ref transcoded) = asset.transcoded_bytes {
                transcoded.clone()
            } else {
                read_bounded_local_image(&asset.source_path).map_err(|e| {
                    AppError::export_failed(format!(
                        "Failed to read asset {}: {e}",
                        asset.source_path.display()
                    ))
                })?
            };
            let orig_name = Path::new(&asset.archive_rel_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("asset.png");
            let hashed_name = format!("{}_{}", short_sha8(&bytes), orig_name);
            let dest_asset = target_assets_dir.join(&hashed_name);
            let asset_exists = ensure_safe_vault_file_target(&dest_asset, &vault_root)?;
            if !asset_exists {
                bytes_written += atomic_write_bytes(&dest_asset, &bytes)?;
                copied_assets_count += 1;
            }
            let rel_posix = compute_relative_posix_path(&target_note_dir, &dest_asset);
            asset_rewrites.insert(asset.archive_rel_path.clone(), (hashed_name, rel_posix));
        }

        let body_rewritten = rewrite_obsidian_asset_links(
            &preprocessed.markdown,
            &asset_rewrites,
            use_wikilink_embeds,
        );

        let course_title = art
            .summary
            .course_id
            .as_deref()
            .and_then(|cid| course_titles.get(cid))
            .map(String::as_str);
        let project_title = serde_json::from_str::<serde_json::Value>(&art.metadata_json)
            .ok()
            .and_then(|m| {
                m.get("researchProjectId")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| req.project_id.clone())
            .and_then(|pid| project_titles.get(&pid).cloned());

        let final_doc = build_obsidian_frontmatter_document(
            art,
            &body_rewritten,
            course_title,
            project_title.as_deref(),
            &extra_tags,
        );

        let (dest_note, is_update) =
            if let Some(existing_path) =
                find_existing_note_by_artifact_id(&target_note_dir, &art.summary.id)
            {
                ensure_safe_vault_file_target(&existing_path, &vault_root)?;
                (existing_path, true)
            } else {
                let base_name = sanitize_note_filename(&art.summary.title);
                let mut candidate = target_note_dir.join(format!("{base_name}.md"));
                let mut suffix = 2usize;
                while candidate.exists() || std::fs::symlink_metadata(&candidate).is_ok() {
                    if std::fs::symlink_metadata(&candidate)
                        .is_ok_and(|m| !m.file_type().is_symlink())
                        && extract_knowstar_artifact_id_from_file(&candidate).as_deref()
                            == Some(art.summary.id.as_str())
                    {
                        break;
                    }
                    candidate = target_note_dir.join(format!("{base_name}-{suffix}.md"));
                    suffix += 1;
                }
                let is_existing = ensure_safe_vault_file_target(&candidate, &vault_root)?;
                (candidate, is_existing)
            };

        bytes_written += atomic_write_bytes(&dest_note, final_doc.as_bytes())?;
        if is_update {
            updated_existing_count += 1;
        } else {
            created_count += 1;
        }
        note_paths.push(dest_note.to_string_lossy().into_owned());
    }

    Ok(ObsidianPushResult {
        vault_path: vault_root.to_string_lossy().into_owned(),
        note_paths,
        updated_existing_count,
        created_count,
        copied_assets_count,
        bytes_written,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    use super::*;

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    fn make_state(data_dir: &Path) -> Arc<AppState> {
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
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
            app_version: "0.3.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    #[test]
    fn obsidian_push_writes_frontmatter_single_line_callouts_copies_assets_and_updates_idempotently() {
        let data_dir = tempdir().unwrap();
        let vault_dir = tempdir().unwrap();
        let state = make_state(data_dir.path());

        let img_path = data_dir.path().join("fig1.png");
        std::fs::write(&img_path, VALID_1X1_PNG).unwrap();

        {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "Linear Algebra", None).unwrap();
            let md = format!(
                "# Eigenvalues\n\n> [!abstract]- Key Intuition\n> Scaling without rotation.\n\n> [!NOTE] Custom Header\n> Remember det(A - lambda I) = 0.\n\n![Diagram]({})\n",
                img_path.display()
            );
            conn.execute(
                "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_obs_1', ?1, 'ks.learn.lecture-notes', 'learn', 'document', 'Eigenvalues Study Note', 'en-US', 'standard', ?2, '{}', ?3, ?3)",
                params![course.id, md, now],
            )
            .unwrap();
        }

        // First push creates note + copies asset
        let res1 = obsidian_push_artifacts(
            &state,
            ObsidianPushRequest {
                artifact_ids: vec!["art_obs_1".to_string()],
                vault_path: Some(vault_dir.path().to_string_lossy().into_owned()),
                subfolder: Some("KnowStar/Courses".to_string()),
                assets_dir: Some("attachments".to_string()),
                include_citations: Some(true),
                use_wikilink_embeds: Some(true),
                tags: Some(vec!["math".to_string()]),
                project_id: None,
            },
        )
        .unwrap();
        assert_eq!(res1.created_count, 1);
        assert_eq!(res1.updated_existing_count, 0);
        assert_eq!(res1.copied_assets_count, 1);
        assert_eq!(res1.note_paths.len(), 1);

        let note_text = std::fs::read_to_string(&res1.note_paths[0]).unwrap();
        assert!(note_text.starts_with("---\n"));
        assert!(note_text.contains("knowstar_artifact_id: art_obs_1"));
        assert!(note_text.contains("course: Linear Algebra"));
        assert!(note_text.contains("> [!abstract]- Key Intuition\n> Scaling without rotation."));
        assert!(note_text.contains("> [!note] Custom Header\n> Remember det(A - lambda I) = 0."));
        assert!(!note_text.contains("> **Custom Header**"));
        assert!(note_text.contains("![["));

        // User renames the note in Obsidian, then pushes again -> updates renamed note idempotently!
        let renamed_path = Path::new(&res1.note_paths[0])
            .parent()
            .unwrap()
            .join("My Renamed Eigen Note.md");
        std::fs::rename(&res1.note_paths[0], &renamed_path).unwrap();

        let res2 = obsidian_push_artifacts(
            &state,
            ObsidianPushRequest {
                artifact_ids: vec!["art_obs_1".to_string()],
                vault_path: Some(vault_dir.path().to_string_lossy().into_owned()),
                subfolder: Some("KnowStar/Courses".to_string()),
                assets_dir: Some("attachments".to_string()),
                include_citations: Some(true),
                use_wikilink_embeds: Some(true),
                tags: None,
                project_id: None,
            },
        )
        .unwrap();
        assert_eq!(res2.created_count, 0);
        assert_eq!(res2.updated_existing_count, 1);
        assert_eq!(res2.copied_assets_count, 0); // asset already present
        assert_eq!(
            PathBuf::from(&res2.note_paths[0]),
            std::fs::canonicalize(&renamed_path).unwrap()
        );

        // Traversal subfolder must be rejected
        let bad_err = obsidian_push_artifacts(
            &state,
            ObsidianPushRequest {
                artifact_ids: vec!["art_obs_1".to_string()],
                vault_path: Some(vault_dir.path().to_string_lossy().into_owned()),
                subfolder: Some("../escape".to_string()),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(bad_err.code, "invalid_input");
    }

    #[test]
    fn obsidian_sanitizes_reserved_filenames_requires_closed_frontmatter_strips_control_chars_and_guards_symlinks() {
        let data_dir = tempdir().unwrap();
        let vault_dir = tempdir().unwrap();
        let outside_dir = tempdir().unwrap();
        let state = make_state(data_dir.path());

        assert_eq!(sanitize_note_filename("CON"), "_CON");
        assert_eq!(sanitize_note_filename("aux"), "_aux");
        assert_eq!(sanitize_note_filename("LPT1.notes"), "_LPT1.notes");

        // Unclosed leading `---` horizontal rule mentioning `knowstar_artifact_id:` in body must NOT match!
        let decoy_note = vault_dir.path().join("User Decoy.md");
        std::fs::write(
            &decoy_note,
            "---\n\nUser prose discussing metadata:\nknowstar_artifact_id: art_con_1\n",
        )
        .unwrap();
        assert_eq!(extract_knowstar_artifact_id_from_file(&decoy_note), None);

        // Large valid closed YAML frontmatter (> 2 KiB, < 16 KiB) must still parse cleanly
        let large_note = vault_dir.path().join("Large Frontmatter.md");
        let long_summary = "x".repeat(4096);
        std::fs::write(
            &large_note,
            format!("---\nsummary: \"{long_summary}\"\nknowstar_artifact_id: art_large_99\n---\n\nBody\n"),
        )
        .unwrap();
        assert_eq!(
            extract_knowstar_artifact_id_from_file(&large_note).as_deref(),
            Some("art_large_99")
        );

        let img_path = data_dir.path().join("asset.png");
        std::fs::write(&img_path, VALID_1X1_PNG).unwrap();

        {
            let conn = state.db.lock().unwrap();
            let now = now_millis();
            let course = course_create(&conn, "OS\r\nSecurity\x07Course", None).unwrap();
            let md = format!("# Reserved Device Test\n\n![Pic]({})\n", img_path.display());
            conn.execute(
                "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                 VALUES ('art_con_1', ?1, 'ks.learn.lecture-notes', 'learn', 'document', 'CON', 'en-US', 'standard', ?2, '{}', ?3, ?3),
                        ('art_aux_1', ?1, 'ks.learn.lecture-notes', 'learn', 'document', 'AUX', 'en-US', 'standard', '# AUX Body', '{}', ?3, ?3)",
                params![course.id, md, now],
            )
            .unwrap();
        }

        let res = obsidian_push_artifacts(
            &state,
            ObsidianPushRequest {
                artifact_ids: vec!["art_con_1".to_string(), "art_aux_1".to_string()],
                vault_path: Some(vault_dir.path().to_string_lossy().into_owned()),
                tags: Some(vec!["sec\r\ninject: true\x00".to_string()]),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(res.created_count, 2);
        assert_eq!(res.updated_existing_count, 0);
        assert!(res.note_paths[0].ends_with("_CON.md"));
        assert!(res.note_paths[1].ends_with("_AUX.md"));
        // Decoy note must remain untouched!
        let decoy_after = std::fs::read_to_string(&decoy_note).unwrap();
        assert!(decoy_after.contains("User prose discussing metadata:"));

        let con_text = std::fs::read_to_string(&res.note_paths[0]).unwrap();
        assert!(!con_text.contains('\x07'));
        assert!(!con_text.contains('\x00'));
        assert!(con_text.contains("course: OS SecurityCourse"));
        assert!(con_text.contains("sec-inject:-true"));

        // Windows NTFS directory junction inside vault must be rejected without requiring admin privileges
        #[cfg(windows)]
        {
            let junction_path = vault_dir.path().join("escaped_junction");
            let mklink_status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction_path.to_string_lossy(),
                    &outside_dir.path().to_string_lossy(),
                ])
                .output();
            if mklink_status.is_ok_and(|o| o.status.success()) {
                let j_err = obsidian_push_artifacts(
                    &state,
                    ObsidianPushRequest {
                        artifact_ids: vec!["art_aux_1".to_string()],
                        vault_path: Some(vault_dir.path().to_string_lossy().into_owned()),
                        subfolder: Some("escaped_junction".to_string()),
                        ..Default::default()
                    },
                )
                .unwrap_err();
                assert_eq!(j_err.code, "invalid_input");
            }
        }

        // Symlink & dangling-symlink checks (when OS allows creating file symlinks)
        #[cfg(windows)]
        let create_file_symlink = |src: &Path, dst: &Path| std::os::windows::fs::symlink_file(src, dst);
        #[cfg(unix)]
        let create_file_symlink = |src: &Path, dst: &Path| std::os::unix::fs::symlink(src, dst);

        let outside_secret = outside_dir.path().join("outside.md");
        std::fs::write(
            &outside_secret,
            "---\nknowstar_artifact_id: art_sym_1\n---\n\nOUTSIDE SECRET\n",
        )
        .unwrap();

        let sym_vault = tempdir().unwrap();
        let sym_note = sym_vault.path().join("SymNote.md");
        let dangling_note = sym_vault.path().join("SymNote-2.md");
        if create_file_symlink(&outside_secret, &sym_note).is_ok() {
            let _ = create_file_symlink(&outside_dir.path().join("nonexistent_target.md"), &dangling_note);
            {
                let conn = state.db.lock().unwrap();
                let now = now_millis();
                conn.execute(
                    "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, out_lang, detail_tier, content_md, metadata_json, created_at, updated_at)
                     VALUES ('art_sym_1', NULL, 'ks.learn.lecture-notes', 'learn', 'document', 'SymNote', 'en-US', 'standard', ?1, '{}', ?2, ?2)",
                    params![format!("![Pic]({})", img_path.display()), now],
                )
                .unwrap();
            }

            // Collision probing skips both live symlink `SymNote.md` and dangling symlink `SymNote-2.md` -> writes `SymNote-3.md`
            let sym_res = obsidian_push_artifacts(
                &state,
                ObsidianPushRequest {
                    artifact_ids: vec!["art_sym_1".to_string()],
                    vault_path: Some(sym_vault.path().to_string_lossy().into_owned()),
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(
                sym_res.note_paths[0].ends_with("SymNote-3.md"),
                "expected SymNote-3.md, got {}",
                sym_res.note_paths[0]
            );
            assert!(
                std::fs::read_to_string(&outside_secret)
                    .unwrap()
                    .contains("OUTSIDE SECRET")
            );

            // Dangling symlink at target asset path must be rejected with invalid_input
            let sym_vault2 = tempdir().unwrap();
            let assets_sub = sym_vault2.path().join("assets");
            std::fs::create_dir_all(&assets_sub).unwrap();
            let expected_asset_name = format!("{}_1_asset.png", short_sha8(VALID_1X1_PNG));
            let dangling_asset = assets_sub.join(expected_asset_name);
            create_file_symlink(&outside_dir.path().join("missing.png"), &dangling_asset).unwrap();

            let asset_err = obsidian_push_artifacts(
                &state,
                ObsidianPushRequest {
                    artifact_ids: vec!["art_sym_1".to_string()],
                    vault_path: Some(sym_vault2.path().to_string_lossy().into_owned()),
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert_eq!(asset_err.code, "invalid_input");
        }
    }
}
