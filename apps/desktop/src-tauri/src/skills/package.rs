use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{AppError, AppResult};
use crate::skills::community::is_community_slug;
use crate::skills::loader::{
    SaveCustomSkillInput, SkillDetail, SkillStepDef, StepKind, parse_and_validate_skill_yaml,
    skill_get, skill_import_md, skill_save_custom, validate_skill_templates,
};
use crate::skills::registry::BUILTIN_SKILLS;
use crate::skills::research_registry::is_research_slug;
use crate::state::AppState;

pub const KSSKILL_FORMAT_VERSION: u32 = 1;
pub const MAX_PACKAGE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_UNCOMPRESSED_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_PACKAGE_ENTRIES: usize = 64;
pub const DISABLED_SCRIPTS_WARNING: &str = "附带脚本已默认禁用";
pub const VISION_STEP_SECURITY_WARNING: &str =
    "安全提示：该技能包含 vision 图像读取步骤，运行时仅允许访问受控数据目录（materials/、mistakes/）内的真实图片文件";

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

fn is_builtin_slug(slug: &str) -> bool {
    BUILTIN_SKILLS.iter().any(|b| b.slug == slug)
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
    if is_builtin_slug(slug) {
        return Err(package_invalid(format!(
            "Cannot overwrite builtin skill '{slug}'"
        )));
    }
    if is_research_slug(slug) {
        return Err(package_invalid(format!(
            "Cannot overwrite research skill '{slug}'"
        )));
    }
    if is_community_slug(slug) {
        return Err(package_invalid(format!(
            "Cannot overwrite community skill '{slug}'"
        )));
    }
    let existing_source: Option<String> = conn
        .query_row(
            "SELECT source FROM skill WHERE slug = ?1 AND deleted_at IS NULL",
            [slug],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(src) = existing_source {
        if src == "builtin" {
            return Err(package_invalid(format!(
                "Cannot overwrite builtin skill '{slug}'"
            )));
        }
        if src == "research" {
            return Err(package_invalid(format!(
                "Cannot overwrite research skill '{slug}'"
            )));
        }
        if src == "community" {
            return Err(package_invalid(format!(
                "Cannot overwrite community skill '{slug}'"
            )));
        }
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

fn strip_single_root_folder(entries: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    let has_root_descriptor = entries.keys().any(|k| {
        k.eq_ignore_ascii_case("manifest.json")
            || k.eq_ignore_ascii_case("skill.yaml")
            || k.eq_ignore_ascii_case("SKILL.md")
    });
    if has_root_descriptor || entries.is_empty() {
        return entries;
    }

    let first_seg = match entries.keys().next().and_then(|k| k.split_once('/')) {
        Some((prefix, _)) => prefix.to_string(),
        None => return entries,
    };
    let prefix_with_slash = format!("{first_seg}/");
    if entries.keys().all(|k| k.starts_with(&prefix_with_slash)) {
        entries
            .into_iter()
            .map(|(k, v)| (k[prefix_with_slash.len()..].to_string(), v))
            .collect()
    } else {
        entries
    }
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

        if is_executable_script_path(&norm_path) {
            skipped_scripts.push(norm_path);
            continue;
        }

        if !seen_paths.insert(norm_path.clone()) {
            return Err(package_invalid(format!(
                "Duplicate archive entry path: '{norm_path}'"
            )));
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

    let files = strip_single_root_folder(raw_files);

    let manifest_bytes = files
        .get("manifest.json")
        .ok_or_else(|| package_invalid("Missing required manifest.json"))?;
    let manifest_str = std::str::from_utf8(manifest_bytes)
        .map_err(|e| package_invalid(format!("manifest.json is not valid UTF-8: {e}")))?;
    let manifest: SkillPackageManifest = serde_json::from_str(manifest_str)
        .map_err(|e| package_invalid(format!("Malformed manifest.json: {e}")))?;
    validate_manifest(&manifest)?;

    let skill_yaml = match files.get("skill.yaml") {
        Some(bytes) => Some(
            String::from_utf8(bytes.clone())
                .map_err(|e| package_invalid(format!("skill.yaml is not valid UTF-8: {e}")))?,
        ),
        None => None,
    };
    let skill_md = match files.get("SKILL.md") {
        Some(bytes) => Some(
            String::from_utf8(bytes.clone())
                .map_err(|e| package_invalid(format!("SKILL.md is not valid UTF-8: {e}")))?,
        ),
        None => None,
    };

    if skill_yaml.is_none() && skill_md.is_none() {
        return Err(package_invalid(
            "Package must contain skill.yaml or SKILL.md",
        ));
    }

    let mut prompt_templates = HashMap::new();
    for (path, bytes) in &files {
        if path.ends_with(".md.j2") {
            let text = String::from_utf8(bytes.clone()).map_err(|e| {
                package_invalid(format!("Prompt template '{path}' is not valid UTF-8: {e}"))
            })?;
            prompt_templates.insert(path.clone(), text);
        }
    }

    let mut warnings = Vec::new();
    if !skipped_scripts.is_empty() {
        warnings.push(format!(
            "{DISABLED_SCRIPTS_WARNING}：{}",
            skipped_scripts.join(", ")
        ));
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
    if output_path.as_os_str().is_empty() {
        return Err(AppError::invalid_input("outputPath cannot be empty"));
    }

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
    if trimmed_out.is_empty() {
        return Err(AppError::invalid_input("outputPath cannot be empty"));
    }

    let detail = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        skill_get(&conn, trimmed_slug)?
    };

    write_ksskill_archive(&detail, Path::new(trimmed_out))
}

fn write_ksskill_archive(
    detail: &SkillDetail,
    output_path: &Path,
) -> AppResult<SkillPackageExportResult> {
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            AppError::export_failed(format!("Failed to create output directory: {e}"))
        })?;
    }

    let manifest = SkillPackageManifest {
        format_version: KSSKILL_FORMAT_VERSION,
        slug: detail.id.clone(),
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

    let file = std::fs::File::create(output_path)
        .map_err(|e| AppError::export_failed(format!("Failed to create .ksskill file: {e}")))?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut file_count = 0usize;

    zip.start_file("manifest.json", options)
        .map_err(|e| AppError::export_failed(format!("ZIP start_file manifest.json failed: {e}")))?;
    zip.write_all(manifest_json.as_bytes())
        .map_err(|e| AppError::export_failed(format!("ZIP write manifest.json failed: {e}")))?;
    file_count += 1;

    zip.start_file("skill.yaml", options)
        .map_err(|e| AppError::export_failed(format!("ZIP start_file skill.yaml failed: {e}")))?;
    zip.write_all(detail.definition_yaml.as_bytes())
        .map_err(|e| AppError::export_failed(format!("ZIP write skill.yaml failed: {e}")))?;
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
        zip.start_file("SKILL.md", options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file SKILL.md failed: {e}")))?;
        zip.write_all(detail.skill_md.as_bytes())
            .map_err(|e| AppError::export_failed(format!("ZIP write SKILL.md failed: {e}")))?;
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
        zip.start_file("LICENSE", options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file LICENSE failed: {e}")))?;
        zip.write_all(license_text.as_bytes())
            .map_err(|e| AppError::export_failed(format!("ZIP write LICENSE failed: {e}")))?;
        file_count += 1;
    }

    zip.finish()
        .map_err(|e| AppError::export_failed(format!("Failed to finalize .ksskill archive: {e}")))?;

    let bytes_written = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);

    Ok(SkillPackageExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        slug: detail.id.clone(),
        bytes_written,
        file_count,
    })
}

fn skill_steps_contain_vision(steps: &[SkillStepDef]) -> bool {
    steps
        .iter()
        .any(|s| s.step_use == StepKind::Vision || skill_steps_contain_vision(&s.steps))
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
        .is_some_and(|seq| {
            seq.iter().any(|item| {
                item.get("use")
                    .and_then(|u| u.as_str())
                    .is_some_and(|u| u.trim().eq_ignore_ascii_case("vision"))
            })
        });
    role_is_vision || steps_have_vision
}

fn persist_extracted_package(
    conn: &Connection,
    mut extracted: ExtractedPackage,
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

        skill_save_custom(
            conn,
            SaveCustomSkillInput {
                slug: None,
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
        skill_import_md(conn, &merged_md, Some("SKILL.md"))?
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
    if archive_path.as_os_str().is_empty() {
        return Err(AppError::invalid_input("archivePath cannot be empty"));
    }
    let extracted = parse_ksskill_archive(archive_path)?;
    persist_extracted_package(conn, extracted)
}

pub fn import_ksskill(
    state: &AppState,
    archive_path: &str,
) -> AppResult<SkillPackageImportResult> {
    let trimmed = archive_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("archivePath cannot be empty"));
    }
    let extracted = parse_ksskill_archive(Path::new(trimmed))?;
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    persist_extracted_package(&conn, extracted)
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
        assert!(
            res.warnings
                .iter()
                .any(|w| w.contains(DISABLED_SCRIPTS_WARNING)),
            "expected disabled scripts warning, got {:?}",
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
        assert!(
            res_yaml
                .warnings
                .iter()
                .any(|w| w == VISION_STEP_SECURITY_WARNING),
            "expected vision security warning for skill.yaml, got {:?}",
            res_yaml.warnings
        );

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
}
