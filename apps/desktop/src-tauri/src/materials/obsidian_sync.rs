use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::materials::import::{import_material, replace_material_from_external_path};
use crate::materials::{Material, get_material};
use crate::settings::get_settings;
use crate::state::AppState;

const OBSIDIAN_BINDINGS_KV_KEY: &str = "obsidian_vault_bindings_v1";
const MAX_VAULT_NOTES: usize = 2000;
pub const MAX_VAULT_SCAN_DEPTH: usize = 32;
pub const MAX_OBSIDIAN_NOTE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_SYNC_BATCH_PATHS: usize = 500;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianNoteMetadata {
    pub frontmatter_tags: Vec<String>,
    pub aliases: Vec<String>,
    pub wikilinks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianVaultNoteEntry {
    pub relative_path: String,
    pub title: String,
    pub size_bytes: u64,
    pub modified_at: i64,
    pub synced_material_id: Option<String>,
    pub needs_update: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianVaultSyncRequest {
    #[serde(default)]
    pub vault_path: Option<String>,
    pub relative_paths: Vec<String>,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub enable_vision: Option<bool>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianVaultSyncItem {
    pub material: Material,
    pub source_rel_path: String,
    pub action: String,
    pub metadata: ObsidianNoteMetadata,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObsidianVaultSyncResult {
    pub created_count: usize,
    pub updated_count: usize,
    pub unchanged_count: usize,
    pub items: Vec<ObsidianVaultSyncItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObsidianSyncBindingRecord {
    material_id: String,
    last_sha256: String,
    source_rel_path: String,
    metadata: ObsidianNoteMetadata,
    updated_at: i64,
}

fn load_bindings(conn: &Connection) -> AppResult<HashMap<String, ObsidianSyncBindingRecord>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [OBSIDIAN_BINDINGS_KV_KEY],
            |r| r.get(0),
        )
        .optional()?;
    match raw {
        Some(json) => Ok(serde_json::from_str(&json).unwrap_or_default()),
        None => Ok(HashMap::new()),
    }
}

fn save_bindings(
    conn: &Connection,
    bindings: &HashMap<String, ObsidianSyncBindingRecord>,
) -> AppResult<()> {
    let json = serde_json::to_string(bindings)?;
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![OBSIDIAN_BINDINGS_KV_KEY, json, now],
    )?;
    Ok(())
}

fn binding_key(scope_key: &str, canonical_note_path: &Path) -> String {
    format!("{scope_key}::{}", canonical_note_path.to_string_lossy())
}

fn scope_key_for_course(course_id: Option<&str>) -> String {
    match course_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(cid) => format!("course:{cid}"),
        None => "implicit".to_string(),
    }
}

fn sha256_file_hex(path: &Path) -> AppResult<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn resolve_vault_root(conn: &Connection, explicit_vault: Option<&str>) -> AppResult<PathBuf> {
    let settings = get_settings(conn)?;
    let raw = explicit_vault
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(settings.obsidian_vault_path.as_deref())
        .ok_or_else(|| AppError::invalid_input("Obsidian vault path is not configured"))?;
    let path = PathBuf::from(raw);
    if !path.is_dir() {
        return Err(AppError::file_not_found(raw));
    }
    std::fs::canonicalize(&path).map_err(|e| {
        AppError::invalid_input(format!("Failed to resolve Obsidian vault directory: {e}"))
    })
}

fn resolve_safe_note_path(vault_root: &Path, raw_rel: &str) -> AppResult<(String, PathBuf)> {
    let normalized = raw_rel.trim().replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Empty relative note path"));
    }
    let mut cur = vault_root.to_path_buf();
    let mut segs: Vec<String> = Vec::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.contains('\0') || s == "." || s == ".." {
                    return Err(AppError::invalid_input(format!(
                        "Unsafe note path: '{raw_rel}'"
                    )));
                }
                cur.push(seg);
                let meta = std::fs::symlink_metadata(&cur).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        AppError::file_not_found(raw_rel)
                    } else {
                        AppError::invalid_input(format!(
                            "Failed to inspect note path '{raw_rel}': {e}"
                        ))
                    }
                })?;
                if meta.file_type().is_symlink() {
                    return Err(AppError::invalid_input(format!(
                        "Symbolic link is not allowed in Obsidian vault sync: '{raw_rel}'"
                    )));
                }
                segs.push(s.to_string());
            }
            _ => {
                return Err(AppError::invalid_input(format!(
                    "Relative note path cannot traverse outside vault: '{raw_rel}'"
                )));
            }
        }
    }
    if segs.is_empty() {
        return Err(AppError::invalid_input("Empty relative note path"));
    }
    if segs.len().saturating_sub(1) > MAX_VAULT_SCAN_DEPTH {
        return Err(AppError::invalid_input(format!(
            "Note path exceeds maximum directory depth ({MAX_VAULT_SCAN_DEPTH}): '{raw_rel}'"
        )));
    }
    let canon = std::fs::canonicalize(&cur).map_err(|_| AppError::file_not_found(raw_rel))?;
    if !canon.starts_with(vault_root) || !canon.is_file() {
        return Err(AppError::invalid_input(format!(
            "Note path escapes vault root: '{raw_rel}'"
        )));
    }
    let ext = canon
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext != "md" && ext != "markdown" {
        return Err(AppError::unsupported_format(format!(
            "Obsidian sync only supports Markdown notes: '{raw_rel}'"
        )));
    }
    Ok((segs.join("/"), canon))
}

pub fn parse_obsidian_note_metadata(markdown: &str) -> (Option<String>, ObsidianNoteMetadata) {
    let normalized = markdown.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut title: Option<String> = None;
    let mut frontmatter_tags: Vec<String> = Vec::new();
    let mut aliases: Vec<String> = Vec::new();
    let mut body_start_idx = 0usize;

    let lines: Vec<&str> = normalized.lines().collect();
    if lines.first().is_some_and(|l| l.trim() == "---") {
        let mut fm_lines = Vec::new();
        for (idx, line) in lines.iter().enumerate().skip(1) {
            let t = line.trim();
            if t == "---" || t == "..." {
                body_start_idx = idx + 1;
                break;
            }
            fm_lines.push(*line);
        }
        if body_start_idx > 0
            && let Ok(serde_yaml_ng::Value::Mapping(map)) =
                serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&fm_lines.join("\n"))
        {
            if let Some(t) = map
                .get(serde_yaml_ng::Value::String("title".to_string()))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                title = Some(t.to_string());
            }
            let extract_str_list = |key: &str| -> Vec<String> {
                match map.get(serde_yaml_ng::Value::String(key.to_string())) {
                    Some(serde_yaml_ng::Value::Sequence(seq)) => seq
                        .iter()
                        .filter_map(|v| v.as_str())
                        .map(|s| s.trim().trim_start_matches('#').to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    Some(serde_yaml_ng::Value::String(s)) => s
                        .split([',', ' '])
                        .map(|p| p.trim().trim_start_matches('#').to_string())
                        .filter(|p| !p.is_empty())
                        .collect(),
                    _ => Vec::new(),
                }
            };
            frontmatter_tags = extract_str_list("tags");
            aliases = extract_str_list("aliases");
        }
    }

    let mut wikilinks: Vec<String> = Vec::new();
    let mut seen_links: HashSet<String> = HashSet::new();
    let mut in_fence = false;

    for line in &lines[body_start_idx..] {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let mut rest = *line;
        while let Some(open_idx) = rest.find("[[") {
            let after_open = &rest[open_idx + 2..];
            let Some(close_idx) = after_open.find("]]") else {
                break;
            };
            let inner = after_open[..close_idx].trim();
            if !inner.is_empty() && !inner.starts_with("cite:") && !inner.contains('\n') {
                let target = inner
                    .split('|')
                    .next()
                    .unwrap_or(inner)
                    .split('#')
                    .next()
                    .unwrap_or(inner)
                    .trim();
                if !target.is_empty() && seen_links.insert(target.to_ascii_lowercase()) {
                    wikilinks.push(target.to_string());
                }
            }
            rest = &after_open[close_idx + 2..];
        }
    }

    (
        title,
        ObsidianNoteMetadata {
            frontmatter_tags,
            aliases,
            wikilinks,
        },
    )
}

fn should_skip_vault_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "__pycache__" | "target")
}

fn collect_vault_markdown_files(
    vault_root: &Path,
    current: &Path,
    rel_prefix: &str,
    depth: usize,
    out: &mut Vec<(String, PathBuf, u64, i64)>,
) -> AppResult<()> {
    if out.len() >= MAX_VAULT_NOTES || depth > MAX_VAULT_SCAN_DEPTH {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(current)
        .map_err(|e| AppError::invalid_input(format!("Failed reading vault directory: {e}")))?
        .filter_map(|r| r.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for path in entries {
        if out.len() >= MAX_VAULT_NOTES {
            break;
        }
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name.to_string()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if meta.is_dir() {
            if should_skip_vault_dir(&name) || depth >= MAX_VAULT_SCAN_DEPTH {
                continue;
            }
            let canon_dir = match std::fs::canonicalize(&path) {
                Ok(c) if c.starts_with(vault_root) => c,
                _ => continue,
            };
            collect_vault_markdown_files(vault_root, &canon_dir, &rel, depth + 1, out)?;
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_OBSIDIAN_NOTE_BYTES {
            continue;
        }
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
        if !is_md {
            continue;
        }
        let canon = match std::fs::canonicalize(&path) {
            Ok(c) if c.starts_with(vault_root) => c,
            _ => continue,
        };
        let modified_at = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        out.push((rel, canon, meta.len(), modified_at));
    }
    Ok(())
}

pub fn obsidian_vault_list_notes(
    state: &AppState,
    vault_path: Option<String>,
    course_id: Option<String>,
) -> AppResult<Vec<ObsidianVaultNoteEntry>> {
    let (vault_root, bindings, active_material_ids) = {
        let conn = state.db_read()?;
        let vault_root = resolve_vault_root(&conn, vault_path.as_deref())?;
        let bindings = load_bindings(&conn)?;
        let mut active_ids = HashSet::new();
        let mut stmt = conn.prepare("SELECT id FROM material WHERE deleted_at IS NULL")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for r in rows {
            active_ids.insert(r?);
        }
        (vault_root, bindings, active_ids)
    };

    let scope_key = scope_key_for_course(course_id.as_deref());
    let mut discovered = Vec::new();
    collect_vault_markdown_files(&vault_root, &vault_root, "", 0, &mut discovered)?;

    let mut entries = Vec::with_capacity(discovered.len());
    for (rel_path, canon_path, size_bytes, modified_at) in discovered {
        let bkey = binding_key(&scope_key, &canon_path);
        let (synced_material_id, needs_update) = match bindings.get(&bkey) {
            Some(rec) if active_material_ids.contains(&rec.material_id) => {
                let current_sha = sha256_file_hex(&canon_path).ok();
                let changed = current_sha.as_deref() != Some(rec.last_sha256.as_str());
                (Some(rec.material_id.clone()), changed)
            }
            _ => (None, false),
        };
        let title = canon_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled")
            .to_string();
        entries.push(ObsidianVaultNoteEntry {
            relative_path: rel_path,
            title,
            size_bytes,
            modified_at,
            synced_material_id,
            needs_update,
        });
    }

    Ok(entries)
}

pub async fn obsidian_vault_sync_notes(
    state: &Arc<AppState>,
    req: ObsidianVaultSyncRequest,
) -> AppResult<ObsidianVaultSyncResult> {
    if req.relative_paths.is_empty() {
        return Err(AppError::invalid_input(
            "relativePaths must contain at least one note path",
        ));
    }
    if req.relative_paths.len() > MAX_SYNC_BATCH_PATHS {
        return Err(AppError::invalid_input(format!(
            "relativePaths count ({}) exceeds maximum batch size ({MAX_SYNC_BATCH_PATHS})",
            req.relative_paths.len()
        )));
    }

    let lease = state.begin_workspace_lease()?;
    let generation = lease.generation();

    let vault_root = {
        let conn = state.db_read()?;
        resolve_vault_root(&conn, req.vault_path.as_deref())?
    };

    let scope_key = scope_key_for_course(req.course_id.as_deref());
    let mut created_count = 0usize;
    let mut updated_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut items = Vec::new();
    let mut warnings = Vec::new();

    for raw_rel in &req.relative_paths {
        if lease.is_cancelled() {
            return Err(AppError::cancelled("Workspace restore in progress"));
        }
        let (norm_rel, canon_path) = match resolve_safe_note_path(&vault_root, raw_rel) {
            Ok(pair) => pair,
            Err(err) => {
                warnings.push(format!("{raw_rel}: {}", err.message));
                continue;
            }
        };

        let file_meta = match std::fs::symlink_metadata(&canon_path) {
            Ok(m) => m,
            Err(err) => {
                warnings.push(format!("{norm_rel}: failed to inspect note metadata ({err})"));
                continue;
            }
        };
        if file_meta.file_type().is_symlink() {
            warnings.push(format!("{norm_rel}: symbolic link is not allowed"));
            continue;
        }
        if file_meta.len() > MAX_OBSIDIAN_NOTE_BYTES {
            warnings.push(format!(
                "{norm_rel}: note size ({} bytes) exceeds maximum allowed ({MAX_OBSIDIAN_NOTE_BYTES} bytes / 16 MiB)",
                file_meta.len()
            ));
            continue;
        }

        let raw_text = match std::fs::read_to_string(&canon_path) {
            Ok(t) => t,
            Err(err) => {
                warnings.push(format!("{norm_rel}: failed to read UTF-8 note ({err})"));
                continue;
            }
        };
        let (fm_title, metadata) = parse_obsidian_note_metadata(&raw_text);
        let current_sha = sha256_file_hex(&canon_path)?;
        let bkey = binding_key(&scope_key, &canon_path);

        let existing_binding: Option<(ObsidianSyncBindingRecord, Option<Material>)> = {
            let conn = state.db_read()?;
            let bindings = load_bindings(&conn)?;
            if let Some(rec) = bindings.get(&bkey).cloned() {
                let mat = get_material(&conn, &rec.material_id).ok().map(|(m, _)| m);
                Some((rec, mat))
            } else {
                None
            }
        };

        let (material, action) = match existing_binding {
            Some((rec, Some(existing_mat))) if rec.last_sha256 == current_sha => {
                unchanged_count += 1;
                (existing_mat, "unchanged".to_string())
            }
            Some((_rec, Some(existing_mat))) => {
                let updated = replace_material_from_external_path(
                    state,
                    existing_mat.id.clone(),
                    canon_path.to_string_lossy().into_owned(),
                    fm_title.clone(),
                    req.enable_vision,
                    |_| {},
                )
                .await?;
                updated_count += 1;
                (updated, "updated".to_string())
            }
            _ => {
                let imported = import_material(
                    state,
                    canon_path.to_string_lossy().into_owned(),
                    req.course_id.clone(),
                    req.enable_vision,
                    |_| {},
                )
                .await?;
                created_count += 1;
                (imported, "created".to_string())
            }
        };

        {
            let conn = state.db_write_in_generation(generation)?;
            let mut bindings = load_bindings(&conn)?;
            bindings.insert(
                bkey,
                ObsidianSyncBindingRecord {
                    material_id: material.id.clone(),
                    last_sha256: current_sha,
                    source_rel_path: norm_rel.clone(),
                    metadata: metadata.clone(),
                    updated_at: now_millis(),
                },
            );
            save_bindings(&conn, &bindings)?;
        }

        items.push(ObsidianVaultSyncItem {
            material,
            source_rel_path: norm_rel,
            action,
            metadata,
        });
    }

    Ok(ObsidianVaultSyncResult {
        created_count,
        updated_count,
        unchanged_count,
        items,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tempfile::tempdir;

    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    use super::*;

    #[test]
    fn parses_obsidian_frontmatter_tags_aliases_and_wikilinks_ignoring_citations_and_code() {
        let md = r##"---
title: Spectral Theorem
tags:
  - linear-algebra
  - "#eigenvalues"
aliases:
  - Symmetric Diagonalization
---

# Spectral Theorem

Connects [[Eigenvalues|eigenvalue]] and [[Orthogonal Matrix#Properties]].
Ignore KnowStar citation [[cite:chk_123|p.4]] and fenced code:

```md
[[NotALink]]
```
"##;
        let (title, meta) = parse_obsidian_note_metadata(md);
        assert_eq!(title.as_deref(), Some("Spectral Theorem"));
        assert_eq!(meta.frontmatter_tags, vec!["linear-algebra", "eigenvalues"]);
        assert_eq!(meta.aliases, vec!["Symmetric Diagonalization"]);
        assert_eq!(meta.wikilinks, vec!["Eigenvalues", "Orthogonal Matrix"]);
    }

    #[test]
    fn vault_list_notes_skips_obsidian_hidden_dirs_and_flags_changed_synced_notes() {
        let dir = tempdir().unwrap();
        let vault = dir.path();
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::create_dir_all(vault.join("Courses")).unwrap();
        std::fs::write(vault.join(".obsidian").join("workspace.md"), "# hidden").unwrap();
        let note_path = vault.join("Courses").join("Linear.md");
        std::fs::write(&note_path, "# Linear Algebra\nHello").unwrap();

        let conn = open_memory().unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO course (id, title, is_implicit, created_at, updated_at) VALUES ('c1', 'Math', 0, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
             VALUES ('m1', 'c1', 'md', 'Linear', 'linear.md', 'oldsha', 1, 'ready', ?1, ?1)",
            [now],
        )
        .unwrap();

        let canon = std::fs::canonicalize(&note_path).unwrap();
        let initial_sha = sha256_file_hex(&canon).unwrap();
        let mut bindings = HashMap::new();
        bindings.insert(
            binding_key("course:c1", &canon),
            ObsidianSyncBindingRecord {
                material_id: "m1".to_string(),
                last_sha256: initial_sha,
                source_rel_path: "Courses/Linear.md".to_string(),
                metadata: ObsidianNoteMetadata::default(),
                updated_at: now,
            },
        );
        save_bindings(&conn, &bindings).unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let listed1 = obsidian_vault_list_notes(
            &state,
            Some(vault.to_string_lossy().into_owned()),
            Some("c1".to_string()),
        )
        .unwrap();
        assert_eq!(listed1.len(), 1);
        assert_eq!(listed1[0].relative_path, "Courses/Linear.md");
        assert_eq!(listed1[0].synced_material_id.as_deref(), Some("m1"));
        assert!(!listed1[0].needs_update);

        // Modify the note in vault -> needs_update flips to true
        std::fs::write(&note_path, "# Linear Algebra\nUpdated content").unwrap();
        let listed2 = obsidian_vault_list_notes(
            &state,
            Some(vault.to_string_lossy().into_owned()),
            Some("c1".to_string()),
        )
        .unwrap();
        assert!(listed2[0].needs_update);
    }

    #[tokio::test]
    async fn r2_02_bounds_scan_depth_skips_oversized_notes_caps_batch_and_rejects_symlinks() {
        let dir = tempdir().unwrap();
        let vault = dir.path().join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.md"), "# Secret").unwrap();

        // 1. Valid normal note
        std::fs::write(vault.join("ok.md"), "# Valid Note").unwrap();

        // 2. Oversized > 16 MiB note (sparse metadata length, zero memory bloat)
        let huge_path = vault.join("huge.md");
        let huge_file = std::fs::File::create(&huge_path).unwrap();
        huge_file.set_len(MAX_OBSIDIAN_NOTE_BYTES + 1).unwrap();
        drop(huge_file);

        // 3. Note nested at depth 33 (> MAX_VAULT_SCAN_DEPTH = 32)
        let mut deep_dir = vault.clone();
        let mut deep_rel_parts = Vec::new();
        for d in 1..=33 {
            let seg = format!("d{d}");
            deep_dir = deep_dir.join(&seg);
            deep_rel_parts.push(seg);
        }
        std::fs::create_dir_all(&deep_dir).unwrap();
        std::fs::write(deep_dir.join("too_deep.md"), "# Too Deep").unwrap();
        deep_rel_parts.push("too_deep.md".to_string());
        let deep_rel = deep_rel_parts.join("/");

        // 4. Symlink / junction escape attempt
        #[cfg(windows)]
        let had_link = {
            let link_dir = vault.join("linked_dir");
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_dir)
                .arg(&outside)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        #[cfg(unix)]
        let had_link = {
            std::os::unix::fs::symlink(outside.join("secret.md"), vault.join("sym.md")).unwrap();
            std::os::unix::fs::symlink(&outside, vault.join("linked_dir")).unwrap();
            true
        };

        let canon_vault = std::fs::canonicalize(&vault).unwrap();
        assert!(resolve_safe_note_path(&canon_vault, &deep_rel).is_err());
        if had_link {
            #[cfg(unix)]
            assert!(resolve_safe_note_path(&canon_vault, "sym.md").is_err());
            assert!(resolve_safe_note_path(&canon_vault, "linked_dir/secret.md").is_err());
        }

        let conn = open_memory().unwrap();
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        });

        let listed = obsidian_vault_list_notes(
            &state,
            Some(vault.to_string_lossy().into_owned()),
            None,
        )
        .unwrap();
        // Only `ok.md` should be listed; `huge.md`, `too_deep.md`, and symlink/junction notes are skipped
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].relative_path, "ok.md");

        // Batch > MAX_SYNC_BATCH_PATHS (500) rejected immediately
        let over_batch = obsidian_vault_sync_notes(
            &state,
            ObsidianVaultSyncRequest {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                relative_paths: (0..=MAX_SYNC_BATCH_PATHS)
                    .map(|i| format!("n{i}.md"))
                    .collect(),
                course_id: None,
                enable_vision: Some(false),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(over_batch.code, "invalid_input");

        // Syncing `huge.md` skips cleanly with warning without reading 16+ MiB into memory
        let sync_res = obsidian_vault_sync_notes(
            &state,
            ObsidianVaultSyncRequest {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                relative_paths: vec!["huge.md".to_string(), deep_rel],
                course_id: None,
                enable_vision: Some(false),
            },
        )
        .await
        .unwrap();
        assert_eq!(sync_res.created_count, 0);
        assert_eq!(sync_res.warnings.len(), 2);
        assert!(sync_res.warnings[0].contains("16 MiB"));

        #[cfg(windows)]
        if had_link {
            let _ = std::fs::remove_dir(vault.join("linked_dir"));
        }
    }
}
