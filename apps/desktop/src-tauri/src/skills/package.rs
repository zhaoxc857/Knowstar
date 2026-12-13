use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use rusqlite::Connection;
use serde::{Deserialize, Deserializer, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{AppError, AppResult};
use crate::export::atomic_write_file;
use crate::research::download::{DownloadPolicy, build_pinned_client, validate_and_resolve_url};
use crate::skills::loader::{
    ProtectedSkillKind, SaveCustomSkillInput, SkillDetail, SkillImportMdOptions, SkillStepDef,
    StepKind, classify_protected_or_reserved_skill_slug, is_protected_or_reserved_skill_slug,
    parse_and_validate_skill_yaml, skill_get, skill_import_md_with_options, skill_save_custom,
    validate_skill_templates,
};
use crate::state::AppState;

pub const KSSKILL_FORMAT_VERSION: u32 = 1;
pub const MAX_PACKAGE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_UNCOMPRESSED_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_PACKAGE_ENTRIES: usize = 64;
pub const MAX_SKILL_FOLDER_DEPTH: usize = 16;
const MAX_BUNDLED_REFERENCE_BYTES: usize = 32 * 1024;
const MAX_URL_SKILL_BYTES: usize = 512 * 1024;
const MAX_URL_REDIRECT_HOPS: usize = 3;
const URL_SKILL_FETCH_TIMEOUT_SECS: u64 = 30;
pub const DISABLED_SCRIPTS_WARNING: &str = "skill_scripts_disabled";
pub const VISION_STEP_SECURITY_WARNING: &str = "skill_vision_step_security";
pub const REFERENCES_TRUNCATED_WARNING: &str = "skill_references_truncated";

const EXECUTABLE_SCRIPT_EXTENSIONS: &[&str] = &[
    "py", "sh", "bash", "zsh", "ps1", "bat", "cmd", "js", "mjs", "cjs", "ts", "exe", "dll", "so",
    "dylib",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillPackageExportResult {
    pub output_path: String,
    pub slug: String,
    pub bytes_written: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillBatchBackupResult {
    pub output_path: String,
    pub exported_count: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillPackageImportResult {
    pub skill: SkillDetail,
    pub warnings: Vec<String>,
    pub skipped_scripts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillPackageManifest {
    pub format_version: u32,
    pub slug: String,
    pub version: String,
    #[serde(deserialize_with = "deserialize_localized_map")]
    pub name: HashMap<String, String>,
    #[serde(deserialize_with = "deserialize_localized_map")]
    pub description: HashMap<String, String>,
    pub stage: String,
    pub scope: Vec<String>,
    pub output_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum LocalizedInput {
    Map(HashMap<String, String>),
    Single(String),
}

fn deserialize_localized_map<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    match LocalizedInput::deserialize(deserializer)? {
        LocalizedInput::Map(mut map) => {
            map.retain(|_, v| !v.trim().is_empty());
            for v in map.values_mut() {
                *v = v.trim().to_string();
            }
            if let Some(zh) = map.get("zh-CN").cloned() {
                map.entry("en-US".to_string()).or_insert(zh);
            } else if let Some(en) = map.get("en-US").cloned() {
                map.entry("zh-CN".to_string()).or_insert(en);
            }
            Ok(map)
        }
        LocalizedInput::Single(s) => {
            let trimmed = s.trim().to_string();
            if trimmed.is_empty() {
                Ok(HashMap::new())
            } else {
                Ok(HashMap::from([
                    ("zh-CN".to_string(), trimmed.clone()),
                    ("en-US".to_string(), trimmed),
                ]))
            }
        }
    }
}

fn package_invalid(reason: impl std::fmt::Display) -> AppError {
    AppError::new("package_invalid", format!("Invalid skill package: {reason}"))
}

fn is_windows_reserved_device_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches([' ', '.']);
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(rest) = upper.strip_prefix(prefix)
            && matches!(
                rest,
                "1" | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{00b9}"
                    | "\u{00b2}"
                    | "\u{00b3}"
            )
        {
            return true;
        }
    }
    false
}

pub(crate) fn validate_skill_export_output_path(output_path: &Path) -> AppResult<()> {
    if output_path.as_os_str().is_empty() {
        return Err(AppError::invalid_input("outputPath cannot be empty"));
    }
    let lossy = output_path.to_string_lossy();
    if lossy.trim().is_empty() {
        return Err(AppError::invalid_input("outputPath cannot be empty"));
    }
    if lossy.contains('\0') {
        return Err(AppError::invalid_input(
            "outputPath cannot contain NUL bytes",
        ));
    }
    let Some(file_name_os) = output_path.file_name() else {
        return Err(AppError::invalid_input(
            "outputPath must specify a target file name",
        ));
    };
    let file_name = file_name_os.to_string_lossy();
    if is_windows_reserved_device_name(&file_name) {
        return Err(AppError::invalid_input(format!(
            "outputPath cannot target a reserved device filename: '{file_name}'"
        )));
    }
    if let Ok(sym_meta) = std::fs::symlink_metadata(output_path) {
        if sym_meta.file_type().is_symlink() {
            return Err(AppError::invalid_input(format!(
                "outputPath cannot target a symbolic link: {}",
                output_path.display()
            )));
        }
        if sym_meta.is_dir() {
            return Err(AppError::invalid_input(format!(
                "outputPath must be a file path, got directory: {}",
                output_path.display()
            )));
        }
    }
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, got directory: {}",
            output_path.display()
        )));
    }
    Ok(())
}

fn validate_entry_path(raw_name: &str) -> AppResult<String> {
    if raw_name.is_empty() {
        return Err(package_invalid("Archive contains an empty entry path"));
    }
    if raw_name.contains('\0') {
        return Err(package_invalid(format!(
            "Entry path contains null byte: '{raw_name}'"
        )));
    }
    if raw_name.starts_with('/') || raw_name.starts_with('\\') {
        return Err(package_invalid(format!(
            "Absolute entry path is not allowed: '{raw_name}'"
        )));
    }
    let bytes = raw_name.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(package_invalid(format!(
            "Drive-prefixed entry path is not allowed: '{raw_name}'"
        )));
    }

    let normalized = raw_name.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(package_invalid(format!(
            "Invalid archive entry path: '{raw_name}'"
        )));
    }

    let mut clean_parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(package_invalid(format!(
                "Path traversal ('..') is not allowed in entry '{raw_name}'"
            )));
        }
        clean_parts.push(part);
    }

    if clean_parts.is_empty() {
        return Err(package_invalid(format!(
            "Invalid archive entry path: '{raw_name}'"
        )));
    }

    let joined = clean_parts.join("/");
    for comp in Path::new(&joined).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(package_invalid(format!(
                "Unsafe path component in entry '{raw_name}'"
            )));
        }
    }

    Ok(joined)
}

fn is_executable_script_path(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some(e) if EXECUTABLE_SCRIPT_EXTENSIONS.contains(&e)
    )
}

fn validate_manifest(manifest: &SkillPackageManifest) -> AppResult<()> {
    if manifest.format_version != KSSKILL_FORMAT_VERSION {
        return Err(package_invalid(format!(
            "Unsupported formatVersion {} (expected {KSSKILL_FORMAT_VERSION})",
            manifest.format_version
        )));
    }
    let slug = manifest.slug.trim();
    if slug.is_empty() || slug.len() > 128 {
        return Err(package_invalid(
            "manifest.json slug must be between 1 and 128 characters",
        ));
    }
    if slug.starts_with('.')
        || slug.ends_with('.')
        || slug.contains("..")
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(package_invalid(format!(
            "manifest.json contains invalid slug '{slug}'"
        )));
    }
    if manifest.version.trim().is_empty() {
        return Err(package_invalid("manifest.json version cannot be empty"));
    }
    if manifest.name.is_empty() {
        return Err(package_invalid("manifest.json name cannot be empty"));
    }
    if manifest.description.is_empty() {
        return Err(package_invalid("manifest.json description cannot be empty"));
    }
    if !matches!(
        manifest.stage.as_str(),
        "preview" | "learn" | "practice" | "mistakes" | "review" | "research" | "any"
    ) {
        return Err(package_invalid(format!(
            "manifest.json has invalid stage '{}'",
            manifest.stage
        )));
    }
    if manifest.scope.is_empty() {
        return Err(package_invalid("manifest.json scope cannot be empty"));
    }
    for sc in &manifest.scope {
        if !matches!(
            sc.as_str(),
            "section" | "material" | "course" | "plan" | "mistake" | "paper" | "research_project"
        ) {
            return Err(package_invalid(format!(
                "manifest.json has invalid scope '{sc}'"
            )));
        }
    }
    if manifest.output_type.trim().is_empty() {
        return Err(package_invalid("manifest.json outputType cannot be empty"));
    }
    Ok(())
}

fn ensure_no_protected_slug_collision(conn: &Connection, slug: &str) -> AppResult<()> {
    if let Some(kind) = classify_protected_or_reserved_skill_slug(Some(conn), slug)? {
        let reason = match kind {
            ProtectedSkillKind::Builtin => format!("Cannot overwrite builtin skill '{slug}'"),
            ProtectedSkillKind::Research => format!("Cannot overwrite research skill '{slug}'"),
            ProtectedSkillKind::Community => format!("Cannot overwrite community skill '{slug}'"),
            ProtectedSkillKind::ReservedKs => {
                format!("Cannot use reserved builtin skill namespace 'ks.*': '{slug}'")
            }
            ProtectedSkillKind::ReservedCommunity => {
                format!("Cannot use reserved community skill namespace 'community.*': '{slug}'")
            }
        };
        return Err(package_invalid(reason));
    }
    Ok(())
}

struct ExtractedPackage {
    manifest: SkillPackageManifest,
    skill_yaml: Option<String>,
    skill_md: Option<String>,
    prompt_templates: HashMap<String, String>,
    skipped_scripts: Vec<String>,
    warnings: Vec<String>,
}

fn strip_single_root_folder(
    entries: BTreeMap<String, Vec<u8>>,
) -> AppResult<BTreeMap<String, Vec<u8>>> {
    let has_root_descriptor = entries.keys().any(|k| {
        k.eq_ignore_ascii_case("manifest.json")
            || k.eq_ignore_ascii_case("skill.yaml")
            || k.eq_ignore_ascii_case("SKILL.md")
    });
    if has_root_descriptor || entries.is_empty() {
        return Ok(entries);
    }

    let first_seg = match entries.keys().next().and_then(|k| k.split_once('/')) {
        Some((prefix, _)) => prefix.to_string(),
        None => return Ok(entries),
    };
    let all_share_root = entries.keys().all(|k| {
        k.split_once('/')
            .is_some_and(|(seg, rest)| !rest.is_empty() && seg.eq_ignore_ascii_case(&first_seg))
    });
    if !all_share_root {
        return Ok(entries);
    }

    let mut stripped = BTreeMap::new();
    let mut seen_lower = HashSet::new();
    for (k, v) in entries {
        let Some((_, rest)) = k.split_once('/') else {
            continue;
        };
        let lower_rest = rest.to_ascii_lowercase();
        if !seen_lower.insert(lower_rest) {
            return Err(package_invalid(format!(
                "Case-colliding archive entry path after root folder strip: '{rest}'"
            )));
        }
        stripped.insert(rest.to_string(), v);
    }
    Ok(stripped)
}

fn parse_ksskill_archive(archive_path: &Path) -> AppResult<ExtractedPackage> {
    if !archive_path.exists() {
        return Err(AppError::file_not_found(&archive_path.to_string_lossy()));
    }
    let metadata = std::fs::metadata(archive_path)
        .map_err(|e| package_invalid(format!("Failed to inspect archive metadata: {e}")))?;
    if !metadata.is_file() {
        return Err(package_invalid("Archive path is not a regular file"));
    }
    if metadata.len() > MAX_PACKAGE_BYTES {
        return Err(package_invalid(format!(
            "Archive size {} bytes exceeds maximum allowed {} bytes (10 MB)",
            metadata.len(),
            MAX_PACKAGE_BYTES
        )));
    }

    let file = std::fs::File::open(archive_path)
        .map_err(|e| package_invalid(format!("Failed to open archive: {e}")))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| package_invalid(format!("Invalid ZIP archive: {e}")))?;

    if archive.len() > MAX_PACKAGE_ENTRIES {
        return Err(package_invalid(format!(
            "Archive contains {} entries, exceeding maximum allowed {}",
            archive.len(),
            MAX_PACKAGE_ENTRIES
        )));
    }

    let mut total_uncompressed: u64 = 0;
    let mut skipped_scripts = Vec::new();
    let mut raw_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut seen_paths = HashSet::new();

    for idx in 0..archive.len() {
        let entry = archive
            .by_index(idx)
            .map_err(|e| package_invalid(format!("Failed to read archive entry {idx}: {e}")))?;
        let raw_name = entry
            .name()
            .map_err(|e| package_invalid(format!("Invalid archive entry name at index {idx}: {e}")))?
            .into_owned();

        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| (mode & 0o170000) == 0o120000)
        {
            return Err(package_invalid(format!(
                "Symbolic link entry '{raw_name}' is not allowed"
            )));
        }

        if entry.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\') {
            let trimmed_dir = raw_name.trim_end_matches(['/', '\\']);
            if !trimmed_dir.is_empty() {
                let _ = validate_entry_path(trimmed_dir)?;
            }
            continue;
        }

        let norm_path = validate_entry_path(&raw_name)?;
        if entry.enclosed_name().is_none() {
            return Err(package_invalid(format!(
                "Unsafe archive entry path: '{raw_name}'"
            )));
        }

        if !seen_paths.insert(norm_path.to_ascii_lowercase()) {
            return Err(package_invalid(format!(
                "Duplicate or case-colliding archive entry path: '{norm_path}'"
            )));
        }

        if is_executable_script_path(&norm_path) {
            skipped_scripts.push(norm_path);
            continue;
        }

        let remaining = MAX_UNCOMPRESSED_BYTES.saturating_sub(total_uncompressed);
        let mut buf = Vec::new();
        let bytes_read = entry
            .take(remaining + 1)
            .read_to_end(&mut buf)
            .map_err(|e| package_invalid(format!("Failed to decompress '{norm_path}': {e}")))?;
        total_uncompressed = total_uncompressed.saturating_add(bytes_read as u64);
        if total_uncompressed > MAX_UNCOMPRESSED_BYTES {
            return Err(package_invalid(format!(
                "Uncompressed archive content exceeds maximum allowed {MAX_UNCOMPRESSED_BYTES} bytes (10 MB)"
            )));
        }

        raw_files.insert(norm_path, buf);
    }

    let files = strip_single_root_folder(raw_files)?;

    let (_, manifest_bytes) = find_case_insensitive_file(&files, "manifest.json")
        .ok_or_else(|| package_invalid("Missing required manifest.json"))?;
    if manifest_bytes.contains(&0) {
        return Err(package_invalid("manifest.json cannot contain NUL bytes"));
    }
    let manifest_str = std::str::from_utf8(manifest_bytes)
        .map_err(|e| package_invalid(format!("manifest.json is not valid UTF-8: {e}")))?;
    let manifest: SkillPackageManifest = serde_json::from_str(manifest_str)
        .map_err(|e| package_invalid(format!("Malformed manifest.json: {e}")))?;
    validate_manifest(&manifest)?;

    let skill_yaml = match find_case_insensitive_file(&files, "skill.yaml") {
        Some((_, bytes)) => {
            if bytes.contains(&0) {
                return Err(package_invalid("skill.yaml cannot contain NUL bytes"));
            }
            Some(
                String::from_utf8(bytes.to_vec())
                    .map_err(|e| package_invalid(format!("skill.yaml is not valid UTF-8: {e}")))?,
            )
        }
        None => None,
    };
    let skill_md = match find_case_insensitive_file(&files, "SKILL.md") {
        Some((_, bytes)) => {
            if bytes.contains(&0) {
                return Err(package_invalid("SKILL.md cannot contain NUL bytes"));
            }
            Some(
                String::from_utf8(bytes.to_vec())
                    .map_err(|e| package_invalid(format!("SKILL.md is not valid UTF-8: {e}")))?,
            )
        }
        None => None,
    };

    if skill_yaml.is_none() && skill_md.is_none() {
        return Err(package_invalid(
            "Package must contain skill.yaml or SKILL.md",
        ));
    }

    let mut prompt_templates = HashMap::new();
    for (path, bytes) in &files {
        if path.to_ascii_lowercase().ends_with(".md.j2") {
            if bytes.contains(&0) {
                return Err(package_invalid(format!(
                    "Prompt template '{path}' cannot contain NUL bytes"
                )));
            }
            let text = String::from_utf8(bytes.clone()).map_err(|e| {
                package_invalid(format!("Prompt template '{path}' is not valid UTF-8: {e}"))
            })?;
            prompt_templates.insert(path.clone(), text);
        }
    }

    let mut warnings = Vec::new();
    if !skipped_scripts.is_empty() {
        warnings.push(DISABLED_SCRIPTS_WARNING.to_string());
    }

    Ok(ExtractedPackage {
        manifest,
        skill_yaml,
        skill_md,
        prompt_templates,
        skipped_scripts,
        warnings,
    })
}

fn split_skill_md_parts(markdown: &str) -> Option<(serde_yaml_ng::Value, String)> {
    let normalized = markdown.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut lines = normalized.lines();
    let first = lines.by_ref().find(|l| !l.trim().is_empty())?;
    if first.trim() != "---" {
        return None;
    }
    let mut fm_lines = Vec::new();
    let mut found_end = false;
    for line in &mut lines {
        let t = line.trim();
        if t == "---" || t == "..." {
            found_end = true;
            break;
        }
        fm_lines.push(line);
    }
    if !found_end {
        return None;
    }
    let fm_val: serde_yaml_ng::Value = serde_yaml_ng::from_str(&fm_lines.join("\n")).ok()?;
    if !fm_val.is_mapping() {
        return None;
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    Some((fm_val, body))
}

fn to_yaml_bilingual_mapping(map: &HashMap<String, String>) -> serde_yaml_ng::Value {
    let mut m = serde_yaml_ng::Mapping::new();
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    for k in keys {
        if let Some(v) = map.get(k) {
            m.insert(
                serde_yaml_ng::Value::String(k.clone()),
                serde_yaml_ng::Value::String(v.clone()),
            );
        }
    }
    serde_yaml_ng::Value::Mapping(m)
}

fn synthesize_skill_md_with_manifest(
    raw_skill_md: &str,
    manifest: &SkillPackageManifest,
) -> AppResult<String> {
    let (mut fm_mapping, body) = match split_skill_md_parts(raw_skill_md) {
        Some((serde_yaml_ng::Value::Mapping(m), b)) => (m, b),
        _ => {
            let trimmed_body = raw_skill_md.trim();
            if trimmed_body.is_empty() {
                return Err(package_invalid("SKILL.md cannot be empty"));
            }
            (serde_yaml_ng::Mapping::new(), trimmed_body.to_string())
        }
    };

    fm_mapping.insert(
        serde_yaml_ng::Value::String("id".to_string()),
        serde_yaml_ng::Value::String(manifest.slug.trim().to_string()),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("version".to_string()),
        serde_yaml_ng::Value::String(manifest.version.trim().to_string()),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("name".to_string()),
        to_yaml_bilingual_mapping(&manifest.name),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("description".to_string()),
        to_yaml_bilingual_mapping(&manifest.description),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("stage".to_string()),
        serde_yaml_ng::Value::String(manifest.stage.trim().to_string()),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("scope".to_string()),
        serde_yaml_ng::Value::Sequence(
            manifest
                .scope
                .iter()
                .map(|s| serde_yaml_ng::Value::String(s.trim().to_string()))
                .collect(),
        ),
    );
    fm_mapping.insert(
        serde_yaml_ng::Value::String("output_type".to_string()),
        serde_yaml_ng::Value::String(manifest.output_type.trim().to_string()),
    );

    let fm_yaml = serde_yaml_ng::to_string(&serde_yaml_ng::Value::Mapping(fm_mapping))
        .map_err(|e| package_invalid(format!("Failed to build SKILL.md frontmatter: {e}")))?;

    Ok(format!("---\n{}---\n\n{}\n", fm_yaml, body.trim()))
}

pub fn export_ksskill_from_conn(
    conn: &Connection,
    slug: &str,
    output_path: &Path,
) -> AppResult<SkillPackageExportResult> {
    let trimmed_slug = slug.trim();
    if trimmed_slug.is_empty() {
        return Err(AppError::invalid_input("slug cannot be empty"));
    }
    validate_skill_export_output_path(output_path)?;

    let detail = skill_get(conn, trimmed_slug)?;
    write_ksskill_archive(&detail, output_path)
}

pub fn export_ksskill(
    state: &AppState,
    slug: &str,
    output_path: &str,
) -> AppResult<SkillPackageExportResult> {
    let trimmed_slug = slug.trim();
    if trimmed_slug.is_empty() {
        return Err(AppError::invalid_input("slug cannot be empty"));
    }
    let trimmed_out = output_path.trim();
    let out_path = Path::new(trimmed_out);
    validate_skill_export_output_path(out_path)?;

    let detail = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        skill_get(&conn, trimmed_slug)?
    };

    write_ksskill_archive(&detail, out_path)
}

pub fn remap_export_skill_slug(id: &str, source: &str) -> String {
    let trimmed = id.trim();
    let lower = trimmed.to_ascii_lowercase();
    if matches!(source, "builtin" | "research" | "community")
        || is_protected_or_reserved_skill_slug(None, trimmed).unwrap_or(false)
    {
        let stripped = if lower.starts_with("ks.") {
            &trimmed[3..]
        } else if lower.starts_with("community.") {
            &trimmed["community.".len()..]
        } else {
            trimmed
        };
        if stripped.to_ascii_lowercase().starts_with("custom.") {
            stripped.to_string()
        } else {
            format!("custom.{stripped}")
        }
    } else {
        trimmed.to_string()
    }
}

fn rewrite_yaml_top_level_id(raw_yaml: &str, new_id: &str) -> AppResult<String> {
    let mut val: serde_yaml_ng::Value = serde_yaml_ng::from_str(raw_yaml).map_err(|e| {
        AppError::export_failed(format!("Failed to parse skill.yaml for export remap: {e}"))
    })?;
    let Some(mapping) = val.as_mapping_mut() else {
        return Err(AppError::export_failed(
            "skill.yaml root must be a YAML mapping",
        ));
    };
    mapping.insert(
        serde_yaml_ng::Value::String("id".to_string()),
        serde_yaml_ng::Value::String(new_id.to_string()),
    );
    let updated = serde_yaml_ng::to_string(&val).map_err(|e| {
        AppError::export_failed(format!("Failed to serialize remapped skill.yaml: {e}"))
    })?;
    let _ = parse_and_validate_skill_yaml(&updated).map_err(|e| {
        AppError::export_failed(format!(
            "Remapped skill.yaml failed validation: {}",
            e.message
        ))
    })?;
    Ok(updated)
}

fn build_ksskill_bytes(detail: &SkillDetail) -> AppResult<(String, Vec<u8>, usize)> {
    let export_slug = remap_export_skill_slug(&detail.id, &detail.source);
    let export_yaml = if export_slug != detail.id {
        rewrite_yaml_top_level_id(&detail.definition_yaml, &export_slug)?
    } else {
        detail.definition_yaml.clone()
    };

    let manifest = SkillPackageManifest {
        format_version: KSSKILL_FORMAT_VERSION,
        slug: export_slug.clone(),
        version: detail.version.clone(),
        name: detail.name.clone(),
        description: detail.description.clone(),
        stage: detail.stage.clone(),
        scope: detail.scope.clone(),
        output_type: detail.output_type.clone(),
        author: detail
            .attribution
            .as_ref()
            .map(|a| a.author.trim().to_string())
            .filter(|s| !s.is_empty()),
        license: detail
            .attribution
            .as_ref()
            .map(|a| a.license.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| AppError::export_failed(format!("Failed to serialize manifest.json: {e}")))?;

    let mut cursor = Cursor::new(Vec::new());
    let mut file_count = 0usize;
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("manifest.json", options).map_err(|e| {
            AppError::export_failed(format!("ZIP start_file manifest.json failed: {e}"))
        })?;
        zip.write_all(manifest_json.as_bytes()).map_err(|e| {
            AppError::export_failed(format!("ZIP write manifest.json failed: {e}"))
        })?;
        file_count += 1;

        zip.start_file("skill.yaml", options).map_err(|e| {
            AppError::export_failed(format!("ZIP start_file skill.yaml failed: {e}"))
        })?;
        zip.write_all(export_yaml.as_bytes()).map_err(|e| {
            AppError::export_failed(format!("ZIP write skill.yaml failed: {e}"))
        })?;
        file_count += 1;

        let mut prompt_keys: Vec<&String> = detail.prompt_templates.keys().collect();
        prompt_keys.sort();
        for key in prompt_keys {
            if let Some(body) = detail.prompt_templates.get(key) {
                let safe_entry = validate_entry_path(key)?;
                zip.start_file(&safe_entry, options).map_err(|e| {
                    AppError::export_failed(format!("ZIP start_file '{safe_entry}' failed: {e}"))
                })?;
                zip.write_all(body.as_bytes()).map_err(|e| {
                    AppError::export_failed(format!("ZIP write '{safe_entry}' failed: {e}"))
                })?;
                file_count += 1;
            }
        }

        if !detail.skill_md.trim().is_empty() {
            zip.start_file("SKILL.md", options).map_err(|e| {
                AppError::export_failed(format!("ZIP start_file SKILL.md failed: {e}"))
            })?;
            zip.write_all(detail.skill_md.as_bytes()).map_err(|e| {
                AppError::export_failed(format!("ZIP write SKILL.md failed: {e}"))
            })?;
            file_count += 1;
        }

        if let Some(ref attr) = detail.attribution
            && !attr.license.trim().is_empty()
        {
            let license_text = format!(
                "License: {}\nAuthor: {}\nSource: {} ({})\n",
                attr.license.trim(),
                attr.author.trim(),
                attr.repo.trim(),
                attr.url.trim()
            );
            zip.start_file("LICENSE", options).map_err(|e| {
                AppError::export_failed(format!("ZIP start_file LICENSE failed: {e}"))
            })?;
            zip.write_all(license_text.as_bytes()).map_err(|e| {
                AppError::export_failed(format!("ZIP write LICENSE failed: {e}"))
            })?;
            file_count += 1;
        }

        zip.finish().map_err(|e| {
            AppError::export_failed(format!("Failed to finalize .ksskill archive: {e}"))
        })?;
    }

    Ok((export_slug, cursor.into_inner(), file_count))
}

fn write_ksskill_archive(
    detail: &SkillDetail,
    output_path: &Path,
) -> AppResult<SkillPackageExportResult> {
    let (export_slug, bytes, file_count) = build_ksskill_bytes(detail)?;
    let bytes_written = atomic_write_file(output_path, |file| {
        file.write_all(&bytes)
            .map_err(|e| AppError::export_failed(format!("Failed to write .ksskill file: {e}")))
    })?;

    Ok(SkillPackageExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        slug: export_slug,
        bytes_written,
        file_count,
    })
}

pub fn export_custom_skills_bundle_from_conn(
    conn: &Connection,
    output_path: &Path,
) -> AppResult<SkillBatchBackupResult> {
    validate_skill_export_output_path(output_path)?;

    let slugs: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT slug FROM skill
             WHERE source NOT IN ('builtin', 'research', 'community') AND deleted_at IS NULL
             ORDER BY slug ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    if slugs.is_empty() {
        return Err(AppError::skill_invalid(
            "No custom skills available to export",
        ));
    }

    let mut packages: Vec<(String, Vec<u8>)> = Vec::with_capacity(slugs.len());
    for slug in &slugs {
        let detail = skill_get(conn, slug)?;
        let (export_slug, pkg_bytes, _) = build_ksskill_bytes(&detail)?;
        packages.push((format!("{export_slug}.ksskill"), pkg_bytes));
    }

    let exported_count = packages.len();
    let bytes_written = atomic_write_file(output_path, |file| {
        let mut zip = ZipWriter::new(&mut *file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (entry_name, pkg_bytes) in &packages {
            zip.start_file(entry_name, options).map_err(|e| {
                AppError::export_failed(format!("ZIP start_file '{entry_name}' failed: {e}"))
            })?;
            zip.write_all(pkg_bytes).map_err(|e| {
                AppError::export_failed(format!("ZIP write '{entry_name}' failed: {e}"))
            })?;
        }
        zip.finish().map_err(|e| {
            AppError::export_failed(format!("Failed to finalize custom skills bundle: {e}"))
        })?;
        Ok(())
    })?;

    Ok(SkillBatchBackupResult {
        output_path: output_path.to_string_lossy().into_owned(),
        exported_count,
        bytes_written,
    })
}

pub fn export_custom_skills_bundle(
    state: &AppState,
    output_path: &str,
) -> AppResult<SkillBatchBackupResult> {
    let trimmed = output_path.trim();
    let out_path = Path::new(trimmed);
    validate_skill_export_output_path(out_path)?;
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    export_custom_skills_bundle_from_conn(&conn, out_path)
}

fn skill_steps_contain_vision(steps: &[SkillStepDef]) -> bool {
    steps
        .iter()
        .any(|s| s.step_use == StepKind::Vision || skill_steps_contain_vision(&s.steps))
}

fn yaml_step_seq_contains_vision(seq: &[serde_yaml_ng::Value]) -> bool {
    seq.iter().any(|item| {
        let use_is_vision = item
            .get("use")
            .and_then(|u| u.as_str())
            .is_some_and(|u| u.trim().eq_ignore_ascii_case("vision"));
        let role_is_vision = item
            .get("role")
            .and_then(|r| r.as_str())
            .is_some_and(|r| r.trim().eq_ignore_ascii_case("vision"));
        let nested_is_vision = item
            .get("steps")
            .and_then(|s| s.as_sequence())
            .is_some_and(|sub| yaml_step_seq_contains_vision(sub));
        use_is_vision || role_is_vision || nested_is_vision
    })
}

fn skill_md_declares_vision(raw_md: &str) -> bool {
    let Some((fm, _)) = split_skill_md_parts(raw_md) else {
        return false;
    };
    let role_is_vision = fm
        .get("role")
        .and_then(|v| v.as_str())
        .or_else(|| {
            fm.get("metadata")
                .and_then(|m| m.get("role"))
                .and_then(|v| v.as_str())
        })
        .is_some_and(|r| r.trim().eq_ignore_ascii_case("vision"));
    let steps_have_vision = fm
        .get("steps")
        .and_then(|v| v.as_sequence())
        .is_some_and(|seq| yaml_step_seq_contains_vision(seq));
    role_is_vision || steps_have_vision
}

fn persist_extracted_package(
    conn: &Connection,
    mut extracted: ExtractedPackage,
    overwrite: bool,
) -> AppResult<SkillPackageImportResult> {
    let manifest_slug = extracted.manifest.slug.trim();
    ensure_no_protected_slug_collision(conn, manifest_slug)?;

    let md_declares_vision = extracted
        .skill_md
        .as_deref()
        .is_some_and(skill_md_declares_vision);

    let skill = if let Some(raw_yaml) = extracted.skill_yaml {
        let def = parse_and_validate_skill_yaml(&raw_yaml).map_err(|e| {
            package_invalid(format!("Invalid skill.yaml: {}", e.message))
        })?;
        if def.id != manifest_slug {
            return Err(package_invalid(format!(
                "manifest.json slug '{}' does not match skill.yaml id '{}'",
                manifest_slug, def.id
            )));
        }
        ensure_no_protected_slug_collision(conn, &def.id)?;
        validate_skill_templates(&def, &extracted.prompt_templates).map_err(|e| {
            package_invalid(format!("Invalid prompt templates: {}", e.message))
        })?;

        let overwrite_slug = if overwrite { Some(def.id.clone()) } else { None };
        skill_save_custom(
            conn,
            SaveCustomSkillInput {
                slug: overwrite_slug,
                id: Some(def.id),
                version: Some(def.version),
                stage: Some(def.stage),
                scope: Some(def.scope),
                name: Some(def.name),
                description: Some(def.description),
                detail_enabled: None,
                output_type: Some(def.output.output_type),
                definition_yaml: Some(raw_yaml),
                prompt_templates: extracted.prompt_templates,
                enabled: Some(true),
                skill_md: extracted.skill_md,
            },
        )?
    } else {
        let raw_skill_md = extracted
            .skill_md
            .as_deref()
            .ok_or_else(|| package_invalid("Package missing skill.yaml and SKILL.md"))?;
        let merged_md = synthesize_skill_md_with_manifest(raw_skill_md, &extracted.manifest)?;
        let import_opts = if overwrite {
            Some(SkillImportMdOptions {
                overwrite: Some(true),
                ..Default::default()
            })
        } else {
            None
        };
        skill_import_md_with_options(conn, &merged_md, Some("SKILL.md"), import_opts)?
    };

    if (skill_steps_contain_vision(&skill.steps) || md_declares_vision)
        && !extracted
            .warnings
            .iter()
            .any(|w| w == VISION_STEP_SECURITY_WARNING)
    {
        extracted
            .warnings
            .push(VISION_STEP_SECURITY_WARNING.to_string());
    }

    Ok(SkillPackageImportResult {
        skill,
        warnings: extracted.warnings,
        skipped_scripts: extracted.skipped_scripts,
    })
}

pub fn import_ksskill_to_conn(
    conn: &Connection,
    archive_path: &Path,
) -> AppResult<SkillPackageImportResult> {
    import_ksskill_to_conn_with_options(conn, archive_path, false)
}

pub fn import_ksskill_to_conn_with_options(
    conn: &Connection,
    archive_path: &Path,
    overwrite: bool,
) -> AppResult<SkillPackageImportResult> {
    if archive_path.as_os_str().is_empty() {
        return Err(AppError::invalid_input("archivePath cannot be empty"));
    }
    let extracted = parse_ksskill_archive(archive_path)?;
    persist_extracted_package(conn, extracted, overwrite)
}

pub fn import_ksskill(
    state: &AppState,
    archive_path: &str,
) -> AppResult<SkillPackageImportResult> {
    import_ksskill_with_options(state, archive_path, false)
}

pub fn import_ksskill_with_options(
    state: &AppState,
    archive_path: &str,
    overwrite: bool,
) -> AppResult<SkillPackageImportResult> {
    let trimmed = archive_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("archivePath cannot be empty"));
    }
    let extracted = parse_ksskill_archive(Path::new(trimmed))?;
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    persist_extracted_package(&conn, extracted, overwrite)
}

fn should_skip_folder_entry(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "__pycache__" | ".DS_Store" | "Thumbs.db"
    )
}

struct FolderWalkState<'a> {
    canon_root: &'a Path,
    files: BTreeMap<String, Vec<u8>>,
    seen_paths_ci: HashSet<String>,
    skipped_scripts: Vec<String>,
    total_entries: usize,
    total_bytes: u64,
}

fn collect_skill_folder_files(
    current: &Path,
    rel_prefix: &str,
    depth: usize,
    walk: &mut FolderWalkState<'_>,
) -> AppResult<()> {
    if depth > MAX_SKILL_FOLDER_DEPTH {
        return Err(package_invalid(format!(
            "Skill directory nesting exceeds maximum depth ({MAX_SKILL_FOLDER_DEPTH})"
        )));
    }

    let mut entries: Vec<PathBuf> = std::fs::read_dir(current)
        .map_err(|e| package_invalid(format!("Failed to read skill directory: {e}")))?
        .filter_map(|res| res.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for entry_path in entries {
        let Some(name_os) = entry_path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        if should_skip_folder_entry(&name) {
            continue;
        }

        let meta = std::fs::symlink_metadata(&entry_path)
            .map_err(|e| package_invalid(format!("Failed to inspect '{}': {e}", name)))?;
        if meta.file_type().is_symlink() {
            return Err(package_invalid(format!(
                "Symbolic link entry '{name}' is not allowed"
            )));
        }

        walk.total_entries += 1;
        if walk.total_entries > MAX_PACKAGE_ENTRIES {
            return Err(package_invalid(format!(
                "Skill directory contains more than {MAX_PACKAGE_ENTRIES} entries"
            )));
        }

        let canon_entry = std::fs::canonicalize(&entry_path).map_err(|e| {
            package_invalid(format!("Failed to resolve skill directory entry '{name}': {e}"))
        })?;
        if !canon_entry.starts_with(walk.canon_root) {
            return Err(package_invalid(format!(
                "Skill directory entry '{name}' escapes the selected folder root"
            )));
        }

        let rel_path = if rel_prefix.is_empty() {
            name.to_string()
        } else {
            format!("{rel_prefix}/{name}")
        };

        if meta.is_dir() {
            collect_skill_folder_files(&entry_path, &rel_path, depth + 1, walk)?;
            continue;
        }

        if !meta.is_file() {
            continue;
        }

        let norm_path = validate_entry_path(&rel_path)?;
        if !walk.seen_paths_ci.insert(norm_path.to_ascii_lowercase()) {
            return Err(package_invalid(format!(
                "Duplicate or case-colliding skill folder entry: '{norm_path}'"
            )));
        }
        if is_executable_script_path(&norm_path) {
            walk.skipped_scripts.push(norm_path);
            continue;
        }

        let file_len = meta.len();
        if walk.total_bytes.saturating_add(file_len) > MAX_UNCOMPRESSED_BYTES {
            return Err(package_invalid(format!(
                "Skill directory exceeds maximum allowed {MAX_UNCOMPRESSED_BYTES} bytes (10 MB)"
            )));
        }
        let bytes = std::fs::read(&canon_entry)
            .map_err(|e| package_invalid(format!("Failed to read '{norm_path}': {e}")))?;
        walk.total_bytes = walk.total_bytes.saturating_add(bytes.len() as u64);
        if walk.total_bytes > MAX_UNCOMPRESSED_BYTES {
            return Err(package_invalid(format!(
                "Skill directory exceeds maximum allowed {MAX_UNCOMPRESSED_BYTES} bytes (10 MB)"
            )));
        }
        walk.files.insert(norm_path, bytes);
    }

    Ok(())
}

fn find_case_insensitive_file<'a>(
    files: &'a BTreeMap<String, Vec<u8>>,
    exact_name: &str,
) -> Option<(&'a str, &'a [u8])> {
    if let Some((k, v)) = files.get_key_value(exact_name) {
        return Some((k.as_str(), v.as_slice()));
    }
    files
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(exact_name))
        .map(|(k, v)| (k.as_str(), v.as_slice()))
}

fn is_reference_doc_path(rel_path: &str, base_dir: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    if !(lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".txt")) {
        return false;
    }
    let rel_to_skill = if base_dir.is_empty() {
        lower.as_str()
    } else if let Some(rest) = lower.strip_prefix(&format!("{base_dir}/")) {
        rest
    } else {
        return false;
    };
    rel_to_skill.starts_with("references/") || rel_to_skill.starts_with("examples/")
}

pub fn import_skill_folder_to_conn(
    conn: &Connection,
    folder_path: &Path,
    overwrite: bool,
) -> AppResult<SkillPackageImportResult> {
    if folder_path.as_os_str().is_empty() {
        return Err(AppError::invalid_input("folderPath cannot be empty"));
    }
    let root_meta = std::fs::symlink_metadata(folder_path)
        .map_err(|_| AppError::file_not_found(&folder_path.to_string_lossy()))?;
    if root_meta.file_type().is_symlink() {
        return Err(package_invalid("Symbolic link folder is not allowed"));
    }
    if !root_meta.is_dir() {
        return Err(package_invalid("Selected path is not a directory"));
    }
    let canon_root = std::fs::canonicalize(folder_path)
        .map_err(|e| package_invalid(format!("Failed to resolve skill directory: {e}")))?;

    let mut walk = FolderWalkState {
        canon_root: &canon_root,
        files: BTreeMap::new(),
        seen_paths_ci: HashSet::new(),
        skipped_scripts: Vec::new(),
        total_entries: 0,
        total_bytes: 0,
    };
    collect_skill_folder_files(&canon_root, "", 0, &mut walk)?;

    let skipped_scripts = walk.skipped_scripts;
    let mut warnings = Vec::new();
    if !skipped_scripts.is_empty() {
        warnings.push(DISABLED_SCRIPTS_WARNING.to_string());
    }

    let files = strip_single_root_folder(walk.files)?;

    // Case A: KnowStar unpacked skill folder containing skill.yaml
    if let Some((_, yaml_bytes)) = find_case_insensitive_file(&files, "skill.yaml") {
        let raw_yaml = String::from_utf8(yaml_bytes.to_vec())
            .map_err(|e| package_invalid(format!("skill.yaml is not valid UTF-8: {e}")))?;

        let manifest = if let Some((_, manifest_bytes)) =
            find_case_insensitive_file(&files, "manifest.json")
        {
            let manifest_str = std::str::from_utf8(manifest_bytes).map_err(|e| {
                package_invalid(format!("manifest.json is not valid UTF-8: {e}"))
            })?;
            let parsed: SkillPackageManifest = serde_json::from_str(manifest_str)
                .map_err(|e| package_invalid(format!("Malformed manifest.json: {e}")))?;
            validate_manifest(&parsed)?;
            parsed
        } else {
            let def = parse_and_validate_skill_yaml(&raw_yaml).map_err(|e| {
                package_invalid(format!("Invalid skill.yaml: {}", e.message))
            })?;
            let synthesized = SkillPackageManifest {
                format_version: KSSKILL_FORMAT_VERSION,
                slug: def.id,
                version: def.version,
                name: def.name,
                description: def.description,
                stage: def.stage,
                scope: def.scope,
                output_type: def.output.output_type,
                author: None,
                license: None,
            };
            validate_manifest(&synthesized)?;
            synthesized
        };

        let skill_md = match find_case_insensitive_file(&files, "SKILL.md") {
            Some((_, bytes)) => Some(
                String::from_utf8(bytes.to_vec())
                    .map_err(|e| package_invalid(format!("SKILL.md is not valid UTF-8: {e}")))?,
            ),
            None => None,
        };

        let mut prompt_templates = HashMap::new();
        for (path, bytes) in &files {
            if path.to_ascii_lowercase().ends_with(".md.j2") {
                if bytes.contains(&0) {
                    return Err(package_invalid(format!(
                        "Prompt template '{path}' cannot contain NUL bytes"
                    )));
                }
                let text = String::from_utf8(bytes.clone()).map_err(|e| {
                    package_invalid(format!("Prompt template '{path}' is not valid UTF-8: {e}"))
                })?;
                prompt_templates.insert(path.clone(), text);
            }
        }

        let extracted = ExtractedPackage {
            manifest,
            skill_yaml: Some(raw_yaml),
            skill_md,
            prompt_templates,
            skipped_scripts,
            warnings,
        };
        return persist_extracted_package(conn, extracted, overwrite);
    }

    // Case B: Open-source AgentSkills folder containing SKILL.md (+ optional references/ or examples/)
    let mut md_candidates: Vec<(&str, &[u8])> = files
        .iter()
        .filter(|(k, _)| {
            k.rsplit('/')
                .next()
                .is_some_and(|base| base.eq_ignore_ascii_case("SKILL.md"))
        })
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    md_candidates.sort_by_key(|(k, _)| (k.matches('/').count(), *k));

    let Some((skill_md_path, skill_md_bytes)) = md_candidates.first().copied() else {
        return Err(package_invalid(
            "Selected folder must contain skill.yaml or SKILL.md",
        ));
    };

    let mut combined_md = String::from_utf8(skill_md_bytes.to_vec())
        .map_err(|e| package_invalid(format!("SKILL.md is not valid UTF-8: {e}")))?;

    let base_dir = skill_md_path
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_ascii_lowercase())
        .unwrap_or_default();

    let mut ref_bytes_used = 0usize;
    let mut ref_truncated = false;
    for (rel_path, bytes) in &files {
        if rel_path == skill_md_path || !is_reference_doc_path(rel_path, &base_dir) {
            continue;
        }
        let Ok(ref_text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let trimmed = ref_text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let section = format!("\n\n---\n\n## Bundled Reference: {rel_path}\n\n{trimmed}");
        if ref_bytes_used.saturating_add(section.len()) > MAX_BUNDLED_REFERENCE_BYTES {
            ref_truncated = true;
            break;
        }
        combined_md.push_str(&section);
        ref_bytes_used += section.len();
    }
    if ref_truncated {
        warnings.push(REFERENCES_TRUNCATED_WARNING.to_string());
    }

    let derived_stem = if let Some((dir_part, _)) = skill_md_path.rsplit_once('/') {
        dir_part.rsplit('/').next().unwrap_or("SKILL")
    } else {
        folder_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("SKILL")
    };
    let derived_filename = format!("{derived_stem}.md");

    let import_opts = if overwrite {
        Some(SkillImportMdOptions {
            overwrite: Some(true),
            ..Default::default()
        })
    } else {
        None
    };

    let md_declares_vision = skill_md_declares_vision(&combined_md);
    let skill = skill_import_md_with_options(
        conn,
        &combined_md,
        Some(&derived_filename),
        import_opts,
    )?;

    if (skill_steps_contain_vision(&skill.steps) || md_declares_vision)
        && !warnings.iter().any(|w| w == VISION_STEP_SECURITY_WARNING)
    {
        warnings.push(VISION_STEP_SECURITY_WARNING.to_string());
    }

    Ok(SkillPackageImportResult {
        skill,
        warnings,
        skipped_scripts,
    })
}

pub fn import_skill_folder(
    state: &AppState,
    folder_path: &str,
    overwrite: bool,
) -> AppResult<SkillPackageImportResult> {
    let trimmed = folder_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("folderPath cannot be empty"));
    }
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    import_skill_folder_to_conn(&conn, Path::new(trimmed), overwrite)
}

pub(crate) fn normalize_github_skill_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if let Ok(parsed) = reqwest::Url::parse(trimmed)
        && parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("github.com") || h.eq_ignore_ascii_case("www.github.com"))
    {
        let segs: Vec<&str> = parsed
            .path_segments()
            .map(|s| s.filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        // https://github.com/<owner>/<repo>/blob/<ref>/<path...>
        if segs.len() >= 5 && segs[2] == "blob" {
            let owner = segs[0];
            let repo = segs[1];
            let rest = segs[3..].join("/");
            return format!("https://raw.githubusercontent.com/{owner}/{repo}/{rest}");
        }
    }
    trimmed.to_string()
}

fn derive_filename_hint_from_url(url: &reqwest::Url) -> Option<String> {
    let segs: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let last = *segs.last()?;
    let stem = Path::new(last)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(last);
    if matches!(stem.to_ascii_lowercase().as_str(), "skill" | "readme" | "index")
        && segs.len() >= 2
    {
        return Some(format!("{}.md", segs[segs.len() - 2]));
    }
    Some(last.to_string())
}

fn looks_like_html_webpage(text: &str) -> bool {
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    while rest.starts_with("<!--") {
        if let Some(end) = rest[4..].find("-->") {
            rest = rest[4 + end + 3..].trim_start();
        } else {
            break;
        }
    }
    let head: String = rest.chars().take(32).collect::<String>().to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

pub async fn import_skill_from_url_with_policy(
    state: &AppState,
    raw_url: &str,
    options: Option<SkillImportMdOptions>,
    policy: DownloadPolicy,
) -> AppResult<SkillPackageImportResult> {
    let (final_url, raw_bytes) = tokio::time::timeout(
        Duration::from_secs(URL_SKILL_FETCH_TIMEOUT_SECS),
        async {
            let mut current_url = normalize_github_skill_url(raw_url);
            for hop in 0..=MAX_URL_REDIRECT_HOPS {
                let (url, host, addrs) = validate_and_resolve_url(&current_url, policy).await?;
                let client = build_pinned_client(&host, &addrs)?;
                let resp = client
                    .get(url.clone())
                    .header(reqwest::header::USER_AGENT, "KnowStar/0.3")
                    .header(
                        reqwest::header::ACCEPT,
                        "text/markdown, text/plain;q=0.9, */*;q=0.5",
                    )
                    .send()
                    .await
                    .map_err(|e| {
                        AppError::network(format!("Failed to fetch SKILL.md URL: {e}"))
                    })?;

                if resp.status().is_redirection() {
                    if hop >= MAX_URL_REDIRECT_HOPS {
                        return Err(AppError::network(
                            "Too many redirects while fetching SKILL.md URL",
                        ));
                    }
                    let loc = resp
                        .headers()
                        .get(reqwest::header::LOCATION)
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(|| {
                            AppError::network("Redirect response missing Location header")
                        })?;
                    let next = url.join(loc).map_err(|e| {
                        AppError::ssrf_blocked(format!("Invalid redirect URL: {e}"))
                    })?;
                    current_url = next.to_string();
                    continue;
                }

                if !resp.status().is_success() {
                    return Err(AppError::http(format!(
                        "Failed to fetch SKILL.md URL: HTTP {}",
                        resp.status().as_u16()
                    )));
                }

                if let Some(len) = resp.content_length()
                    && len as usize > MAX_URL_SKILL_BYTES
                {
                    return Err(AppError::download_too_large());
                }

                let mut stream = resp.bytes_stream();
                let mut buf = Vec::new();
                while let Some(chunk) = stream.next().await {
                    let chunk = chunk.map_err(|e| {
                        AppError::network(format!("Failed reading remote SKILL.md: {e}"))
                    })?;
                    if buf.len().saturating_add(chunk.len()) > MAX_URL_SKILL_BYTES {
                        return Err(AppError::download_too_large());
                    }
                    buf.extend_from_slice(&chunk);
                }

                return Ok::<(reqwest::Url, Vec<u8>), AppError>((url, buf));
            }
            Err(AppError::network(
                "Too many redirects while fetching SKILL.md URL",
            ))
        },
    )
    .await
    .map_err(|_| AppError::network("Timed out fetching SKILL.md URL (30s limit)"))??;

    if raw_bytes.contains(&0) {
        return Err(AppError::skill_invalid(
            "Remote SKILL.md contains binary NUL bytes",
        ));
    }

    let markdown = String::from_utf8(raw_bytes)
        .map_err(|e| AppError::skill_invalid(format!("Remote SKILL.md is not valid UTF-8: {e}")))?;
    if looks_like_html_webpage(&markdown) {
        return Err(AppError::skill_invalid(
            "Remote URL returned an HTML webpage instead of a raw SKILL.md file; please provide a raw SKILL.md URL",
        ));
    }
    let filename_hint = derive_filename_hint_from_url(&final_url);

    let md_declares_vision = skill_md_declares_vision(&markdown);
    let skill = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        skill_import_md_with_options(&conn, &markdown, filename_hint.as_deref(), options)?
    };

    let mut warnings = Vec::new();
    if skill_steps_contain_vision(&skill.steps) || md_declares_vision {
        warnings.push(VISION_STEP_SECURITY_WARNING.to_string());
    }

    Ok(SkillPackageImportResult {
        skill,
        warnings,
        skipped_scripts: Vec::new(),
    })
}

pub async fn import_skill_from_url(
    state: &AppState,
    raw_url: &str,
    options: Option<SkillImportMdOptions>,
) -> AppResult<SkillPackageImportResult> {
    import_skill_from_url_with_policy(state, raw_url, options, DownloadPolicy::strict()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::skills::loader::{
        seed_builtin_skills, seed_community_skills, seed_research_skills, skill_delete_custom,
    };
    use tempfile::tempdir;

    fn write_test_zip(path: &Path, entries: &[(&str, &[u8], Option<u32>)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        for (name, data, unix_mode) in entries {
            let mut opts =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            if let Some(mode) = unix_mode {
                opts = opts.unix_permissions(*mode);
            }
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    fn valid_manifest_json(slug: &str) -> Vec<u8> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "slug": slug,
            "version": "1.2.0",
            "name": { "zh-CN": "测试技能", "en-US": "Test Skill" },
            "description": { "zh-CN": "技能描述", "en-US": "Skill description" },
            "stage": "learn",
            "scope": ["material", "course"],
            "outputType": "document",
            "author": "KnowStar Test",
            "license": "MIT"
        }))
        .unwrap()
    }

    fn valid_skill_yaml(slug: &str) -> Vec<u8> {
        format!(
            "id: {slug}\n\
             version: 1.2.0\n\
             name:\n  zh-CN: 测试技能\n  en-US: Test Skill\n\
             description:\n  zh-CN: 技能描述\n  en-US: Skill description\n\
             stage: learn\n\
             scope:\n  - material\n  - course\n\
             params:\n  out_lang:\n    type: lang\n    default: \"@ui\"\n\
             steps:\n  - id: ctx\n    use: retrieve\n    with:\n      top_k: 12\n  - id: run\n    use: llm\n    role: main\n    prompt: prompts/main.{{{{ out_lang }}}}.md.j2\n    output:\n      format: ks-markdown\n\
             output:\n  type: document\n  from: \"{{{{ run.output }}}}\"\n"
        )
        .into_bytes()
    }

    #[test]
    fn ksskill_export_and_import_roundtrip_preserves_yaml_prompts_and_skill_md() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        let dir = tempdir().unwrap();

        let saved = skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: None,
                id: Some("custom.roundtrip-notes".to_string()),
                version: Some("1.0.0".to_string()),
                stage: Some("any".to_string()),
                scope: Some(vec!["course".to_string(), "material".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "往返测试笔记".to_string()),
                    ("en-US".to_string(), "Roundtrip Notes".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "用于打包往返测试".to_string()),
                    ("en-US".to_string(), "For package roundtrip test".to_string()),
                ])),
                detail_enabled: None,
                output_type: Some("document".to_string()),
                definition_yaml: None,
                prompt_templates: HashMap::from([
                    (
                        "prompts/main.zh-CN.md.j2".to_string(),
                        "<!-- KS_SYSTEM -->\n中文提示\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}"
                            .to_string(),
                    ),
                    (
                        "prompts/main.en-US.md.j2".to_string(),
                        "<!-- KS_SYSTEM -->\nEnglish prompt\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}"
                            .to_string(),
                    ),
                ]),
                enabled: Some(true),
                skill_md: Some("---\nname: Roundtrip Notes\n---\n\nCustom skill markdown body.".to_string()),
            },
        )
        .unwrap();

        let pkg_path = dir.path().join("roundtrip.ksskill");
        let export_res = export_ksskill_from_conn(&conn, &saved.id, &pkg_path).unwrap();
        assert_eq!(export_res.slug, "custom.roundtrip-notes");
        assert!(export_res.bytes_written > 0);
        assert_eq!(export_res.file_count, 5); // manifest.json, skill.yaml, 2 prompts, SKILL.md

        // Delete original and re-import from .ksskill archive
        skill_delete_custom(&conn, &saved.id).unwrap();
        let import_res = import_ksskill_to_conn(&conn, &pkg_path).unwrap();
        assert!(import_res.warnings.is_empty());
        assert!(import_res.skipped_scripts.is_empty());
        assert_eq!(import_res.skill.id, "custom.roundtrip-notes");
        assert_eq!(import_res.skill.source, "custom");
        assert_eq!(import_res.skill.stage, "any");
        assert_eq!(import_res.skill.prompt_templates.len(), 2);
        assert!(import_res
            .skill
            .skill_md
            .contains("Custom skill markdown body."));
    }

    #[test]
    fn ksskill_import_skill_md_only_with_manifest_overrides() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let pkg_path = dir.path().join("md-only.ksskill");

        let manifest = valid_manifest_json("custom.md-only-pkg");
        let skill_md = b"---\nname: Old Name\n---\n\nFocus on derivations and clear proofs.\n";
        write_test_zip(
            &pkg_path,
            &[
                ("manifest.json", &manifest, None),
                ("SKILL.md", skill_md, None),
            ],
        );

        let res = import_ksskill_to_conn(&conn, &pkg_path).unwrap();
        assert_eq!(res.skill.id, "custom.md-only-pkg");
        assert_eq!(res.skill.source, "skill_md");
        assert_eq!(res.skill.version, "1.2.0");
        assert_eq!(res.skill.name.get("en-US").map(String::as_str), Some("Test Skill"));
        assert!(res.skill.prompt_templates.contains_key("prompts/skill.md.j2"));
    }

    #[test]
    fn ksskill_rejects_zip_slip_absolute_drive_and_null_byte_paths() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let manifest = valid_manifest_json("custom.evil");

        for (label, bad_path) in [
            ("parent_traversal", "../evil.txt"),
            ("nested_traversal", "prompts/../../evil.txt"),
            ("leading_slash", "/etc/passwd"),
            ("leading_backslash", "\\Windows\\evil.txt"),
            ("windows_drive", "C:\\evil.txt"),
            ("null_byte", "prompts/main\0.md.j2"),
        ] {
            let pkg_path = dir.path().join(format!("{label}.ksskill"));
            write_test_zip(
                &pkg_path,
                &[
                    ("manifest.json", &manifest, None),
                    (bad_path, b"evil", None),
                ],
            );
            let err = import_ksskill_to_conn(&conn, &pkg_path).unwrap_err();
            assert_eq!(err.code, "package_invalid", "failed for {label}: {err:?}");
        }
    }

    #[test]
    fn ksskill_rejects_unix_symlinks() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let pkg_path = dir.path().join("symlink.ksskill");

        let manifest = valid_manifest_json("custom.symlink");
        let file = std::fs::File::create(&pkg_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(&manifest).unwrap();
        zip.add_symlink("prompts/link.md.j2", "/etc/passwd", opts)
            .unwrap();
        zip.finish().unwrap();

        let err = import_ksskill_to_conn(&conn, &pkg_path).unwrap_err();
        assert_eq!(err.code, "package_invalid");
        assert!(err.message.to_lowercase().contains("symbolic link"));
    }

    #[test]
    fn ksskill_rejects_over_64_entries() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let pkg_path = dir.path().join("too-many.ksskill");

        let file = std::fs::File::create(&pkg_path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(&valid_manifest_json("custom.many")).unwrap();
        for i in 0..64 {
            zip.start_file(format!("extra/{i}.txt"), opts).unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap(); // 65 entries total (> 64)

        let err = import_ksskill_to_conn(&conn, &pkg_path).unwrap_err();
        assert_eq!(err.code, "package_invalid");
        assert!(err.message.contains("64"));
    }

    #[test]
    fn ksskill_rejects_uncompressed_zip_bomb_over_10mb() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let pkg_path = dir.path().join("bomb.ksskill");

        // Highly compressible 11 MB zero payload compresses far under 10 MB on disk
        let bomb_payload = vec![b'A'; 11 * 1024 * 1024];
        let manifest = valid_manifest_json("custom.bomb");
        write_test_zip(
            &pkg_path,
            &[
                ("manifest.json", &manifest, None),
                ("prompts/huge.md.j2", &bomb_payload, None),
            ],
        );
        let compressed_len = std::fs::metadata(&pkg_path).unwrap().len();
        assert!(compressed_len < 1024 * 1024, "test setup should compress < 1MB");

        let err = import_ksskill_to_conn(&conn, &pkg_path).unwrap_err();
        assert_eq!(err.code, "package_invalid");
        assert!(err.message.contains("10 MB"));
    }

    #[test]
    fn ksskill_skips_executable_scripts_with_warning_and_imports_yaml() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();
        let pkg_path = dir.path().join("with-scripts.ksskill");

        let slug = "custom.scripted-pkg";
        let manifest = valid_manifest_json(slug);
        let yaml = valid_skill_yaml(slug);
        let prompt = b"<!-- KS_SYSTEM -->\nPrompt\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}";
        write_test_zip(
            &pkg_path,
            &[
                ("manifest.json", &manifest, None),
                ("skill.yaml", &yaml, None),
                ("prompts/main.zh-CN.md.j2", prompt, None),
                ("prompts/main.en-US.md.j2", prompt, None),
                ("scripts/helper.py", b"print('hi')", None),
                ("bin/RUN.PS1", b"Write-Host hi", None),
                ("native/tool.EXE", b"MZ", None),
            ],
        );

        let res = import_ksskill_to_conn(&conn, &pkg_path).unwrap();
        assert_eq!(res.skill.id, slug);
        assert_eq!(res.skill.source, "custom");
        assert_eq!(
            res.skipped_scripts,
            vec!["scripts/helper.py", "bin/RUN.PS1", "native/tool.EXE"]
        );
        assert_eq!(DISABLED_SCRIPTS_WARNING, "skill_scripts_disabled");
        assert!(
            res.warnings
                .iter()
                .any(|w| w == DISABLED_SCRIPTS_WARNING),
            "expected disabled scripts warning code, got {:?}",
            res.warnings
        );
        assert!(
            res.warnings.iter().all(|w| w.is_ascii()),
            "package warnings must be ASCII i18n codes, got {:?}",
            res.warnings
        );
    }

    #[test]
    fn ksskill_rejects_builtin_research_and_community_slug_collisions() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        let dir = tempdir().unwrap();

        for collision_slug in [
            "ks.learn.lecture-notes",
            "ks.research.quick-card",
            "community.brainstorming",
        ] {
            let pkg_path = dir.path().join(format!("{collision_slug}.ksskill"));
            let manifest = valid_manifest_json(collision_slug);
            let yaml = valid_skill_yaml(collision_slug);
            let prompt = b"<!-- KS_SYSTEM -->\nHi\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}";
            write_test_zip(
                &pkg_path,
                &[
                    ("manifest.json", &manifest, None),
                    ("skill.yaml", &yaml, None),
                    ("prompts/main.zh-CN.md.j2", prompt, None),
                    ("prompts/main.en-US.md.j2", prompt, None),
                ],
            );

            let err = import_ksskill_to_conn(&conn, &pkg_path).unwrap_err();
            assert_eq!(err.code, "package_invalid");
            assert!(
                err.message.contains("builtin")
                    || err.message.contains("research")
                    || err.message.contains("community"),
                "unexpected error message: {}",
                err.message
            );
        }
    }

    #[test]
    fn ksskill_import_emits_security_warning_when_vision_step_is_present() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();

        // 1) skill.yaml containing a vision step
        let yaml_pkg = dir.path().join("vision-yaml.ksskill");
        let slug = "custom.vision-check";
        let manifest = valid_manifest_json(slug);
        let vision_yaml = format!(
            "id: {slug}\n\
             version: 1.2.0\n\
             name:\n  zh-CN: 图像技能\n  en-US: Vision Skill\n\
             description:\n  zh-CN: 图像解析\n  en-US: Vision parse\n\
             stage: learn\n\
             scope:\n  - material\n\
             steps:\n  - id: ocr_img\n    use: vision\n    with:\n      image_path: \"materials/sample.png\"\n\
             output:\n  type: document\n  from: \"{{{{ ocr_img.output }}}}\"\n"
        );
        write_test_zip(
            &yaml_pkg,
            &[
                ("manifest.json", &manifest, None),
                ("skill.yaml", vision_yaml.as_bytes(), None),
            ],
        );
        let res_yaml = import_ksskill_to_conn(&conn, &yaml_pkg).unwrap();
        assert_eq!(VISION_STEP_SECURITY_WARNING, "skill_vision_step_security");
        assert!(
            res_yaml
                .warnings
                .iter()
                .any(|w| w == VISION_STEP_SECURITY_WARNING),
            "expected vision security warning for skill.yaml, got {:?}",
            res_yaml.warnings
        );
        assert!(res_yaml.warnings.iter().all(|w| w.is_ascii()));

        // 2) SKILL.md declaring vision role/step
        let md_pkg = dir.path().join("vision-md.ksskill");
        let md_slug = "custom.vision-md-check";
        let md_manifest = valid_manifest_json(md_slug);
        let vision_md = b"---\nname: Vision MD\nrole: vision\n---\n\nExtract equations from image.\n";
        write_test_zip(
            &md_pkg,
            &[
                ("manifest.json", &md_manifest, None),
                ("SKILL.md", vision_md, None),
            ],
        );
        let res_md = import_ksskill_to_conn(&conn, &md_pkg).unwrap();
        assert!(
            res_md
                .warnings
                .iter()
                .any(|w| w == VISION_STEP_SECURITY_WARNING),
            "expected vision security warning for SKILL.md, got {:?}",
            res_md.warnings
        );
    }

    #[test]
    fn ksskill_roundtrip_preserves_root_level_prompt_templates() {
        let conn = crate::db::open_memory().unwrap();
        let slug = "custom.root-prompt-roundtrip";
        let yaml = format!(
            "id: {slug}\n\
             version: 1.0.0\n\
             name:\n  zh-CN: 根模板测试\n  en-US: Root Prompt Test\n\
             description:\n  zh-CN: 测试根路径模板导出导入\n  en-US: Roundtrip root template\n\
             stage: learn\n\
             scope:\n  - course\n\
             steps:\n  - id: draft\n    use: llm\n    role: main\n    prompt: draft.md.j2\n\
             output:\n  type: document\n  from: draft\n"
        );
        skill_save_custom(
            &conn,
            SaveCustomSkillInput {
                slug: Some(slug.to_string()),
                id: None,
                version: Some("1.0.0".to_string()),
                stage: Some("learn".to_string()),
                scope: Some(vec!["course".to_string()]),
                name: Some(HashMap::from([
                    ("zh-CN".to_string(), "根模板测试".to_string()),
                    ("en-US".to_string(), "Root Prompt Test".to_string()),
                ])),
                description: Some(HashMap::from([
                    ("zh-CN".to_string(), "测试根路径模板导出导入".to_string()),
                    ("en-US".to_string(), "Roundtrip root template".to_string()),
                ])),
                detail_enabled: None,
                output_type: Some("document".to_string()),
                definition_yaml: Some(yaml),
                prompt_templates: HashMap::from([(
                    "draft.md.j2".to_string(),
                    "Summarize {{ scope_title }}.".to_string(),
                )]),
                enabled: Some(true),
                skill_md: Some("# Root Prompt Test\n".to_string()),
            },
        )
        .unwrap();

        let dir = tempdir().unwrap();
        let pkg = dir.path().join("root-prompt.ksskill");
        export_ksskill_from_conn(&conn, slug, &pkg).unwrap();
        crate::skills::loader::skill_delete_custom(&conn, slug).unwrap();

        let imported = import_ksskill_to_conn(&conn, &pkg).unwrap();
        assert_eq!(imported.skill.id, slug);
        assert!(imported.warnings.is_empty());
        assert_eq!(
            imported.skill.prompt_templates.get("draft.md.j2").map(String::as_str),
            Some("Summarize {{ scope_title }}.")
        );
    }

    #[test]
    fn ksskill_export_remaps_protected_skills_for_clean_roundtrip_and_supports_overwrite() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        let dir = tempdir().unwrap();

        for (src_slug, expected_slug) in [
            ("ks.learn.lecture-notes", "custom.learn.lecture-notes"),
            ("ks.research.quick-card", "custom.research.quick-card"),
            ("community.obsidian-markdown", "custom.obsidian-markdown"),
        ] {
            let pkg = dir.path().join(format!("{src_slug}.ksskill"));
            let exp = export_ksskill_from_conn(&conn, src_slug, &pkg).unwrap();
            assert_eq!(exp.slug, expected_slug);

            let imp = import_ksskill_to_conn(&conn, &pkg).unwrap();
            assert_eq!(imp.skill.id, expected_slug);

            // Second import without overwrite fails, with overwrite succeeds
            let dup_err = import_ksskill_to_conn(&conn, &pkg).unwrap_err();
            assert_eq!(dup_err.code, "skill_invalid");

            let imp_overwrite = import_ksskill_to_conn_with_options(&conn, &pkg, true).unwrap();
            assert_eq!(imp_overwrite.skill.id, expected_slug);
        }

        // Batch export custom skills bundle packages all 3 custom skills
        let bundle_path = dir.path().join("custom-backup.zip");
        let backup = export_custom_skills_bundle_from_conn(&conn, &bundle_path).unwrap();
        assert_eq!(backup.exported_count, 3);
        assert!(backup.bytes_written > 0);
        let zfile = std::fs::File::open(&bundle_path).unwrap();
        let zarch = ZipArchive::new(zfile).unwrap();
        assert_eq!(zarch.len(), 3);
    }

    #[test]
    fn skill_folder_import_supports_yaml_and_skill_md_with_references_and_script_skipping() {
        let conn = open_memory().unwrap();
        let dir = tempdir().unwrap();

        // 1. Folder with SKILL.md + references/*.md + executable script
        let md_folder = dir.path().join("my-note-style");
        std::fs::create_dir_all(md_folder.join("references")).unwrap();
        std::fs::create_dir_all(md_folder.join("scripts")).unwrap();
        std::fs::write(
            md_folder.join("SKILL.md"),
            "---\nname: My Note Style\ndescription: Clean notes\n---\n\nWrite crisp notes.\n",
        )
        .unwrap();
        std::fs::write(
            md_folder.join("references").join("callout-guide.md"),
            "Use callouts for proofs.",
        )
        .unwrap();
        std::fs::write(md_folder.join("scripts").join("run.py"), "print('nope')").unwrap();

        let res_md = import_skill_folder_to_conn(&conn, &md_folder, false).unwrap();
        assert_eq!(res_md.skill.id, "custom.my-note-style");
        assert_eq!(res_md.skill.stage, "any");
        assert_eq!(res_md.skipped_scripts, vec!["scripts/run.py".to_string()]);
        assert!(res_md.skill.skill_md.contains("Bundled Reference: references/callout-guide.md"));
        assert!(res_md.skill.skill_md.contains("Use callouts for proofs."));

        // 2. Folder with skill.yaml + prompts/*.md.j2 (without manifest.json)
        let yaml_folder = dir.path().join("yaml-skill");
        std::fs::create_dir_all(yaml_folder.join("prompts")).unwrap();
        std::fs::write(yaml_folder.join("skill.yaml"), valid_skill_yaml("custom.folder-yaml")).unwrap();
        let prompt = b"<!-- KS_SYSTEM -->\nPrompt\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}";
        std::fs::write(yaml_folder.join("prompts").join("main.zh-CN.md.j2"), prompt).unwrap();
        std::fs::write(yaml_folder.join("prompts").join("main.en-US.md.j2"), prompt).unwrap();

        let res_yaml = import_skill_folder_to_conn(&conn, &yaml_folder, false).unwrap();
        assert_eq!(res_yaml.skill.id, "custom.folder-yaml");
        assert_eq!(res_yaml.skill.source, "custom");
    }

    #[tokio::test]
    async fn skill_url_import_normalizes_github_blocks_ssrf_and_fetches_mock_server() {
        use std::sync::{Arc, Mutex};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        assert_eq!(
            normalize_github_skill_url("https://github.com/org/repo/blob/main/skills/foo/SKILL.md"),
            "https://raw.githubusercontent.com/org/repo/main/skills/foo/SKILL.md"
        );

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(crate::secrets::MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(crate::llm::gateway::LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(crate::sidecar::SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // Strict policy blocks loopback/private URLs
        let ssrf_err = import_skill_from_url(&state, "http://127.0.0.1:8080/SKILL.md", None)
            .await
            .unwrap_err();
        assert_eq!(ssrf_err.code, "ssrf_blocked");

        // Mock server fetch succeeds under test policy and detects vision warning
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/skills/vision-notes/SKILL.md"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "---\nname: Remote Vision Notes\nrole: vision\n---\n\nInspect diagrams carefully.\n",
            ))
            .mount(&server)
            .await;

        let url = format!("{}/skills/vision-notes/SKILL.md", server.uri());
        let imported = import_skill_from_url_with_policy(
            &state,
            &url,
            None,
            DownloadPolicy::test_allow_http_loopback(),
        )
        .await
        .unwrap();
        assert_eq!(imported.skill.id, "custom.vision-notes");
        assert_eq!(imported.skill.stage, "any");
        assert!(
            imported
                .warnings
                .iter()
                .any(|w| w == VISION_STEP_SECURITY_WARNING)
        );
    }

    #[test]
    fn r1_package_and_folder_reject_case_insensitive_spoofs_case_collisions_deep_nesting_and_bad_export_paths() {
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_research_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        let dir = tempdir().unwrap();

        // 1. Case-insensitive protected & reserved namespace rejection on .ksskill and folder import (even with overwrite=true)
        for (idx, spoof_slug) in [
            "KS.learn.lecture-notes",
            "Community.obsidian-markdown",
            "ks.custom-spoof",
            "COMMUNITY.evil",
        ]
        .iter()
        .enumerate()
        {
            let pkg_path = dir.path().join(format!("spoof-{idx}.ksskill"));
            let manifest = valid_manifest_json(spoof_slug);
            write_test_zip(
                &pkg_path,
                &[
                    ("manifest.json", &manifest, None),
                    ("SKILL.md", b"---\nname: Spoof\n---\n\nBody.\n", None),
                ],
            );
            let pkg_err =
                import_ksskill_to_conn_with_options(&conn, &pkg_path, true).unwrap_err();
            assert_eq!(pkg_err.code, "package_invalid", "ksskill accepted {spoof_slug}");

            let folder = dir.path().join(format!("spoof-folder-{idx}"));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("SKILL.md"),
                format!("---\nid: {spoof_slug}\nname: Spoof\n---\n\nBody.\n"),
            )
            .unwrap();
            let folder_err = import_skill_folder_to_conn(&conn, &folder, true).unwrap_err();
            assert_eq!(
                folder_err.code, "skill_invalid",
                "folder import accepted {spoof_slug}"
            );
        }

        // 2. Case-colliding .ksskill ZIP entries (both at root and after single-root-folder strip)
        let collide_root = dir.path().join("collide-root.ksskill");
        let ok_manifest = valid_manifest_json("custom.case-collide");
        write_test_zip(
            &collide_root,
            &[
                ("manifest.json", &ok_manifest, None),
                ("SKILL.md", b"---\nname: Upper\n---\n\nUpper.\n", None),
                ("skill.md", b"---\nname: Lower\n---\n\nLower.\n", None),
            ],
        );
        assert_eq!(
            import_ksskill_to_conn(&conn, &collide_root).unwrap_err().code,
            "package_invalid"
        );

        let collide_wrapped = dir.path().join("collide-wrapped.ksskill");
        write_test_zip(
            &collide_wrapped,
            &[
                ("Pkg/manifest.json", &ok_manifest, None),
                ("Pkg/SKILL.md", b"---\nname: Upper\n---\n\nUpper.\n", None),
                ("pkg/skill.md", b"---\nname: Lower\n---\n\nLower.\n", None),
            ],
        );
        assert_eq!(
            import_ksskill_to_conn(&conn, &collide_wrapped).unwrap_err().code,
            "package_invalid"
        );

        // Lowercase `skill.md` + `MANIFEST.JSON` (without collision) imports cleanly
        let lowercase_ok = dir.path().join("lowercase-ok.ksskill");
        write_test_zip(
            &lowercase_ok,
            &[
                ("MANIFEST.JSON", &valid_manifest_json("custom.lowercase-ok"), None),
                ("skill.md", b"---\nname: Lowercase Skill\n---\n\nWorks cleanly.\n", None),
            ],
        );
        let imp_lower = import_ksskill_to_conn(&conn, &lowercase_ok).unwrap();
        assert_eq!(imp_lower.skill.id, "custom.lowercase-ok");

        // 3. Folder depth > 16 rejected & > 64 directory entries rejected
        let deep_root = dir.path().join("deep-skill");
        let mut cur = deep_root.clone();
        for d in 0..=17 {
            cur = cur.join(format!("d{d}"));
        }
        std::fs::create_dir_all(&cur).unwrap();
        std::fs::write(cur.join("SKILL.md"), "---\nname: Deep\n---\n\nBody.\n").unwrap();
        let deep_err = import_skill_folder_to_conn(&conn, &deep_root, false).unwrap_err();
        assert_eq!(deep_err.code, "package_invalid");

        let many_dirs = dir.path().join("many-empty-dirs");
        std::fs::create_dir_all(&many_dirs).unwrap();
        std::fs::write(
            many_dirs.join("SKILL.md"),
            "---\nname: Many Dirs\n---\n\nBody.\n",
        )
        .unwrap();
        for i in 0..70 {
            std::fs::create_dir_all(many_dirs.join(format!("empty_{i}"))).unwrap();
        }
        let many_err = import_skill_folder_to_conn(&conn, &many_dirs, false).unwrap_err();
        assert_eq!(many_err.code, "package_invalid");

        // 4. Folder symlink / Windows junction outside-root escape rejection
        let outside = dir.path().join("outside-secret");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.md"), "top secret").unwrap();
        let junction_skill = dir.path().join("junction-skill");
        std::fs::create_dir_all(&junction_skill).unwrap();
        std::fs::write(
            junction_skill.join("SKILL.md"),
            "---\nname: Junction Test\n---\n\nBody.\n",
        )
        .unwrap();
        #[cfg(windows)]
        {
            let link_dir = junction_skill.join("references");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_dir)
                .arg(&outside)
                .output();
            if status.is_ok_and(|o| o.status.success()) {
                let esc_err =
                    import_skill_folder_to_conn(&conn, &junction_skill, false).unwrap_err();
                assert_eq!(esc_err.code, "package_invalid");
                let _ = std::fs::remove_dir(&link_dir);
            }
        }
        #[cfg(unix)]
        {
            let link_dir = junction_skill.join("references");
            std::os::unix::fs::symlink(&outside, &link_dir).unwrap();
            let esc_err = import_skill_folder_to_conn(&conn, &junction_skill, false).unwrap_err();
            assert_eq!(esc_err.code, "package_invalid");
        }

        // 5. Export output path validation (directory, NUL, reserved Windows device stems)
        for bad_out in [
            dir.path().to_path_buf(),
            dir.path().join("CON.ksskill"),
            dir.path().join("aux.zip"),
            dir.path().join("LPT1.ksskill"),
            PathBuf::from("bad\0name.ksskill"),
        ] {
            let exp_err =
                export_ksskill_from_conn(&conn, "custom.lowercase-ok", &bad_out).unwrap_err();
            assert_eq!(exp_err.code, "invalid_input", "export accepted {bad_out:?}");

            let bundle_err = export_custom_skills_bundle_from_conn(&conn, &bad_out).unwrap_err();
            assert_eq!(
                bundle_err.code, "invalid_input",
                "bundle export accepted {bad_out:?}"
            );
        }
    }

    #[tokio::test]
    async fn r1_url_import_rejects_html_webpages_nul_bytes_and_protected_slugs() {
        use std::sync::{Arc, Mutex};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_builtin_skills(&conn).unwrap();
        seed_community_skills(&conn).unwrap();
        let http = reqwest::Client::new();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(crate::secrets::MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(crate::llm::gateway::LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(crate::sidecar::SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/page.html"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string("  <!DOCTYPE html><html><body>Not a SKILL.md</body></html>"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/binary.md"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(b"---\nname: Bin\n---\n\nhello\0world".to_vec(), "text/plain"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/spoof.md"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                "---\nid: KS.learn.lecture-notes\nname: Spoof\n---\n\nHijack.\n",
            ))
            .mount(&server)
            .await;

        let policy = DownloadPolicy::test_allow_http_loopback();

        let html_err = import_skill_from_url_with_policy(
            &state,
            &format!("{}/page.html", server.uri()),
            None,
            policy,
        )
        .await
        .unwrap_err();
        assert_eq!(html_err.code, "skill_invalid");
        assert!(html_err.message.contains("raw SKILL.md"));

        let bin_err = import_skill_from_url_with_policy(
            &state,
            &format!("{}/binary.md", server.uri()),
            None,
            policy,
        )
        .await
        .unwrap_err();
        assert_eq!(bin_err.code, "skill_invalid");

        let spoof_err = import_skill_from_url_with_policy(
            &state,
            &format!("{}/spoof.md", server.uri()),
            Some(SkillImportMdOptions {
                overwrite: Some(true),
                ..Default::default()
            }),
            policy,
        )
        .await
        .unwrap_err();
        assert_eq!(spoof_err.code, "skill_invalid");
    }
}
