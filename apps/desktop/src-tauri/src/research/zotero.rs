use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::parse_bibliography;
use crate::research::download::{ingest_local_pdf_into_library, verify_pdf_magic_bytes};
use crate::research::library::{
    create_or_dedup_paper, extract_arxiv_id_from_url, normalize_doi, research_project_get,
};
use crate::research::types::{
    BatchPaperImportResult, BibImportInput, PaperCreateInput, PaperView, ZoteroScanInput,
};
use crate::state::AppState;

fn is_unc_or_device_or_drive_relative(raw: &str) -> bool {
    let s = raw.trim();
    if s.starts_with(r"\\") || s.starts_with("//") {
        return true;
    }
    let bytes = s.as_bytes();
    // Windows drive-relative like `C:foo.pdf` (colon not followed by `/` or `\`)
    if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes.get(2).is_none_or(|b| *b != b'\\' && *b != b'/')
    {
        return true;
    }
    false
}

pub fn resolve_safe_bib_attachment(
    raw_path: &str,
    base_dir: Option<&str>,
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Empty attachment path".to_string());
    }
    if is_unc_or_device_or_drive_relative(trimmed) {
        return Err(format!(
            "Blocked unsafe UNC, device, or drive-relative attachment path: {trimmed}"
        ));
    }

    let base_raw = base_dir
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!("Rejected attachment path '{trimmed}' without baseDir")
        })?;
    let canon_base = std::fs::canonicalize(base_raw)
        .map_err(|e| format!("Invalid baseDir '{base_raw}': {e}"))?;

    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canon_base.join(candidate)
    };
    let canon_joined = std::fs::canonicalize(&joined)
        .map_err(|e| format!("Attachment file not found ({}): {e}", joined.display()))?;
    if !canon_joined.starts_with(&canon_base) {
        return Err(format!(
            "Blocked attachment path escaping baseDir: {trimmed}"
        ));
    }
    let resolved = canon_joined;

    let is_pdf_ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !is_pdf_ext {
        return Err(format!(
            "Skipped non-PDF attachment: {}",
            resolved.display()
        ));
    }
    if let Err(err) = verify_pdf_magic_bytes(&resolved) {
        return Err(format!(
            "Skipped attachment failing %PDF- check ({}): {}",
            resolved.display(),
            err.message
        ));
    }
    Ok(resolved)
}

pub async fn research_paper_import_bib(
    state: &Arc<AppState>,
    input: BibImportInput,
) -> AppResult<BatchPaperImportResult> {
    if let Some(pid) = input
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let _ = research_project_get(&conn, pid)?;
    }

    let entries = parse_bibliography(&input.content, input.format_hint.as_deref())?;
    let import_pdfs = input.import_attached_pdfs.unwrap_or(false);

    let mut imported_count = 0usize;
    let mut deduplicated_count = 0usize;
    let mut pdf_imported_count = 0usize;
    let mut skipped_count = 0usize;
    let mut papers: Vec<PaperView> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for entry in entries {
        let attached = entry.attached_files.clone();
        let create_res = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            create_or_dedup_paper(&conn, entry.into_create_input(input.project_id.clone()))
        };
        let (mut paper, dedup) = match create_res {
            Ok(v) => v,
            Err(err) => {
                skipped_count += 1;
                warnings.push(format!("Skipped bibliography entry: {}", err.message));
                continue;
            }
        };
        if dedup {
            deduplicated_count += 1;
        } else {
            imported_count += 1;
        }

        if import_pdfs && paper.material_id.is_none() && !attached.is_empty() {
            for raw_att in attached {
                match resolve_safe_bib_attachment(&raw_att, input.base_dir.as_deref()) {
                    Ok(pdf_path) => {
                        match ingest_local_pdf_into_library(
                            state,
                            &pdf_path,
                            &paper.id,
                            None,
                            |_| {},
                        )
                        .await
                        {
                            Ok(updated) => {
                                paper = updated;
                                pdf_imported_count += 1;
                                break;
                            }
                            Err(err) => {
                                warnings.push(format!(
                                    "PDF ingestion failed for '{}': {}",
                                    paper.title, err.message
                                ));
                            }
                        }
                    }
                    Err(warn) => warnings.push(warn),
                }
            }
        }
        papers.push(paper);
    }

    Ok(BatchPaperImportResult {
        imported_count,
        deduplicated_count,
        pdf_imported_count,
        skipped_count,
        papers,
        warnings,
    })
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

fn resolve_zotero_attachment_path(
    zotero_dir: &Path,
    canon_storage: Option<&Path>,
    att_key: &str,
    raw_path: &str,
) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Empty Zotero attachment path".to_string());
    }
    let canon_base = std::fs::canonicalize(zotero_dir)
        .map_err(|e| format!("Invalid zoteroDir: {e}"))?;
    let resolved = if let Some(rest) = trimmed.strip_prefix("storage:") {
        let storage_root = canon_storage
            .ok_or_else(|| "Zotero storage/ directory does not exist".to_string())?;
        if !storage_root.starts_with(&canon_base) {
            return Err("Blocked Zotero storage symlink escaping zoteroDir".to_string());
        }
        let candidate = if let Some((explicit_key, file_part)) = rest.split_once(':') {
            storage_root.join(explicit_key).join(file_part)
        } else {
            storage_root.join(att_key).join(rest)
        };
        let canon = std::fs::canonicalize(&candidate)
            .map_err(|e| format!("Zotero attachment not accessible ({}): {e}", candidate.display()))?;
        if !canon.starts_with(storage_root) || !canon.starts_with(&canon_base) {
            return Err(format!("Blocked Zotero storage path traversal: {trimmed}"));
        }
        canon
    } else {
        if is_unc_or_device_or_drive_relative(trimmed) {
            return Err(format!("Blocked unsafe Zotero linked path: {trimmed}"));
        }
        let p = Path::new(trimmed);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            canon_base.join(p)
        };
        let canon = std::fs::canonicalize(&joined)
            .map_err(|e| format!("Zotero linked file missing ({}): {e}", joined.display()))?;
        if !canon.starts_with(&canon_base) {
            return Err(format!(
                "Blocked Zotero attachment path escaping zoteroDir: {trimmed}"
            ));
        }
        canon
    };

    let is_pdf = resolved
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if !is_pdf {
        return Err(format!("Skipped non-PDF Zotero attachment: {}", resolved.display()));
    }
    if let Err(err) = verify_pdf_magic_bytes(&resolved) {
        return Err(format!(
            "Skipped Zotero attachment failing %PDF- check ({}): {}",
            resolved.display(),
            err.message
        ));
    }
    Ok(resolved)
}

#[derive(Debug)]
struct ZoteroExtractedItem {
    title: String,
    authors: Vec<String>,
    abstract_text: Option<String>,
    year: Option<i32>,
    venue: Option<String>,
    doi: Option<String>,
    url: Option<String>,
    pdf_paths: Vec<PathBuf>,
    warnings: Vec<String>,
}

fn try_online_sqlite_backup(src_sqlite: &Path, dst_sqlite: &Path) -> Result<(), String> {
    use std::time::Duration;

    let src_conn = Connection::open_with_flags(
        src_sqlite,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open source read-only failed: {e}"))?;
    let _ = src_conn.busy_timeout(Duration::from_millis(250));
    let dst_conn = Connection::open(dst_sqlite)
        .map_err(|e| format!("open snapshot destination failed: {e}"))?;

    let backup_res: Result<(), String> = unsafe {
        let dst_db = dst_conn.handle();
        let src_db = src_conn.handle();
        let backup = rusqlite::ffi::sqlite3_backup_init(
            dst_db,
            c"main".as_ptr(),
            src_db,
            c"main".as_ptr(),
        );
        if backup.is_null() {
            Err("sqlite3_backup_init returned null".to_string())
        } else {
            let mut step_err = None;
            let mut busy_retries = 0u32;
            loop {
                let rc = rusqlite::ffi::sqlite3_backup_step(backup, 256);
                if rc == rusqlite::ffi::SQLITE_DONE {
                    break;
                } else if rc == rusqlite::ffi::SQLITE_OK {
                    continue;
                } else if rc == rusqlite::ffi::SQLITE_BUSY || rc == rusqlite::ffi::SQLITE_LOCKED {
                    busy_retries += 1;
                    if busy_retries > 10 {
                        step_err = Some(format!("sqlite3_backup_step busy/locked (rc={rc})"));
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                } else {
                    step_err = Some(format!("sqlite3_backup_step failed (rc={rc})"));
                    break;
                }
            }
            let finish_rc = rusqlite::ffi::sqlite3_backup_finish(backup);
            if let Some(err) = step_err {
                Err(err)
            } else if finish_rc != rusqlite::ffi::SQLITE_OK {
                Err(format!("sqlite3_backup_finish failed (rc={finish_rc})"))
            } else {
                Ok(())
            }
        }
    };
    drop(dst_conn);
    drop(src_conn);
    backup_res
}

fn read_zotero_snapshot(
    zotero_dir: &Path,
    collection_name: Option<&str>,
    resolve_attachments: bool,
) -> AppResult<Vec<ZoteroExtractedItem>> {
    let src_sqlite = zotero_dir.join("zotero.sqlite");
    if !src_sqlite.is_file() {
        return Err(AppError::zotero_import_failed(format!(
            "zotero.sqlite not found in {}",
            zotero_dir.display()
        )));
    }

    let tmp_dir = tempfile::tempdir().map_err(|e| {
        AppError::zotero_import_failed(format!("Failed creating snapshot temp dir: {e}"))
    })?;
    let dst_sqlite = tmp_dir.path().join("zotero.sqlite");
    if try_online_sqlite_backup(&src_sqlite, &dst_sqlite).is_err() {
        let _ = std::fs::remove_file(&dst_sqlite);
        for suffix in ["zotero.sqlite-wal", "zotero.sqlite-shm", "zotero.sqlite-journal"] {
            let _ = std::fs::remove_file(tmp_dir.path().join(suffix));
        }
        std::fs::copy(&src_sqlite, &dst_sqlite).map_err(|e| {
            AppError::zotero_import_failed(format!("Failed copying zotero.sqlite snapshot: {e}"))
        })?;
        for side in ["zotero.sqlite-wal", "zotero.sqlite-shm"] {
            let src_side = zotero_dir.join(side);
            if src_side.is_file() {
                let _ = std::fs::copy(&src_side, tmp_dir.path().join(side));
            }
        }
    }

    let zconn = Connection::open_with_flags(&dst_sqlite, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| AppError::zotero_import_failed(format!("Failed opening Zotero DB: {e}")))?;

    let has_deleted_items = table_exists(&zconn, "deletedItems");
    let has_item_types = table_exists(&zconn, "itemTypes");
    let has_collections = table_exists(&zconn, "collections") && table_exists(&zconn, "collectionItems");
    let has_deleted_cols = table_exists(&zconn, "deletedCollections");

    let mut allowed_item_ids: Option<HashSet<i64>> = None;
    if let Some(col_name) = collection_name.map(str::trim).filter(|s| !s.is_empty()) {
        if !has_collections {
            return Err(AppError::zotero_import_failed(
                "Zotero database does not contain collections table",
            ));
        }
        let sql = if has_deleted_cols {
            "SELECT DISTINCT ci.itemID
             FROM collectionItems ci
             JOIN collections c ON c.collectionID = ci.collectionID
             LEFT JOIN deletedCollections dc ON dc.collectionID = c.collectionID
             WHERE lower(trim(c.collectionName)) = lower(?1) AND dc.collectionID IS NULL"
        } else {
            "SELECT DISTINCT ci.itemID
             FROM collectionItems ci
             JOIN collections c ON c.collectionID = ci.collectionID
             WHERE lower(trim(c.collectionName)) = lower(?1)"
        };
        let mut stmt = zconn.prepare(sql)?;
        let rows = stmt.query_map([col_name], |r| r.get::<_, i64>(0))?;
        let mut set = HashSet::new();
        for r in rows {
            set.insert(r?);
        }
        allowed_item_ids = Some(set);
    }

    let mut items_sql = String::from("SELECT i.itemID, i.key");
    if has_item_types {
        items_sql.push_str(", it.typeName FROM items i LEFT JOIN itemTypes it ON it.itemTypeID = i.itemTypeID");
    } else {
        items_sql.push_str(", '' AS typeName FROM items i");
    }
    if has_deleted_items {
        items_sql.push_str(" LEFT JOIN deletedItems d ON d.itemID = i.itemID WHERE d.itemID IS NULL");
    }

    let mut stmt = zconn.prepare(&items_sql)?;
    let raw_items: Vec<(i64, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    let storage_dir = zotero_dir.join("storage");
    let canon_storage = if storage_dir.is_dir() {
        std::fs::canonicalize(&storage_dir).ok()
    } else {
        None
    };

    let mut fields_stmt = zconn.prepare(
        "SELECT f.fieldName, idv.value
         FROM itemData id
         JOIN fields f ON f.fieldID = id.fieldID
         JOIN itemDataValues idv ON idv.valueID = id.valueID
         WHERE id.itemID = ?1",
    )?;
    let mut creators_stmt = zconn.prepare(
        "SELECT c.firstName, c.lastName
         FROM itemCreators ic
         JOIN creators c ON c.creatorID = ic.creatorID
         WHERE ic.itemID = ?1
         ORDER BY ic.orderIndex ASC",
    )?;
    let has_attachments = resolve_attachments && table_exists(&zconn, "itemAttachments");
    let mut att_stmt = if has_attachments {
        let att_sql = if has_deleted_items {
            "SELECT ai.key, ia.path, ia.contentType
             FROM itemAttachments ia
             JOIN items ai ON ai.itemID = ia.itemID
             LEFT JOIN deletedItems d ON d.itemID = ai.itemID
             WHERE ia.parentItemID = ?1 AND d.itemID IS NULL
             ORDER BY ia.itemID ASC"
        } else {
            "SELECT ai.key, ia.path, ia.contentType
             FROM itemAttachments ia
             JOIN items ai ON ai.itemID = ia.itemID
             WHERE ia.parentItemID = ?1
             ORDER BY ia.itemID ASC"
        };
        Some(zconn.prepare(att_sql)?)
    } else {
        None
    };

    let mut extracted = Vec::new();
    for (item_id, _item_key, type_name) in raw_items {
        if matches!(
            type_name.as_str(),
            "attachment" | "note" | "annotation"
        ) {
            continue;
        }
        if let Some(ref allowed) = allowed_item_ids
            && !allowed.contains(&item_id)
        {
            continue;
        }

        let mut field_map: HashMap<String, String> = HashMap::new();
        let frows = fields_stmt.query_map([item_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for fr in frows {
            let (k, v) = fr?;
            if !v.trim().is_empty() {
                field_map.insert(k, v);
            }
        }

        let Some(title) = field_map.get("title").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
            continue;
        };

        let mut authors = Vec::new();
        let crows = creators_stmt.query_map([item_id], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            ))
        })?;
        for cr in crows {
            let (first, last) = cr?;
            let full = match (first.trim(), last.trim()) {
                ("", "") => continue,
                ("", l) => l.to_string(),
                (f, "") => f.to_string(),
                (f, l) => format!("{f} {l}"),
            };
            authors.push(full);
        }

        let year = field_map.get("date").and_then(|d| {
            let mut digits = String::new();
            for ch in d.chars() {
                if ch.is_ascii_digit() {
                    digits.push(ch);
                    if digits.len() == 4 {
                        if let Ok(y) = digits.parse::<i32>()
                            && (1400..=2100).contains(&y)
                        {
                            return Some(y);
                        }
                        digits.clear();
                    }
                } else {
                    digits.clear();
                }
            }
            None
        });
        let venue = field_map
            .get("publicationTitle")
            .or_else(|| field_map.get("proceedingsTitle"))
            .or_else(|| field_map.get("bookTitle"))
            .or_else(|| field_map.get("university"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let doi = normalize_doi(field_map.get("DOI").map(String::as_str));
        let url = field_map
            .get("url")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let abstract_text = field_map
            .get("abstractNote")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut pdf_paths = Vec::new();
        let mut item_warnings = Vec::new();
        if let Some(ref mut att_stmt) = att_stmt {
            let att_rows = att_stmt.query_map([item_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?;
            for ar in att_rows {
                let (att_key, path_opt, ct_opt) = ar?;
                let Some(raw_path) = path_opt else { continue };
                let is_pdf_ct = ct_opt
                    .as_deref()
                    .is_some_and(|ct| ct.eq_ignore_ascii_case("application/pdf"));
                if !is_pdf_ct && !raw_path.to_ascii_lowercase().ends_with(".pdf") {
                    continue;
                }
                match resolve_zotero_attachment_path(
                    zotero_dir,
                    canon_storage.as_deref(),
                    &att_key,
                    &raw_path,
                ) {
                    Ok(p) => pdf_paths.push(p),
                    Err(w) => item_warnings.push(w),
                }
            }
        }

        extracted.push(ZoteroExtractedItem {
            title,
            authors,
            abstract_text,
            year,
            venue,
            doi,
            url,
            pdf_paths,
            warnings: item_warnings,
        });
    }

    Ok(extracted)
}

pub async fn research_zotero_scan_import(
    state: &Arc<AppState>,
    input: ZoteroScanInput,
) -> AppResult<BatchPaperImportResult> {
    let zotero_dir = PathBuf::from(input.zotero_dir.trim());
    if input.zotero_dir.trim().is_empty() || !zotero_dir.is_dir() {
        return Err(AppError::zotero_import_failed(format!(
            "Zotero data directory does not exist: {}",
            input.zotero_dir
        )));
    }
    if let Some(pid) = input
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let _ = research_project_get(&conn, pid)?;
    }

    let import_pdfs = input.import_pdfs.unwrap_or(false);
    let z_dir_clone = zotero_dir.clone();
    let col_clone = input.collection_name.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        read_zotero_snapshot(&z_dir_clone, col_clone.as_deref(), import_pdfs)
    })
    .await
    .map_err(|e| AppError::zotero_import_failed(format!("Snapshot read task failed: {e}")))??;

    let mut imported_count = 0usize;
    let mut deduplicated_count = 0usize;
    let mut pdf_imported_count = 0usize;
    let mut skipped_count = 0usize;
    let mut papers = Vec::new();
    let mut warnings = Vec::new();

    for item in extracted {
        warnings.extend(item.warnings);
        let arxiv_id = extract_arxiv_id_from_url(item.url.as_deref());
        let create_res = {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            create_or_dedup_paper(
                &conn,
                PaperCreateInput {
                    project_id: input.project_id.clone(),
                    role: None,
                    title: item.title,
                    authors: Some(item.authors),
                    abstract_text: item.abstract_text,
                    year: item.year,
                    venue: item.venue,
                    doi: item.doi,
                    arxiv_id,
                    openalex_id: None,
                    s2_id: None,
                    url: item.url,
                    pdf_url: None,
                    is_open_access: Some(false),
                    citation_count: Some(0),
                    reference_count: Some(0),
                    bibtex_raw: None,
                    tags: None,
                    source_provider: Some("zotero".to_string()),
                },
            )
        };
        let (mut paper, dedup) = match create_res {
            Ok(v) => v,
            Err(err) => {
                skipped_count += 1;
                warnings.push(format!("Skipped Zotero item: {}", err.message));
                continue;
            }
        };
        if dedup {
            deduplicated_count += 1;
        } else {
            imported_count += 1;
        }

        if import_pdfs && paper.material_id.is_none() && !item.pdf_paths.is_empty() {
            for pdf_path in item.pdf_paths {
                match ingest_local_pdf_into_library(state, &pdf_path, &paper.id, None, |_| {}).await {
                    Ok(updated) => {
                        paper = updated;
                        pdf_imported_count += 1;
                        break;
                    }
                    Err(err) => {
                        warnings.push(format!(
                            "Zotero PDF import failed for '{}': {}",
                            paper.title, err.message
                        ));
                    }
                }
            }
        }
        papers.push(paper);
    }

    Ok(BatchPaperImportResult {
        imported_count,
        deduplicated_count,
        pdf_imported_count,
        skipped_count,
        papers,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use std::sync::Mutex;
    use tempfile::tempdir;

    #[test]
    fn safe_bib_attachment_rejects_unc_relative_without_basedir_traversal_and_non_pdf() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let outside_pdf = outside.path().join("evil.pdf");
        std::fs::write(&outside_pdf, b"%PDF-1.4\n").unwrap();

        let good_pdf = dir.path().join("good.pdf");
        std::fs::write(&good_pdf, b"%PDF-1.4\n%%EOF\n").unwrap();

        let fake_pdf = dir.path().join("fake.pdf");
        std::fs::write(&fake_pdf, b"not a pdf").unwrap();

        assert!(resolve_safe_bib_attachment(r"\\server\share\a.pdf", None).is_err());
        assert!(resolve_safe_bib_attachment("//server/share/a.pdf", None).is_err());
        assert!(resolve_safe_bib_attachment("C:foo.pdf", None).is_err());
        assert!(resolve_safe_bib_attachment("good.pdf", None).is_err());
        assert!(
            resolve_safe_bib_attachment("../outside/evil.pdf", Some(&dir.path().to_string_lossy()))
                .is_err()
        );
        assert!(
            resolve_safe_bib_attachment("fake.pdf", Some(&dir.path().to_string_lossy())).is_err()
        );
        // Out-of-tree absolute path MUST be rejected even when baseDir is provided or omitted
        assert!(
            resolve_safe_bib_attachment(&outside_pdf.to_string_lossy(), None).is_err(),
            "absolute attachment path without baseDir must be rejected"
        );
        assert!(
            resolve_safe_bib_attachment(
                &outside_pdf.to_string_lossy(),
                Some(&dir.path().to_string_lossy())
            )
            .is_err(),
            "absolute attachment path outside baseDir must be rejected"
        );
        // In-tree absolute path within baseDir is allowed
        assert!(
            resolve_safe_bib_attachment(
                &good_pdf.to_string_lossy(),
                Some(&dir.path().to_string_lossy())
            )
            .is_ok()
        );
        // Zotero linked absolute path outside zotero_dir must also be rejected
        assert!(
            resolve_zotero_attachment_path(
                dir.path(),
                None,
                "ATT1",
                &outside_pdf.to_string_lossy()
            )
            .is_err()
        );
        let ok = resolve_safe_bib_attachment("good.pdf", Some(&dir.path().to_string_lossy())).unwrap();
        assert!(ok.ends_with("good.pdf"));
    }

    #[tokio::test]
    async fn zotero_snapshot_scan_imports_items_and_filters_by_collection() {
        let zdir = tempdir().unwrap();
        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
                 CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE collections (collectionID INTEGER PRIMARY KEY, collectionName TEXT);
                 CREATE TABLE collectionItems (collectionID INTEGER, itemID INTEGER);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment');
                 INSERT INTO items VALUES (10, 1, 'KEY10'), (11, 2, 'ATT11'), (12, 1, 'KEY12');
                 INSERT INTO fields VALUES (1, 'title'), (2, 'date'), (3, 'DOI'), (4, 'publicationTitle');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Attention Is All You Need'),
                    (2, '2017'),
                    (3, '10.5555/3295222.3295349'),
                    (4, 'NeurIPS'),
                    (5, 'Other Unselected Paper');
                 INSERT INTO itemData VALUES
                    (10, 1, 1), (10, 2, 2), (10, 3, 3), (10, 4, 4),
                    (12, 1, 5);
                 INSERT INTO creators VALUES (1, 'Ashish', 'Vaswani');
                 INSERT INTO itemCreators VALUES (10, 1, 0);
                 INSERT INTO collections VALUES (1, 'Transformers');
                 INSERT INTO collectionItems VALUES (1, 10);
                ",
            )
            .unwrap();
        }

        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(None, Some(data_dir.path().to_path_buf()))),
            data_dir: data_dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let res = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(false),
                collection_name: Some("Transformers".to_string()),
            },
        )
        .await
        .unwrap();

        assert_eq!(res.imported_count, 1);
        assert_eq!(res.papers.len(), 1);
        assert_eq!(res.papers[0].title, "Attention Is All You Need");
        assert_eq!(res.papers[0].authors, vec!["Ashish Vaswani"]);
    }

    fn seed_zotero_pdf_cache(conn: &Connection, pdf_bytes: &[u8], title: &str) {
        use crate::db::now_millis;
        use crate::rag::chunker::{ChunkRow, SectionRow};
        use sha2::{Digest, Sha256};
        use std::fmt::Write as _;
        use uuid::Uuid;

        let mut hasher = Sha256::new();
        hasher.update(pdf_bytes);
        let digest = hasher.finalize();
        let mut sha = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut sha, "{b:02x}");
        }
        let sec_id = Uuid::now_v7().to_string();
        let chunk_id = Uuid::now_v7().to_string();
        let sections = vec![SectionRow {
            id: sec_id.clone(),
            material_id: String::new(),
            parent_id: None,
            ord: 0,
            level: 1,
            title: title.to_string(),
            page_start: 1,
            page_end: 1,
        }];
        let chunks = vec![ChunkRow {
            id: chunk_id,
            section_id: sec_id,
            material_id: String::new(),
            ord: 0,
            page_start: 1,
            page_end: 1,
            bbox_json: None,
            text: format!("Cached Zotero PDF text for {title}"),
            token_count: 16,
        }];
        let mut emb_blob = Vec::with_capacity(1024 * 4);
        for i in 0..1024 {
            let val: f32 = if i == 0 { 1.0 } else { 0.0 };
            emb_blob.extend_from_slice(&val.to_le_bytes());
        }
        let now = now_millis();
        conn.execute(
            "INSERT INTO material_cache (
                sha256, kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
                text_content, sections_json, chunks_json, embeddings_blob, slides_json, created_at, updated_at
             ) VALUES (?1, 'pdf', 1, 'en', 0, NULL, '[]', ?2, ?3, ?4, ?5, '[]', ?6, ?6)
             ON CONFLICT(sha256) DO UPDATE SET updated_at = excluded.updated_at",
            rusqlite::params![
                sha,
                format!("Cached Zotero PDF text for {title}"),
                serde_json::to_string(&sections).unwrap(),
                serde_json::to_string(&chunks).unwrap(),
                emb_blob,
                now
            ],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn zotero_snapshot_excludes_soft_deleted_attachments_and_preserves_non_oa() {
        let zdir = tempdir().unwrap();
        let trashed_pdf = zdir.path().join("storage").join("ATT_TRASH").join("trashed.pdf");
        let live_pdf = zdir.path().join("storage").join("ATT_LIVE").join("live.pdf");
        let only_trashed_pdf = zdir
            .path()
            .join("storage")
            .join("ATT_ONLY_TRASH")
            .join("only_trashed.pdf");
        let trashed_parent_pdf = zdir
            .path()
            .join("storage")
            .join("ATT_DEAD_PARENT")
            .join("dead_parent.pdf");

        for p in [&trashed_pdf, &live_pdf, &only_trashed_pdf, &trashed_parent_pdf] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        }
        let live_bytes = b"%PDF-1.4\n%Live Zotero PDF\n%%EOF\n";
        std::fs::write(&trashed_pdf, b"%PDF-1.4\n%Trashed Zotero PDF\n%%EOF\n").unwrap();
        std::fs::write(&live_pdf, live_bytes).unwrap();
        std::fs::write(&only_trashed_pdf, b"%PDF-1.4\n%Only Trashed PDF\n%%EOF\n").unwrap();
        std::fs::write(&trashed_parent_pdf, b"%PDF-1.4\n%Dead Parent PDF\n%%EOF\n").unwrap();

        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
                 CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment');
                 INSERT INTO items VALUES
                    (10, 1, 'PARENT_MIXED'),
                    (11, 2, 'ATT_TRASH'),
                    (12, 2, 'ATT_MISSING_TRASH'),
                    (13, 2, 'ATT_LIVE'),
                    (20, 1, 'PARENT_ONLY_TRASH'),
                    (21, 2, 'ATT_ONLY_TRASH'),
                    (30, 1, 'PARENT_DELETED'),
                    (31, 2, 'ATT_DEAD_PARENT');
                 INSERT INTO deletedItems VALUES (11), (12), (21), (30);
                 INSERT INTO fields VALUES (1, 'title');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Paper With Trashed And Live PDF'),
                    (2, 'Paper With Only Trashed PDF'),
                    (3, 'Deleted Parent Paper');
                 INSERT INTO itemData VALUES (10, 1, 1), (20, 1, 2), (30, 1, 3);
                 INSERT INTO itemAttachments VALUES
                    (11, 10, 'application/pdf', 'storage:trashed.pdf'),
                    (12, 10, 'application/pdf', 'storage:missing_trashed.pdf'),
                    (13, 10, 'application/pdf', 'storage:live.pdf'),
                    (21, 20, 'application/pdf', 'storage:only_trashed.pdf'),
                    (31, 30, 'application/pdf', 'storage:dead_parent.pdf');",
            )
            .unwrap();
        }

        let extracted = read_zotero_snapshot(zdir.path(), None, true).unwrap();
        assert_eq!(extracted.len(), 2);

        let mixed = extracted
            .iter()
            .find(|i| i.title == "Paper With Trashed And Live PDF")
            .unwrap();
        assert_eq!(mixed.pdf_paths.len(), 1);
        assert!(mixed.pdf_paths[0].ends_with("live.pdf"));
        assert!(
            mixed.warnings.is_empty(),
            "trashed missing attachments must not emit warnings: {:?}",
            mixed.warnings
        );

        let only_trashed = extracted
            .iter()
            .find(|i| i.title == "Paper With Only Trashed PDF")
            .unwrap();
        assert!(
            only_trashed.pdf_paths.is_empty(),
            "trashed attachment must not be returned"
        );
        assert!(only_trashed.warnings.is_empty());

        // Full scan import: ingests only the live PDF and keeps is_open_access = false
        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_zotero_pdf_cache(&conn, live_bytes, "Live Zotero PDF");
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(data_dir.path().to_path_buf()),
            )),
            data_dir: data_dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let res = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(true),
                collection_name: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(res.imported_count, 2);
        assert_eq!(res.pdf_imported_count, 1);
        assert!(res.warnings.is_empty(), "unexpected warnings: {:?}", res.warnings);

        let imported_mixed = res
            .papers
            .iter()
            .find(|p| p.title == "Paper With Trashed And Live PDF")
            .unwrap();
        assert!(imported_mixed.material_id.is_some());
        assert!(
            !imported_mixed.is_open_access,
            "Zotero local PDF import must not mark paper as open access"
        );

        let imported_only_trashed = res
            .papers
            .iter()
            .find(|p| p.title == "Paper With Only Trashed PDF")
            .unwrap();
        assert!(imported_only_trashed.material_id.is_none());
        assert!(!imported_only_trashed.is_open_access);
    }

    #[test]
    fn zotero_snapshot_reads_attachments_when_deleted_items_table_absent() {
        let zdir = tempdir().unwrap();
        let live_pdf = zdir.path().join("storage").join("ATT1").join("minimal.pdf");
        std::fs::create_dir_all(live_pdf.parent().unwrap()).unwrap();
        std::fs::write(&live_pdf, b"%PDF-1.4\n%Minimal Zotero PDF\n%%EOF\n").unwrap();

        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

                 INSERT INTO items VALUES (1, 1, 'P1'), (2, 2, 'ATT1');
                 INSERT INTO fields VALUES (1, 'title');
                 INSERT INTO itemDataValues VALUES (1, 'Minimal Schema Paper');
                 INSERT INTO itemData VALUES (1, 1, 1);
                 INSERT INTO itemAttachments VALUES (2, 1, 'application/pdf', 'storage:minimal.pdf');",
            )
            .unwrap();
        }

        let extracted = read_zotero_snapshot(zdir.path(), None, true).unwrap();
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].pdf_paths.len(), 1);
        assert!(extracted[0].pdf_paths[0].ends_with("minimal.pdf"));
    }

    #[tokio::test]
    async fn bib_import_with_attached_local_pdf_preserves_non_oa() {
        let dir = tempdir().unwrap();
        let pdf_path = dir.path().join("paywalled_bib.pdf");
        let pdf_bytes = b"%PDF-1.4\n%Paywalled Bib PDF\n%%EOF\n";
        std::fs::write(&pdf_path, pdf_bytes).unwrap();

        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_zotero_pdf_cache(&conn, pdf_bytes, "Paywalled Bib Paper");
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(data_dir.path().to_path_buf()),
            )),
            data_dir: data_dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let res = research_paper_import_bib(
            &state,
            BibImportInput {
                content: "@article{pay2025, title={Paywalled IEEE Paper}, year={2025}, file={:paywalled_bib.pdf:PDF}}".to_string(),
                format_hint: Some("bibtex".to_string()),
                project_id: None,
                import_attached_pdfs: Some(true),
                base_dir: Some(dir.path().to_string_lossy().to_string()),
            },
        )
        .await
        .unwrap();

        assert_eq!(res.imported_count, 1);
        assert_eq!(res.pdf_imported_count, 1);
        assert!(res.papers[0].material_id.is_some());
        assert!(
            !res.papers[0].is_open_access,
            "BibTeX local attached PDF must not mark paywalled paper as open access"
        );
    }

    #[tokio::test]
    async fn zotero_scan_preserves_existing_oa_on_dedup_and_guards_non_arxiv_urls() {
        use crate::research::library::research_paper_create;

        let zdir = tempdir().unwrap();
        let oa_dedup_pdf = zdir.path().join("storage").join("ATT_OA").join("oa_local.pdf");
        std::fs::create_dir_all(oa_dedup_pdf.parent().unwrap()).unwrap();
        let oa_bytes = b"%PDF-1.4\n%OA dedup local PDF\n%%EOF\n";
        std::fs::write(&oa_dedup_pdf, oa_bytes).unwrap();

        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
                 CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment');
                 INSERT INTO items VALUES
                    (10, 1, 'P_OA'),
                    (11, 2, 'ATT_OA'),
                    (20, 1, 'P_CONF_1'),
                    (30, 1, 'P_CONF_2'),
                    (40, 1, 'P_ARXIV');
                 INSERT INTO fields VALUES (1, 'title'), (2, 'DOI'), (3, 'url');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Existing Open Access Paper'),
                    (2, '10.1000/existing-oa'),
                    (3, 'Paywalled Paper One'),
                    (4, 'Paywalled Paper Two'),
                    (5, 'https://proceedings.neurips.cc/paper/2024'),
                    (6, 'ArXiv Preprint Paper'),
                    (7, 'https://arxiv.org/abs/1706.03762v7');
                 INSERT INTO itemData VALUES
                    (10, 1, 1), (10, 2, 2),
                    (20, 1, 3), (20, 3, 5),
                    (30, 1, 4), (30, 3, 5),
                    (40, 1, 6), (40, 3, 7);
                 INSERT INTO itemAttachments VALUES
                    (11, 10, 'application/pdf', 'storage:oa_local.pdf');",
            )
            .unwrap();
        }

        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_zotero_pdf_cache(&conn, oa_bytes, "Existing OA Paper");
        let existing = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Existing Open Access Paper".to_string(),
                doi: Some("10.1000/existing-oa".to_string()),
                pdf_url: Some("https://example.org/oa.pdf".to_string()),
                is_open_access: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(existing.is_open_access);

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(data_dir.path().to_path_buf()),
            )),
            data_dir: data_dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let res = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(true),
                collection_name: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(res.deduplicated_count, 1);
        assert_eq!(
            res.imported_count, 3,
            "two distinct papers sharing a non-arXiv URL must not falsely collide"
        );
        assert_eq!(res.pdf_imported_count, 1);

        let dedup_paper = res.papers.iter().find(|p| p.id == existing.id).unwrap();
        assert!(dedup_paper.material_id.is_some());
        assert!(
            dedup_paper.is_open_access,
            "dedup Zotero local PDF scan must preserve existing is_open_access = true"
        );

        let conf1 = res
            .papers
            .iter()
            .find(|p| p.title == "Paywalled Paper One")
            .unwrap();
        let conf2 = res
            .papers
            .iter()
            .find(|p| p.title == "Paywalled Paper Two")
            .unwrap();
        assert_ne!(conf1.id, conf2.id);
        assert!(
            conf1.arxiv_id.is_none() && conf2.arxiv_id.is_none(),
            "non-arXiv URL must not be stored as arxiv_id"
        );

        let arxiv_paper = res
            .papers
            .iter()
            .find(|p| p.title == "ArXiv Preprint Paper")
            .unwrap();
        assert_eq!(arxiv_paper.arxiv_id.as_deref(), Some("1706.03762"));
    }

    #[tokio::test]
    async fn zotero_scan_skips_attachment_warnings_when_import_pdfs_false_and_falls_through_on_ingest_error()
    {
        use crate::db::now_millis;
        use sha2::{Digest, Sha256};
        use std::fmt::Write as _;

        let zdir = tempdir().unwrap();
        let bad_first = zdir.path().join("storage").join("ATT_BAD").join("first.pdf");
        let good_second = zdir.path().join("storage").join("ATT_GOOD").join("second.pdf");
        std::fs::create_dir_all(bad_first.parent().unwrap()).unwrap();
        std::fs::create_dir_all(good_second.parent().unwrap()).unwrap();
        let bad_bytes = b"%PDF-1.4\n%Corrupt cache first PDF\n%%EOF\n";
        let good_bytes = b"%PDF-1.4\n%Valid second PDF\n%%EOF\n";
        std::fs::write(&bad_first, bad_bytes).unwrap();
        std::fs::write(&good_second, good_bytes).unwrap();

        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
                 CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment');
                 INSERT INTO items VALUES
                    (10, 1, 'P_MULTI'),
                    (11, 2, 'ATT_BAD'),
                    (12, 2, 'ATT_GOOD'),
                    (20, 1, 'P_MISSING'),
                    (21, 2, 'ATT_MISSING');
                 INSERT INTO fields VALUES (1, 'title');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Multi Attachment Fallthrough Paper'),
                    (2, 'Metadata Only Paper');
                 INSERT INTO itemData VALUES (10, 1, 1), (20, 1, 2);
                 INSERT INTO itemAttachments VALUES
                    (11, 10, 'application/pdf', 'storage:first.pdf'),
                    (12, 10, 'application/pdf', 'storage:second.pdf'),
                    (21, 20, 'application/pdf', 'storage:does_not_exist.pdf');",
            )
            .unwrap();
        }

        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        seed_zotero_pdf_cache(&conn, good_bytes, "Valid Second PDF");
        // Seed malformed sections_json for first.pdf so import_material fails deterministically
        // without spawning the sidecar, exercising fallthrough to second.pdf.
        let mut hasher = Sha256::new();
        hasher.update(bad_bytes);
        let mut bad_sha = String::with_capacity(64);
        for b in hasher.finalize() {
            let _ = write!(&mut bad_sha, "{b:02x}");
        }
        let now = now_millis();
        conn.execute(
            "INSERT INTO material_cache (
                sha256, kind, page_count, lang, vision_used, vision_skipped_reason, warnings_json,
                text_content, sections_json, chunks_json, embeddings_blob, slides_json, created_at, updated_at
             ) VALUES (?1, 'pdf', 1, 'en', 0, NULL, '[]', '', 'INVALID_JSON', '[]', X'', '[]', ?2, ?2)",
            rusqlite::params![bad_sha, now],
        )
        .unwrap();

        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(data_dir.path().to_path_buf()),
            )),
            data_dir: data_dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        // 1. Metadata-only scan (import_pdfs = false) must not emit missing-attachment warnings
        let meta_only = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(false),
                collection_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(meta_only.imported_count, 2);
        assert_eq!(meta_only.pdf_imported_count, 0);
        assert!(
            meta_only.warnings.is_empty(),
            "import_pdfs=false must not emit attachment warnings: {:?}",
            meta_only.warnings
        );

        // 2. Full PDF scan falls through from failing first attachment to valid second attachment
        let with_pdfs = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(true),
                collection_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(with_pdfs.pdf_imported_count, 1);
        let multi = with_pdfs
            .papers
            .iter()
            .find(|p| p.title == "Multi Attachment Fallthrough Paper")
            .unwrap();
        assert!(
            multi.material_id.is_some(),
            "second live PDF attachment should be ingested after first fails"
        );
        assert!(!multi.is_open_access);
        assert!(
            with_pdfs
                .warnings
                .iter()
                .any(|w| w.contains("Zotero PDF import failed for 'Multi Attachment Fallthrough Paper'"))
        );
    }
}
