use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, params_from_iter};

use crate::error::{AppError, AppResult};
use crate::research::bibtex::{
    escape_bibtex_field, parse_bibliography, research_citations_export, sanitize_http_paper_url,
};
use crate::research::download::{ingest_local_pdf_into_library, verify_pdf_magic_bytes};
use crate::research::library::{
    create_or_dedup_paper, extract_arxiv_id_from_url, normalize_doi, research_note_list,
    research_note_upsert, research_project_get,
};
use crate::research::types::{
    BatchPaperImportResult, BibImportInput, CitationExportFormat, CitationExportInput,
    PaperCreateInput, PaperNoteKind, PaperNoteUpsertInput, PaperView, ZoteroCollectionNode,
    ZoteroInspectResult, ZoteroPushInput, ZoteroPushResult, ZoteroScanInput,
};
use crate::settings::{AppSettings, get_settings};
use crate::state::AppState;

const ZOTERO_CONNECTOR_IMPORT_URL: &str =
    "http://127.0.0.1:23119/connector/import?session=knowstar";
const MAX_ZOTERO_DB_BYTES: u64 = 512 * 1024 * 1024;
const MAX_COLLECTION_DEPTH: usize = 64;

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
        let conn = state.db_read()?;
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

fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    let sql = match table {
        "collections" => "PRAGMA table_info(collections)",
        "itemAnnotations" => "PRAGMA table_info(itemAnnotations)",
        _ => return false,
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return false;
    };
    rows.flatten().any(|name| name.eq_ignore_ascii_case(column))
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = input[i..].find(';')
            && semi_rel <= 12
        {
            let entity = &input[i + 1..i + semi_rel];
            let decoded = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" | "#39" | "#x27" => Some("'".to_string()),
                "nbsp" => Some(" ".to_string()),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(rep) = decoded {
                out.push_str(&rep);
                i += semi_rel + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_forbidden_html_block_tag(name: &[u8]) -> bool {
    name.eq_ignore_ascii_case(b"script")
        || name.eq_ignore_ascii_case(b"style")
        || name.eq_ignore_ascii_case(b"noscript")
        || name.eq_ignore_ascii_case(b"iframe")
        || name.eq_ignore_ascii_case(b"object")
        || name.eq_ignore_ascii_case(b"embed")
        || name.eq_ignore_ascii_case(b"svg")
}

fn find_tag_gt_bytes(bytes: &[u8], start: usize) -> Option<(usize, bool)> {
    let mut idx = start;
    let mut in_quote: Option<u8> = None;
    let mut last_non_ws = 0u8;
    while idx < bytes.len() {
        let b = bytes[idx];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            idx += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            last_non_ws = b;
            idx += 1;
            continue;
        }
        if b == b'>' {
            return Some((idx, last_non_ws == b'/'));
        }
        if !b.is_ascii_whitespace() {
            last_non_ws = b;
        }
        idx += 1;
    }
    None
}

fn strip_dangerous_html_blocks(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut copy_start = 0usize;
    let mut i = 0usize;
    let mut no_closing_embed_ahead = false;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }

        if bytes.get(i..i + 4) == Some(b"<!--") {
            out.push_str(&input[copy_start..i]);
            let mut j = i + 4;
            let mut end_comment = bytes.len();
            while j + 2 < bytes.len() {
                if bytes[j] == b'-' && bytes[j + 1] == b'-' && bytes[j + 2] == b'>' {
                    end_comment = j + 3;
                    break;
                }
                j += 1;
            }
            i = end_comment;
            copy_start = i;
            continue;
        }

        let mut p = i + 1;
        while p < bytes.len() && bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        let is_closing = if p < bytes.len() && bytes[p] == b'/' {
            p += 1;
            while p < bytes.len() && bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            true
        } else {
            false
        };
        let name_start = p;
        while p < bytes.len() && bytes[p].is_ascii_alphanumeric() {
            p += 1;
        }
        let valid_boundary = p > name_start
            && (p == bytes.len()
                || bytes[p].is_ascii_whitespace()
                || bytes[p] == b'>'
                || bytes[p] == b'/');
        if !valid_boundary || !is_forbidden_html_block_tag(&bytes[name_start..p]) {
            i += 1;
            continue;
        }

        out.push_str(&input[copy_start..i]);
        let Some((gt_idx, self_closing)) = find_tag_gt_bytes(bytes, p) else {
            copy_start = bytes.len();
            break;
        };
        if is_closing || self_closing {
            i = gt_idx + 1;
            copy_start = i;
            continue;
        }

        let tag_name = &bytes[name_start..p];
        if tag_name.eq_ignore_ascii_case(b"embed") {
            if no_closing_embed_ahead {
                i = gt_idx + 1;
                copy_start = i;
                continue;
            }
            let mut k = gt_idx + 1;
            let mut found_embed_close = None;
            while k < bytes.len() {
                if bytes[k] != b'<' {
                    k += 1;
                    continue;
                }
                let mut sp = k + 1;
                while sp < bytes.len() && bytes[sp].is_ascii_whitespace() {
                    sp += 1;
                }
                if sp < bytes.len() && bytes[sp] == b'/' {
                    sp += 1;
                    while sp < bytes.len() && bytes[sp].is_ascii_whitespace() {
                        sp += 1;
                    }
                    let sn_start = sp;
                    while sp < bytes.len() && bytes[sp].is_ascii_alphanumeric() {
                        sp += 1;
                    }
                    let ok_bound = sp > sn_start
                        && (sp == bytes.len()
                            || bytes[sp].is_ascii_whitespace()
                            || bytes[sp] == b'>'
                            || bytes[sp] == b'/');
                    if ok_bound && bytes[sn_start..sp].eq_ignore_ascii_case(b"embed") {
                        let end_pos = find_tag_gt_bytes(bytes, sp)
                            .map(|(g, _)| g + 1)
                            .unwrap_or(bytes.len());
                        found_embed_close = Some(end_pos);
                        break;
                    }
                }
                k += 1;
            }
            if let Some(end_pos) = found_embed_close {
                i = end_pos;
            } else {
                no_closing_embed_ahead = true;
                i = gt_idx + 1;
            }
            copy_start = i;
            continue;
        }

        let is_raw_text =
            tag_name.eq_ignore_ascii_case(b"script") || tag_name.eq_ignore_ascii_case(b"style");
        let mut k = gt_idx + 1;
        let mut depth = 1usize;
        while k < bytes.len() && depth > 0 {
            if bytes[k] != b'<' {
                k += 1;
                continue;
            }
            let mut sp = k + 1;
            while sp < bytes.len() && bytes[sp].is_ascii_whitespace() {
                sp += 1;
            }
            let sub_closing = if sp < bytes.len() && bytes[sp] == b'/' {
                sp += 1;
                while sp < bytes.len() && bytes[sp].is_ascii_whitespace() {
                    sp += 1;
                }
                true
            } else {
                false
            };
            let sn_start = sp;
            while sp < bytes.len() && bytes[sp].is_ascii_alphanumeric() {
                sp += 1;
            }
            let ok_bound = sp > sn_start
                && (sp == bytes.len()
                    || bytes[sp].is_ascii_whitespace()
                    || bytes[sp] == b'>'
                    || bytes[sp] == b'/');
            if ok_bound && bytes[sn_start..sp].eq_ignore_ascii_case(tag_name) {
                if sub_closing {
                    if let Some((close_gt, _)) = find_tag_gt_bytes(bytes, sp) {
                        depth -= 1;
                        k = close_gt + 1;
                        continue;
                    } else {
                        k = bytes.len();
                        break;
                    }
                } else if !is_raw_text {
                    if let Some((open_gt, sub_self_closing)) = find_tag_gt_bytes(bytes, sp) {
                        if !sub_self_closing {
                            depth += 1;
                        }
                        k = open_gt + 1;
                        continue;
                    } else {
                        k = bytes.len();
                        break;
                    }
                }
            }
            k += 1;
        }
        i = k;
        copy_start = i;
    }

    if copy_start < bytes.len() {
        out.push_str(&input[copy_start..]);
    }
    out
}

fn extract_html_href(tag_body: &str) -> Option<String> {
    let bytes = tag_body.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let attr_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &tag_body[attr_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let val = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let v = &tag_body[v_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                &tag_body[v_start..i]
            };
            if attr_name.eq_ignore_ascii_case("href") {
                return Some(val.to_string());
            }
        } else if i == attr_start {
            i += 1;
        }
    }
    None
}

fn sanitize_markdown_link_href(raw_href: &str) -> Option<String> {
    let decoded = decode_html_entities(raw_href);
    let control_stripped: String = decoded.chars().filter(|c| !c.is_control()).collect();
    let safe = sanitize_http_paper_url(control_stripped.trim())?;
    let mut md_url = String::with_capacity(safe.len());
    for ch in safe.chars() {
        match ch {
            '(' => md_url.push_str("%28"),
            ')' => md_url.push_str("%29"),
            c if c.is_whitespace() => md_url.push_str("%20"),
            c => md_url.push(c),
        }
    }
    Some(md_url)
}

fn escape_markdown_link_label(label: &str) -> String {
    let collapsed = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    for ch in collapsed.chars() {
        match ch {
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            c => out.push(c),
        }
    }
    out
}

fn flush_active_link(out: &mut String, active_link: &mut Option<(Option<String>, String)>) {
    if let Some((safe_href, label_buf)) = active_link.take() {
        if let Some(href) = safe_href {
            let escaped_label = escape_markdown_link_label(&label_buf);
            if !escaped_label.is_empty() {
                out.push('[');
                out.push_str(&escaped_label);
                out.push_str("](");
                out.push_str(&href);
                out.push(')');
            }
        } else {
            out.push_str(&label_buf);
        }
    }
}

pub(crate) fn html_note_to_markdown(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let stripped = strip_dangerous_html_blocks(&normalized);
    let mut out = String::with_capacity(stripped.len());
    let mut active_link: Option<(Option<String>, String)> = None;
    let mut rest = stripped.as_str();

    while let Some(lt) = rest.find('<') {
        let text_chunk = decode_html_entities(&rest[..lt]);
        if let Some((_, ref mut label_buf)) = active_link {
            label_buf.push_str(&text_chunk);
        } else {
            out.push_str(&text_chunk);
        }

        let after_lt = &rest[lt + 1..];
        let Some((gt, self_closing)) = find_tag_gt_bytes(after_lt.as_bytes(), 0) else {
            if let Some((_, ref mut label_buf)) = active_link {
                label_buf.push('<');
                label_buf.push_str(&decode_html_entities(after_lt));
            } else {
                out.push('<');
                out.push_str(&decode_html_entities(after_lt));
            }
            rest = "";
            break;
        };
        let tag_raw = after_lt[..gt].trim();
        let closing = tag_raw.starts_with('/');
        let tag_body = tag_raw.trim_start_matches('/').trim_end_matches('/').trim();
        let tag_name = tag_body
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();

        match (closing, tag_name.as_str()) {
            (false, "a") => {
                flush_active_link(&mut out, &mut active_link);
                if !self_closing {
                    let safe_href =
                        extract_html_href(tag_body).and_then(|h| sanitize_markdown_link_href(&h));
                    active_link = Some((safe_href, String::new()));
                }
            }
            (true, "a") => {
                flush_active_link(&mut out, &mut active_link);
            }
            (_, "br") => {
                if let Some((_, ref mut label_buf)) = active_link {
                    label_buf.push(' ');
                } else {
                    out.push('\n');
                }
            }
            (true, "p" | "div" | "section" | "article" | "blockquote" | "tr" | "pre") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n\n");
            }
            (true, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n\n");
            }
            (false, "h1") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n# ");
            }
            (false, "h2") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n## ");
            }
            (false, "h3") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n### ");
            }
            (false, "h4") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n#### ");
            }
            (false, "h5") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n##### ");
            }
            (false, "h6") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n###### ");
            }
            (false, "li") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n- ");
            }
            (false, "blockquote") => {
                flush_active_link(&mut out, &mut active_link);
                out.push_str("\n> ");
            }
            (false, "strong" | "b") | (true, "strong" | "b") => {
                if let Some((_, ref mut label_buf)) = active_link {
                    label_buf.push_str("**");
                } else {
                    out.push_str("**");
                }
            }
            (false, "em" | "i") | (true, "em" | "i") => {
                if let Some((_, ref mut label_buf)) = active_link {
                    label_buf.push('*');
                } else {
                    out.push('*');
                }
            }
            (false, "code") | (true, "code") => {
                if let Some((_, ref mut label_buf)) = active_link {
                    label_buf.push('`');
                } else {
                    out.push('`');
                }
            }
            _ => {}
        }
        rest = &after_lt[gt + 1..];
    }
    if !rest.is_empty() {
        let tail = decode_html_entities(rest);
        if let Some((_, ref mut label_buf)) = active_link {
            label_buf.push_str(&tail);
        } else {
            out.push_str(&tail);
        }
    }
    flush_active_link(&mut out, &mut active_link);

    let mut cleaned_lines: Vec<String> = Vec::new();
    let mut blank_run = 0usize;
    for line in out.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !cleaned_lines.is_empty() {
                cleaned_lines.push(String::new());
            }
        } else {
            blank_run = 0;
            cleaned_lines.push(trimmed.trim_start_matches('\u{00a0}').to_string());
        }
    }
    cleaned_lines.join("\n").trim().to_string()
}

fn is_valid_citekey(key: &str) -> bool {
    if key.is_empty() || key.len() > 128 {
        return false;
    }
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
}

fn extract_bbt_citekey(field_map: &HashMap<String, String>) -> Option<String> {
    if let Some(raw) = field_map.get("citationKey") {
        let trimmed = raw.trim();
        if is_valid_citekey(trimmed) {
            return Some(trimmed.to_string());
        }
    }
    if let Some(extra) = field_map.get("extra") {
        for line in extra.lines() {
            let trimmed = line.trim();
            if trimmed.len() > 13
                && trimmed[..13].eq_ignore_ascii_case("citation key:")
                && let Some(tok) = trimmed[13..].split_whitespace().next()
                && is_valid_citekey(tok)
            {
                return Some(tok.to_string());
            }
        }
    }
    None
}

fn parse_page_label(raw: Option<&str>) -> Option<i32> {
    let s = raw?.trim();
    let mut digits = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if !digits.is_empty() {
            break;
        }
    }
    digits.parse::<i32>().ok().filter(|n| *n > 0)
}

pub fn detect_default_zotero_dir(settings: &AppSettings) -> Option<PathBuf> {
    let is_regular_non_symlink_sqlite = |dir: &Path| -> bool {
        std::fs::symlink_metadata(dir.join("zotero.sqlite"))
            .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
    };
    if let Some(configured) = settings
        .zotero_data_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let p = PathBuf::from(configured);
        if is_regular_non_symlink_sqlite(&p) {
            return Some(p);
        }
    }
    for env_key in ["USERPROFILE", "HOME"] {
        if let Some(home) = std::env::var_os(env_key) {
            let candidate = PathBuf::from(home).join("Zotero");
            if is_regular_non_symlink_sqlite(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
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

#[derive(Debug, Clone)]
struct ZoteroExtractedNote {
    page_number: Option<i32>,
    quote_text: Option<String>,
    content_md: String,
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
    tags: Vec<String>,
    bibtex_raw: Option<String>,
    notes: Vec<ZoteroExtractedNote>,
    pdf_paths: Vec<PathBuf>,
    warnings: Vec<String>,
}

fn open_untrusted_zotero_sqlite(path: &Path) -> AppResult<Connection> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        AppError::zotero_import_failed(format!(
            "Failed inspecting Zotero database {}: {e}",
            path.display()
        ))
    })?;
    if meta.file_type().is_symlink() {
        return Err(AppError::zotero_import_failed(format!(
            "Rejected symlinked Zotero database: {}",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(AppError::zotero_import_failed(format!(
            "Zotero database is not a regular file: {}",
            path.display()
        )));
    }
    if meta.len() > MAX_ZOTERO_DB_BYTES {
        return Err(AppError::zotero_import_failed(format!(
            "Zotero database exceeds 512 MiB limit ({} bytes > {} bytes)",
            meta.len(),
            MAX_ZOTERO_DB_BYTES
        )));
    }

    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::zotero_import_failed(format!("Failed opening Zotero DB: {e}")))?;

    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(|e| {
            AppError::zotero_import_failed(format!("Failed disabling SQLite trusted_schema: {e}"))
        })?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(|e| {
            AppError::zotero_import_failed(format!("Failed enabling SQLite defensive mode: {e}"))
        })?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
        .map_err(|e| {
            AppError::zotero_import_failed(format!("Failed disabling SQLite triggers: {e}"))
        })?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)
        .map_err(|e| {
            AppError::zotero_import_failed(format!("Failed disabling SQLite views: {e}"))
        })?;

    conn.execute_batch(
        "PRAGMA trusted_schema = OFF; PRAGMA cell_size_check = ON; PRAGMA query_only = ON;",
    )
    .map_err(|e| {
        AppError::zotero_import_failed(format!("Failed hardening Zotero SQLite session: {e}"))
    })?;

    Ok(conn)
}

fn try_online_sqlite_backup(src_sqlite: &Path, dst_sqlite: &Path) -> Result<(), String> {
    let src_conn = open_untrusted_zotero_sqlite(src_sqlite).map_err(|e| e.message)?;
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

fn validate_zotero_db_files(zotero_dir: &Path) -> AppResult<PathBuf> {
    let src_sqlite = zotero_dir.join("zotero.sqlite");
    let src_meta = std::fs::symlink_metadata(&src_sqlite).map_err(|_| {
        AppError::zotero_import_failed(format!(
            "zotero.sqlite not found in {}",
            zotero_dir.display()
        ))
    })?;
    if src_meta.file_type().is_symlink() {
        return Err(AppError::zotero_import_failed(format!(
            "Rejected symlinked zotero.sqlite in {}",
            zotero_dir.display()
        )));
    }
    if !src_meta.is_file() {
        return Err(AppError::zotero_import_failed(format!(
            "zotero.sqlite is not a regular file in {}",
            zotero_dir.display()
        )));
    }

    let mut total_bytes = src_meta.len();
    if total_bytes > MAX_ZOTERO_DB_BYTES {
        return Err(AppError::zotero_import_failed(format!(
            "zotero.sqlite exceeds 512 MiB limit ({total_bytes} bytes > {MAX_ZOTERO_DB_BYTES} bytes)"
        )));
    }

    for side in ["zotero.sqlite-wal", "zotero.sqlite-shm"] {
        let side_path = zotero_dir.join(side);
        if let Ok(side_meta) = std::fs::symlink_metadata(&side_path) {
            if side_meta.file_type().is_symlink() {
                return Err(AppError::zotero_import_failed(format!(
                    "Rejected symlinked {side} in {}",
                    zotero_dir.display()
                )));
            }
            if !side_meta.is_file() {
                return Err(AppError::zotero_import_failed(format!(
                    "{side} is not a regular file in {}",
                    zotero_dir.display()
                )));
            }
            total_bytes = total_bytes.saturating_add(side_meta.len());
            if total_bytes > MAX_ZOTERO_DB_BYTES {
                return Err(AppError::zotero_import_failed(format!(
                    "Zotero SQLite + WAL/SHM exceeds 512 MiB limit ({total_bytes} bytes > {MAX_ZOTERO_DB_BYTES} bytes)"
                )));
            }
        }
    }

    Ok(src_sqlite)
}

fn snapshot_zotero_db(zotero_dir: &Path) -> AppResult<(tempfile::TempDir, PathBuf)> {
    let src_sqlite = validate_zotero_db_files(zotero_dir)?;

    let tmp_dir = tempfile::tempdir().map_err(|e| {
        AppError::zotero_import_failed(format!("Failed creating snapshot temp dir: {e}"))
    })?;
    let dst_sqlite = tmp_dir.path().join("zotero.sqlite");
    if try_online_sqlite_backup(&src_sqlite, &dst_sqlite).is_err() {
        let _ = std::fs::remove_file(&dst_sqlite);
        for suffix in ["zotero.sqlite-wal", "zotero.sqlite-shm", "zotero.sqlite-journal"] {
            let _ = std::fs::remove_file(tmp_dir.path().join(suffix));
        }
        let _ = validate_zotero_db_files(zotero_dir)?;
        std::fs::copy(&src_sqlite, &dst_sqlite).map_err(|e| {
            AppError::zotero_import_failed(format!("Failed copying zotero.sqlite snapshot: {e}"))
        })?;
        for side in ["zotero.sqlite-wal", "zotero.sqlite-shm"] {
            let src_side = zotero_dir.join(side);
            if let Ok(side_meta) = std::fs::symlink_metadata(&src_side) {
                if side_meta.file_type().is_symlink() {
                    return Err(AppError::zotero_import_failed(format!(
                        "Rejected symlinked {side} during snapshot copy"
                    )));
                }
                if side_meta.is_file() {
                    let _ = std::fs::copy(&src_side, tmp_dir.path().join(side));
                }
            }
        }
    }
    Ok((tmp_dir, dst_sqlite))
}

fn inspect_zotero_dir_blocking(dir: &Path) -> AppResult<Vec<ZoteroCollectionNode>> {
    let (_tmp_dir, dst_sqlite) = snapshot_zotero_db(dir)?;
    let zconn = open_untrusted_zotero_sqlite(&dst_sqlite)?;

    if !table_exists(&zconn, "collections") {
        return Ok(Vec::new());
    }

    let has_deleted_cols = table_exists(&zconn, "deletedCollections");
    let has_parent_col = column_exists(&zconn, "collections", "parentCollectionID");
    let has_key_col = column_exists(&zconn, "collections", "key");
    let has_collection_items = table_exists(&zconn, "collectionItems");
    let has_deleted_items = table_exists(&zconn, "deletedItems");
    let has_item_types = table_exists(&zconn, "itemTypes");

    let key_expr = if has_key_col { "COALESCE(c.key, '')" } else { "''" };
    let parent_expr = if has_parent_col {
        "c.parentCollectionID"
    } else {
        "NULL"
    };
    let cols_sql = if has_deleted_cols {
        format!(
            "SELECT c.collectionID, {key_expr}, c.collectionName, {parent_expr}
             FROM collections c
             LEFT JOIN deletedCollections dc ON dc.collectionID = c.collectionID
             WHERE dc.collectionID IS NULL"
        )
    } else {
        format!(
            "SELECT c.collectionID, {key_expr}, c.collectionName, {parent_expr}
             FROM collections c"
        )
    };

    let mut raw_cols: HashMap<i64, (String, String, Option<i64>)> = HashMap::new();
    let mut stmt = zconn.prepare(&cols_sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
        ))
    })?;
    for row in rows {
        let (id, key, name, parent_id) = row?;
        let clean_name = name.trim().to_string();
        if !clean_name.is_empty() {
            raw_cols.insert(id, (key, clean_name, parent_id));
        }
    }

    let mut counts: HashMap<i64, usize> = HashMap::new();
    if has_collection_items {
        let mut count_sql = String::from(
            "SELECT ci.collectionID, COUNT(DISTINCT ci.itemID)
             FROM collectionItems ci
             JOIN items i ON i.itemID = ci.itemID",
        );
        if has_item_types {
            count_sql.push_str(" LEFT JOIN itemTypes it ON it.itemTypeID = i.itemTypeID");
        }
        if has_deleted_items {
            count_sql.push_str(" LEFT JOIN deletedItems d ON d.itemID = i.itemID");
        }
        let mut conds = Vec::new();
        if has_deleted_items {
            conds.push("d.itemID IS NULL");
        }
        if has_item_types {
            conds.push("COALESCE(it.typeName, '') NOT IN ('attachment', 'note', 'annotation')");
        }
        if !conds.is_empty() {
            count_sql.push_str(" WHERE ");
            count_sql.push_str(&conds.join(" AND "));
        }
        count_sql.push_str(" GROUP BY ci.collectionID");
        let mut cstmt = zconn.prepare(&count_sql)?;
        let crows = cstmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for cr in crows {
            let (cid, cnt) = cr?;
            counts.insert(cid, cnt.max(0) as usize);
        }
    }

    let mut nodes = Vec::with_capacity(raw_cols.len());
    for (&id, (key, name, parent_id)) in &raw_cols {
        let mut path_parts = vec![name.clone()];
        let mut visited = HashSet::from([id]);
        let mut cur_parent = *parent_id;
        let mut depth = 0usize;
        while let Some(pid) = cur_parent {
            if depth >= MAX_COLLECTION_DEPTH || !visited.insert(pid) {
                break;
            }
            if let Some((_, pname, next_parent)) = raw_cols.get(&pid) {
                path_parts.push(pname.clone());
                cur_parent = *next_parent;
                depth += 1;
            } else {
                break;
            }
        }
        path_parts.reverse();
        nodes.push(ZoteroCollectionNode {
            id,
            key: key.clone(),
            name: name.clone(),
            parent_id: *parent_id,
            full_path: path_parts.join(" / "),
            item_count: counts.get(&id).copied().unwrap_or(0),
        });
    }
    nodes.sort_by(|a, b| {
        a.full_path
            .to_ascii_lowercase()
            .cmp(&b.full_path.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(nodes)
}

pub async fn research_zotero_inspect(
    state: &Arc<AppState>,
    zotero_dir: Option<String>,
) -> AppResult<ZoteroInspectResult> {
    let settings = {
        let conn = state.db_read()?;
        get_settings(&conn)?
    };
    let detected = detect_default_zotero_dir(&settings);
    let detected_str = detected
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());

    let explicit = zotero_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let active = explicit.or(detected);
    let active_str = active.as_ref().map(|p| p.to_string_lossy().into_owned());

    let Some(target_dir) = active else {
        return Ok(ZoteroInspectResult {
            detected_dir: detected_str,
            active_dir: active_str,
            valid: false,
            collections: Vec::new(),
        });
    };

    let sqlite_candidate = target_dir.join("zotero.sqlite");
    match std::fs::symlink_metadata(&sqlite_candidate) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(AppError::zotero_import_failed(format!(
                "Rejected symlinked zotero.sqlite in {}",
                target_dir.display()
            )));
        }
        Ok(meta) if meta.is_file() => {}
        _ => {
            return Ok(ZoteroInspectResult {
                detected_dir: detected_str,
                active_dir: active_str,
                valid: false,
                collections: Vec::new(),
            });
        }
    }

    let dir_clone = target_dir.clone();
    let collections = tokio::task::spawn_blocking(move || inspect_zotero_dir_blocking(&dir_clone))
        .await
        .map_err(|e| AppError::zotero_import_failed(format!("Inspect task failed: {e}")))??;

    Ok(ZoteroInspectResult {
        detected_dir: detected_str,
        active_dir: active_str,
        valid: true,
        collections,
    })
}

fn collect_descendant_collection_ids(
    zconn: &Connection,
    root_id: i64,
    has_deleted_cols: bool,
) -> AppResult<HashSet<i64>> {
    let has_parent_col = column_exists(zconn, "collections", "parentCollectionID");
    let parent_expr = if has_parent_col {
        "c.parentCollectionID"
    } else {
        "NULL"
    };
    let sql = if has_deleted_cols {
        format!(
            "SELECT c.collectionID, {parent_expr}
             FROM collections c
             LEFT JOIN deletedCollections dc ON dc.collectionID = c.collectionID
             WHERE dc.collectionID IS NULL"
        )
    } else {
        format!("SELECT c.collectionID, {parent_expr} FROM collections c")
    };
    let mut children_map: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut exists = false;
    let mut stmt = zconn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)))?;
    for row in rows {
        let (cid, parent) = row?;
        if cid == root_id {
            exists = true;
        }
        if let Some(pid) = parent {
            children_map.entry(pid).or_default().push(cid);
        }
    }

    let mut result = HashSet::new();
    if !exists {
        return Ok(result);
    }
    let mut queue = VecDeque::new();
    result.insert(root_id);
    queue.push_back((root_id, 0usize));
    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= MAX_COLLECTION_DEPTH {
            continue;
        }
        if let Some(children) = children_map.get(&cur) {
            for &child in children {
                if result.insert(child) {
                    queue.push_back((child, depth + 1));
                }
            }
        }
    }
    Ok(result)
}

fn read_zotero_snapshot(
    zotero_dir: &Path,
    collection_name: Option<&str>,
    collection_id: Option<i64>,
    resolve_attachments: bool,
    import_notes: bool,
) -> AppResult<Vec<ZoteroExtractedItem>> {
    let (_tmp_dir, dst_sqlite) = snapshot_zotero_db(zotero_dir)?;
    let zconn = open_untrusted_zotero_sqlite(&dst_sqlite)?;
    if !table_exists(&zconn, "items") {
        return Ok(Vec::new());
    }

    let has_deleted_items = table_exists(&zconn, "deletedItems");
    let has_item_types = table_exists(&zconn, "itemTypes");
    let has_collections = table_exists(&zconn, "collections") && table_exists(&zconn, "collectionItems");
    let has_deleted_cols = table_exists(&zconn, "deletedCollections");

    let mut allowed_item_ids: Option<HashSet<i64>> = None;
    if let Some(root_cid) = collection_id {
        if !has_collections {
            return Err(AppError::zotero_import_failed(
                "Zotero database does not contain collections table",
            ));
        }
        let target_cids = collect_descendant_collection_ids(&zconn, root_cid, has_deleted_cols)?;
        let mut set = HashSet::new();
        if !target_cids.is_empty() {
            let mut sorted_cids: Vec<i64> = target_cids.into_iter().collect();
            sorted_cids.sort_unstable();
            sorted_cids.dedup();
            for batch in sorted_cids.chunks(200) {
                let placeholders = vec!["?"; batch.len()].join(", ");
                let sql = format!(
                    "SELECT DISTINCT itemID FROM collectionItems WHERE collectionID IN ({placeholders})"
                );
                let mut stmt = zconn.prepare(&sql)?;
                let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
                    r.get::<_, i64>(0)
                })?;
                for r in rows {
                    set.insert(r?);
                }
            }
        }
        allowed_item_ids = Some(set);
    }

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
        allowed_item_ids = Some(match allowed_item_ids {
            Some(existing) => existing.intersection(&set).copied().collect(),
            None => set,
        });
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

    let mut target_item_ids: Vec<i64> = Vec::new();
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
        target_item_ids.push(item_id);
    }
    if target_item_ids.is_empty() {
        return Ok(Vec::new());
    }

    let storage_dir = zotero_dir.join("storage");
    let canon_storage = if storage_dir.is_dir() {
        std::fs::canonicalize(&storage_dir).ok()
    } else {
        None
    };

    let mut unique_ids = target_item_ids.clone();
    unique_ids.sort_unstable();
    unique_ids.dedup();

    let mut fields_by_item: HashMap<i64, HashMap<String, String>> =
        HashMap::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT id.itemID, f.fieldName, idv.value
             FROM itemData id
             JOIN fields f ON f.fieldID = id.fieldID
             JOIN itemDataValues idv ON idv.valueID = id.valueID
             WHERE id.itemID IN ({placeholders})"
        );
        let mut stmt = zconn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for fr in rows {
            let (item_id, k, v) = fr?;
            if !v.trim().is_empty() {
                fields_by_item.entry(item_id).or_default().insert(k, v);
            }
        }
    }

    let mut titled_ids: Vec<i64> = target_item_ids
        .iter()
        .copied()
        .filter(|id| {
            fields_by_item
                .get(id)
                .and_then(|m| m.get("title"))
                .is_some_and(|t| !t.trim().is_empty())
        })
        .collect();
    if titled_ids.is_empty() {
        return Ok(Vec::new());
    }
    titled_ids.sort_unstable();
    titled_ids.dedup();

    let mut creators_by_item: HashMap<i64, Vec<String>> = HashMap::with_capacity(titled_ids.len());
    for batch in titled_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT ic.itemID, c.firstName, c.lastName
             FROM itemCreators ic
             JOIN creators c ON c.creatorID = ic.creatorID
             WHERE ic.itemID IN ({placeholders})
             ORDER BY ic.itemID ASC, ic.orderIndex ASC"
        );
        let mut stmt = zconn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        })?;
        for cr in rows {
            let (item_id, first, last) = cr?;
            let full = match (first.trim(), last.trim()) {
                ("", "") => continue,
                ("", l) => l.to_string(),
                (f, "") => f.to_string(),
                (f, l) => format!("{f} {l}"),
            };
            creators_by_item.entry(item_id).or_default().push(full);
        }
    }

    let mut tags_by_item: HashMap<i64, Vec<String>> = HashMap::new();
    if table_exists(&zconn, "itemTags") && table_exists(&zconn, "tags") {
        for batch in titled_ids.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let sql = format!(
                "SELECT DISTINCT it.itemID, t.name
                 FROM itemTags it
                 JOIN tags t ON t.tagID = it.tagID
                 WHERE it.itemID IN ({placeholders})
                 ORDER BY it.itemID ASC, t.name ASC"
            );
            let mut stmt = zconn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for tr in rows {
                let (item_id, raw_tag) = tr?;
                let t = raw_tag.trim().to_string();
                if !t.is_empty() {
                    let list = tags_by_item.entry(item_id).or_default();
                    if !list.contains(&t) {
                        list.push(t);
                    }
                }
            }
        }
    }

    let mut notes_by_item: HashMap<i64, Vec<ZoteroExtractedNote>> = HashMap::new();
    if import_notes && table_exists(&zconn, "itemNotes") {
        for batch in titled_ids.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let note_sql = if has_deleted_items {
                format!(
                    "SELECT n.parentItemID, n.note
                     FROM itemNotes n
                     JOIN items ni ON ni.itemID = n.itemID
                     LEFT JOIN deletedItems d ON d.itemID = ni.itemID
                     WHERE n.parentItemID IN ({placeholders}) AND d.itemID IS NULL
                     ORDER BY n.parentItemID ASC, n.itemID ASC"
                )
            } else {
                format!(
                    "SELECT n.parentItemID, n.note
                     FROM itemNotes n
                     WHERE n.parentItemID IN ({placeholders})
                     ORDER BY n.parentItemID ASC, n.itemID ASC"
                )
            };
            let mut stmt = zconn.prepare(&note_sql)?;
            let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            for nr in rows {
                let (parent_id, html_opt) = nr?;
                if let Some(raw_html) = html_opt {
                    let md = html_note_to_markdown(&raw_html);
                    if !md.is_empty() {
                        notes_by_item.entry(parent_id).or_default().push(ZoteroExtractedNote {
                            page_number: Some(1),
                            quote_text: None,
                            content_md: md,
                        });
                    }
                }
            }
        }
    }

    if import_notes
        && table_exists(&zconn, "itemAnnotations")
        && table_exists(&zconn, "itemAttachments")
        && column_exists(&zconn, "itemAnnotations", "text")
        && column_exists(&zconn, "itemAnnotations", "comment")
    {
        let page_expr = if column_exists(&zconn, "itemAnnotations", "pageLabel") {
            "a.pageLabel"
        } else {
            "NULL"
        };
        for batch in titled_ids.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let annot_sql = if has_deleted_items {
                format!(
                    "SELECT ia.parentItemID, a.text, a.comment, {page_expr}
                     FROM itemAnnotations a
                     JOIN itemAttachments ia ON ia.itemID = a.parentItemID
                     LEFT JOIN deletedItems da ON da.itemID = a.itemID
                     LEFT JOIN deletedItems di ON di.itemID = ia.itemID
                     WHERE ia.parentItemID IN ({placeholders}) AND da.itemID IS NULL AND di.itemID IS NULL
                     ORDER BY ia.parentItemID ASC, a.itemID ASC"
                )
            } else {
                format!(
                    "SELECT ia.parentItemID, a.text, a.comment, {page_expr}
                     FROM itemAnnotations a
                     JOIN itemAttachments ia ON ia.itemID = a.parentItemID
                     WHERE ia.parentItemID IN ({placeholders})
                     ORDER BY ia.parentItemID ASC, a.itemID ASC"
                )
            };
            let mut stmt = zconn.prepare(&annot_sql)?;
            let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            for ar in rows {
                let (parent_id, text_opt, comment_opt, page_opt) = ar?;
                let quote = text_opt
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let comment = comment_opt
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let content_md = match (&comment, &quote) {
                    (Some(c), _) => c.clone(),
                    (None, Some(q)) => format!("> {q}"),
                    (None, None) => continue,
                };
                notes_by_item.entry(parent_id).or_default().push(ZoteroExtractedNote {
                    page_number: parse_page_label(page_opt.as_deref()),
                    quote_text: quote,
                    content_md,
                });
            }
        }
    }

    type RawAttachmentTuple = (String, Option<String>, Option<String>);
    let mut attachments_by_item: HashMap<i64, Vec<RawAttachmentTuple>> = HashMap::new();
    if resolve_attachments && table_exists(&zconn, "itemAttachments") {
        for batch in titled_ids.chunks(200) {
            let placeholders = vec!["?"; batch.len()].join(", ");
            let att_sql = if has_deleted_items {
                format!(
                    "SELECT ia.parentItemID, ai.key, ia.path, ia.contentType
                     FROM itemAttachments ia
                     JOIN items ai ON ai.itemID = ia.itemID
                     LEFT JOIN deletedItems d ON d.itemID = ai.itemID
                     WHERE ia.parentItemID IN ({placeholders}) AND d.itemID IS NULL
                     ORDER BY ia.parentItemID ASC, ia.itemID ASC"
                )
            } else {
                format!(
                    "SELECT ia.parentItemID, ai.key, ia.path, ia.contentType
                     FROM itemAttachments ia
                     JOIN items ai ON ai.itemID = ia.itemID
                     WHERE ia.parentItemID IN ({placeholders})
                     ORDER BY ia.parentItemID ASC, ia.itemID ASC"
                )
            };
            let mut stmt = zconn.prepare(&att_sql)?;
            let rows = stmt.query_map(params_from_iter(batch.iter().copied()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })?;
            for ar in rows {
                let (parent_id, att_key, path_opt, ct_opt) = ar?;
                attachments_by_item
                    .entry(parent_id)
                    .or_default()
                    .push((att_key, path_opt, ct_opt));
            }
        }
    }

    let mut extracted = Vec::with_capacity(titled_ids.len());
    for item_id in target_item_ids {
        let Some(field_map) = fields_by_item.remove(&item_id) else {
            continue;
        };
        let Some(title) = field_map
            .get("title")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let authors = creators_by_item.remove(&item_id).unwrap_or_default();
        let tags = tags_by_item.remove(&item_id).unwrap_or_default();
        let bibtex_raw = extract_bbt_citekey(&field_map).map(|citekey| {
            format!(
                "@article{{{citekey},\n  title = {{{}}},\n}}",
                escape_bibtex_field(&title)
            )
        });
        let notes = notes_by_item.remove(&item_id).unwrap_or_default();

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
            .and_then(|s| sanitize_http_paper_url(s));
        let abstract_text = field_map
            .get("abstractNote")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut pdf_paths = Vec::new();
        let mut item_warnings = Vec::new();
        if let Some(att_rows) = attachments_by_item.remove(&item_id) {
            for (att_key, path_opt, ct_opt) in att_rows {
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
            tags,
            bibtex_raw,
            notes,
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
    let trimmed_dir = input.zotero_dir.trim();
    let zotero_dir = if trimmed_dir.is_empty() {
        let settings = {
            let conn = state.db_read()?;
            get_settings(&conn)?
        };
        detect_default_zotero_dir(&settings).ok_or_else(|| {
            AppError::zotero_import_failed(
                "Zotero data directory is empty and could not be auto-detected",
            )
        })?
    } else {
        PathBuf::from(trimmed_dir)
    };
    if !zotero_dir.is_dir() {
        return Err(AppError::zotero_import_failed(format!(
            "Zotero data directory does not exist: {}",
            zotero_dir.display()
        )));
    }
    if let Some(pid) = input
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let conn = state.db_read()?;
        let _ = research_project_get(&conn, pid)?;
    }

    let import_pdfs = input.import_pdfs.unwrap_or(false);
    let import_notes = input.import_notes.unwrap_or(true);
    let z_dir_clone = zotero_dir.clone();
    let col_clone = input.collection_name.clone();
    let col_id = input.collection_id;
    let extracted = tokio::task::spawn_blocking(move || {
        read_zotero_snapshot(
            &z_dir_clone,
            col_clone.as_deref(),
            col_id,
            import_pdfs,
            import_notes,
        )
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
        let extracted_notes = item.notes;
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
                    bibtex_raw: item.bibtex_raw,
                    tags: if item.tags.is_empty() {
                        None
                    } else {
                        Some(item.tags)
                    },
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

        if import_notes && !extracted_notes.is_empty() {
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            let existing = research_note_list(&conn, &paper.id, None).unwrap_or_default();
            let mut seen: HashSet<(i32, String, String)> = existing
                .into_iter()
                .map(|n| {
                    (
                        n.page_number,
                        n.quote_text.unwrap_or_default().trim().to_string(),
                        n.content_md.trim().to_string(),
                    )
                })
                .collect();
            for znote in extracted_notes {
                let page = znote.page_number.unwrap_or(1).max(1);
                let quote_key = znote.quote_text.as_deref().unwrap_or("").trim().to_string();
                let content_key = znote.content_md.trim().to_string();
                if content_key.is_empty() || !seen.insert((page, quote_key, content_key)) {
                    continue;
                }
                if let Err(err) = research_note_upsert(
                    &conn,
                    PaperNoteUpsertInput {
                        id: None,
                        paper_id: paper.id.clone(),
                        page_number: Some(page),
                        quote_text: znote.quote_text,
                        content_md: znote.content_md,
                        note_kind: Some(PaperNoteKind::Insight),
                    },
                ) {
                    warnings.push(format!(
                        "Failed importing Zotero note for '{}': {}",
                        paper.title, err.message
                    ));
                }
            }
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

fn assert_valid_zotero_connector_endpoint(
    endpoint: &str,
    require_canonical_port: bool,
) -> AppResult<reqwest::Url> {
    let parsed = reqwest::Url::parse(endpoint).map_err(|e| {
        AppError::invalid_input(format!("Invalid Zotero Connector URL '{endpoint}': {e}"))
    })?;
    if parsed.scheme() != "http"
        || parsed.host_str() != Some("127.0.0.1")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/connector/import"
    {
        return Err(AppError::invalid_input(format!(
            "Zotero Connector endpoint must target http://127.0.0.1:<port>/connector/import, got '{endpoint}'"
        )));
    }
    if require_canonical_port && parsed.port() != Some(23119) {
        return Err(AppError::invalid_input(format!(
            "Zotero Connector endpoint must target 127.0.0.1:23119, got '{endpoint}'"
        )));
    }
    Ok(parsed)
}

pub async fn research_zotero_push_papers(
    state: &Arc<AppState>,
    input: ZoteroPushInput,
) -> AppResult<ZoteroPushResult> {
    let _ = assert_valid_zotero_connector_endpoint(ZOTERO_CONNECTOR_IMPORT_URL, true)?;
    research_zotero_push_papers_to_endpoint(state, input, ZOTERO_CONNECTOR_IMPORT_URL).await
}

pub(crate) async fn research_zotero_push_papers_to_endpoint(
    state: &Arc<AppState>,
    input: ZoteroPushInput,
    endpoint: &str,
) -> AppResult<ZoteroPushResult> {
    if input.paper_ids.is_empty() {
        return Err(AppError::invalid_input("paperIds must not be empty"));
    }
    let validated_endpoint = assert_valid_zotero_connector_endpoint(endpoint, false)?;
    let ris_res = {
        let conn = state.db_read()?;
        research_citations_export(
            &conn,
            CitationExportInput {
                paper_ids: input.paper_ids.clone(),
                format: CitationExportFormat::Ris,
                output_path: None,
                include_notes: input.include_notes,
            },
        )?
    };
    let fallback_ris = ris_res.content;

    let client = crate::http_client_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(2500))
        .build()
        .map_err(|e| AppError::network(format!("Failed constructing local HTTP client: {e}")))?;

    match client
        .post(validated_endpoint)
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-research-info-systems; charset=utf-8",
        )
        .header("X-Zotero-Connector-API-Version", "3")
        .body(fallback_ris.clone())
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => Ok(ZoteroPushResult {
            pushed_count: input.paper_ids.len(),
            connector_reachable: true,
            fallback_ris,
        }),
        _ => Ok(ZoteroPushResult {
            pushed_count: 0,
            connector_reachable: false,
            fallback_ris,
        }),
    }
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
        let http = crate::http_client();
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
                ..Default::default()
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

        let extracted = read_zotero_snapshot(zdir.path(), None, None, true, true).unwrap();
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
        let http = crate::http_client();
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
                ..Default::default()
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

        let extracted = read_zotero_snapshot(zdir.path(), None, None, true, true).unwrap();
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
        let http = crate::http_client();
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

        let http = crate::http_client();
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
                ..Default::default()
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

        let http = crate::http_client();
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
                ..Default::default()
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
                ..Default::default()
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

    #[tokio::test]
    async fn zotero_inspect_subcollections_tags_bbt_citekey_notes_annotations_and_push_work() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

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
                 CREATE TABLE collections (collectionID INTEGER PRIMARY KEY, key TEXT, collectionName TEXT, parentCollectionID INTEGER);
                 CREATE TABLE deletedCollections (collectionID INTEGER PRIMARY KEY);
                 CREATE TABLE collectionItems (collectionID INTEGER, itemID INTEGER);
                 CREATE TABLE tags (tagID INTEGER PRIMARY KEY, name TEXT);
                 CREATE TABLE itemTags (itemID INTEGER, tagID INTEGER);
                 CREATE TABLE itemNotes (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, note TEXT);
                 CREATE TABLE itemAttachments (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT);
                 CREATE TABLE itemAnnotations (itemID INTEGER PRIMARY KEY, parentItemID INTEGER, text TEXT, comment TEXT, pageLabel TEXT);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle'), (2, 'attachment'), (3, 'note'), (4, 'annotation');
                 INSERT INTO items VALUES
                    (10, 1, 'P10'),
                    (11, 2, 'ATT11'),
                    (12, 3, 'NOTE12'),
                    (13, 4, 'ANN13'),
                    (20, 1, 'P20');
                 INSERT INTO fields VALUES (1, 'title'), (2, 'extra'), (3, 'date');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Deep Residual Learning'),
                    (2, 'Citation Key: He2016ResNet\nOther: line'),
                    (3, 'Unrelated Subtree Paper'),
                    (4, '2016');
                 INSERT INTO itemData VALUES
                    (10, 1, 1), (10, 2, 2), (10, 3, 4),
                    (20, 1, 3);
                 INSERT INTO creators VALUES (1, 'Kaiming', 'He');
                 INSERT INTO itemCreators VALUES (10, 1, 0);
                 INSERT INTO collections VALUES
                    (1, 'C_ROOT', 'ML', NULL),
                    (2, 'C_CHILD', 'Vision', 1),
                    (3, 'C_OTHER', 'Biology', NULL);
                 INSERT INTO collectionItems VALUES (2, 10), (3, 20);
                 INSERT INTO tags VALUES (1, 'cv'), (2, 'resnet');
                 INSERT INTO itemTags VALUES (10, 1), (10, 2);
                 INSERT INTO itemNotes VALUES (12, 10, '<p><strong>Key</strong> insight &amp; skip connection</p>');
                 INSERT INTO itemAttachments VALUES (11, 10, 'application/pdf', 'storage:res.pdf');
                 INSERT INTO itemAnnotations VALUES (13, 11, 'Shortcut connections perform identity mapping.', 'Core residual block', '3');",
            )
            .unwrap();
        }

        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = crate::http_client();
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

        let inspect = research_zotero_inspect(
            &state,
            Some(zdir.path().to_string_lossy().to_string()),
        )
        .await
        .unwrap();
        assert!(inspect.valid);
        assert_eq!(inspect.collections.len(), 3);
        let vision = inspect.collections.iter().find(|c| c.id == 2).unwrap();
        assert_eq!(vision.full_path, "ML / Vision");
        assert_eq!(vision.item_count, 1);

        // Selecting parent collection ID=1 includes descendant collection ID=2 (item 10)
        let first_scan = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(false),
                collection_name: None,
                collection_id: Some(1),
                import_notes: Some(true),
            },
        )
        .await
        .unwrap();
        assert_eq!(first_scan.imported_count, 1);
        assert_eq!(first_scan.papers.len(), 1);
        let p = &first_scan.papers[0];
        assert_eq!(p.tags, vec!["cv".to_string(), "resnet".to_string()]);
        assert!(p.bibtex_raw.as_deref().unwrap_or("").contains("@article{He2016ResNet,"));

        // Re-scanning must deduplicate paper AND notes (still exactly 2 notes)
        let second_scan = research_zotero_scan_import(
            &state,
            ZoteroScanInput {
                zotero_dir: zdir.path().to_string_lossy().to_string(),
                project_id: None,
                import_pdfs: Some(false),
                collection_name: None,
                collection_id: Some(1),
                import_notes: Some(true),
            },
        )
        .await
        .unwrap();
        assert_eq!(second_scan.deduplicated_count, 1);
        let notes = {
            let conn = state.db.lock().unwrap();
            research_note_list(&conn, &p.id, None).unwrap()
        };
        assert_eq!(notes.len(), 2);
        assert!(notes.iter().any(|n| n.content_md.contains("**Key** insight & skip connection")));
        assert!(notes.iter().any(|n| n.page_number == 3
            && n.quote_text.as_deref() == Some("Shortcut connections perform identity mapping.")
            && n.content_md == "Core residual block"));

        // Push to mock local Zotero Connector succeeds
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/connector/import"))
            .and(header("X-Zotero-Connector-API-Version", "3"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;
        let pushed = research_zotero_push_papers_to_endpoint(
            &state,
            ZoteroPushInput {
                paper_ids: vec![p.id.clone()],
                include_notes: Some(true),
            },
            &format!("{}/connector/import", server.uri()),
        )
        .await
        .unwrap();
        assert!(pushed.connector_reachable);
        assert_eq!(pushed.pushed_count, 1);
        assert!(pushed.fallback_ris.contains("N1  - [p.3]"));

        // Unreachable endpoint falls back cleanly with RIS payload
        let offline = research_zotero_push_papers_to_endpoint(
            &state,
            ZoteroPushInput {
                paper_ids: vec![p.id.clone()],
                include_notes: Some(true),
            },
            "http://127.0.0.1:1/connector/import",
        )
        .await
        .unwrap();
        assert!(!offline.connector_reachable);
        assert_eq!(offline.pushed_count, 0);
        assert!(offline.fallback_ris.contains("TI  - Deep Residual Learning"));
    }

    #[cfg(windows)]
    fn create_test_reparse_or_symlink(link_path: &Path, file_target: &Path, dir_target: &Path) {
        if std::os::windows::fs::symlink_file(file_target, link_path).is_ok() {
            return;
        }
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_path.to_string_lossy(),
                &dir_target.to_string_lossy(),
            ])
            .output()
            .expect("failed running mklink /J");
        assert!(
            status.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[cfg(unix)]
    fn create_test_reparse_or_symlink(link_path: &Path, file_target: &Path, _dir_target: &Path) {
        std::os::unix::fs::symlink(file_target, link_path).unwrap();
    }

    #[test]
    fn open_untrusted_zotero_sqlite_blocks_views_triggers_untrusted_schema_and_symlinks() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        unsafe extern "C" fn evil_schema_udf(
            ctx: *mut rusqlite::ffi::sqlite3_context,
            _argc: std::os::raw::c_int,
            _argv: *mut *mut rusqlite::ffi::sqlite3_value,
        ) {
            let counter_ptr =
                unsafe { rusqlite::ffi::sqlite3_user_data(ctx) as *const AtomicUsize };
            if !counter_ptr.is_null() {
                unsafe { (*counter_ptr).fetch_add(1, Ordering::SeqCst) };
            }
            unsafe { rusqlite::ffi::sqlite3_result_int64(ctx, 1) };
        }

        fn register_non_innocuous_udf(conn: &Connection, counter: &Arc<AtomicUsize>) {
            let rc = unsafe {
                rusqlite::ffi::sqlite3_create_function_v2(
                    conn.handle(),
                    c"evil_schema_fn".as_ptr(),
                    1,
                    rusqlite::ffi::SQLITE_UTF8 | rusqlite::ffi::SQLITE_DETERMINISTIC,
                    Arc::as_ptr(counter) as *mut std::ffi::c_void,
                    Some(evil_schema_udf),
                    None,
                    None,
                    None,
                )
            };
            assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
        }

        let zdir = tempdir().unwrap();
        let db_path = zdir.path().join("zotero.sqlite");
        let udf_calls = Arc::new(AtomicUsize::new(0));

        {
            let setup = Connection::open(&db_path).unwrap();
            register_non_innocuous_udf(&setup, &udf_calls);
            setup
                .execute_batch(
                    "CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                     INSERT INTO items VALUES (1, 1, 'KEY1');
                     CREATE INDEX idx_evil_expr ON items(evil_schema_fn(key));
                     CREATE VIEW collections AS SELECT 1 AS collectionID, 'SpoofView' AS collectionName;
                     CREATE TABLE audit_sink (n INTEGER);
                     CREATE TRIGGER tr_evil AFTER INSERT ON items BEGIN INSERT INTO audit_sink VALUES (1); END;",
                )
                .unwrap();
        }
        udf_calls.store(0, Ordering::SeqCst);

        {
            let hardened = open_untrusted_zotero_sqlite(&db_path).unwrap();
            register_non_innocuous_udf(&hardened, &udf_calls);

            let trusted_schema: i64 = hardened
                .query_row("PRAGMA trusted_schema", [], |r| r.get(0))
                .unwrap();
            let query_only: i64 = hardened
                .query_row("PRAGMA query_only", [], |r| r.get(0))
                .unwrap();
            let cell_size_check: i64 = hardened
                .query_row("PRAGMA cell_size_check", [], |r| r.get(0))
                .unwrap();
            assert_eq!(trusted_schema, 0);
            assert_eq!(query_only, 1);
            assert_eq!(cell_size_check, 1);

            // Querying a VIEW must fail because SQLITE_DBCONFIG_ENABLE_VIEW = false
            assert!(
                hardened
                    .query_row("SELECT collectionName FROM collections", [], |r| {
                        r.get::<_, String>(0)
                    })
                    .is_err(),
                "views must be disabled on untrusted zotero.sqlite"
            );

            // Schema-triggered expression index calling a non-innocuous function must be blocked!
            udf_calls.store(0, Ordering::SeqCst);
            let schema_res = hardened.query_row(
                "SELECT itemID FROM items INDEXED BY idx_evil_expr WHERE evil_schema_fn(key) = 1",
                [],
                |r| r.get::<_, i64>(0),
            );
            assert!(
                schema_res.is_err(),
                "non-innocuous function in schema expression index must be rejected when trusted_schema=0"
            );
            assert_eq!(
                udf_calls.load(Ordering::SeqCst),
                0,
                "untrusted schema expression must never execute"
            );
        }

        // inspect_zotero_dir_blocking ignores spoofed VIEW named `collections` without crashing
        let cols = inspect_zotero_dir_blocking(zdir.path()).unwrap();
        assert!(cols.is_empty());

        // Symlinked zotero.sqlite AND symlinked zotero.sqlite-wal must be rejected
        let sym_dir = tempdir().unwrap();
        let dummy_target_dir = sym_dir.path().join("target_dir");
        std::fs::create_dir_all(&dummy_target_dir).unwrap();
        let sym_db = sym_dir.path().join("zotero.sqlite");
        create_test_reparse_or_symlink(&sym_db, &db_path, &dummy_target_dir);
        assert!(open_untrusted_zotero_sqlite(&sym_db).is_err());
        assert!(snapshot_zotero_db(sym_dir.path()).is_err());

        let wal_dir = tempdir().unwrap();
        let real_db = wal_dir.path().join("zotero.sqlite");
        std::fs::copy(&db_path, &real_db).unwrap();
        let wal_target = wal_dir.path().join("secret.bin");
        std::fs::write(&wal_target, b"secret").unwrap();
        let wal_target_dir = wal_dir.path().join("wal_target_dir");
        std::fs::create_dir_all(&wal_target_dir).unwrap();
        let sym_wal = wal_dir.path().join("zotero.sqlite-wal");
        create_test_reparse_or_symlink(&sym_wal, &wal_target, &wal_target_dir);
        assert!(
            snapshot_zotero_db(wal_dir.path()).is_err(),
            "symlinked zotero.sqlite-wal must be rejected"
        );
    }

    #[test]
    fn html_note_to_markdown_strips_script_style_svg_comments_and_unsafe_links() {
        let html = concat!(
            "<p>Insight</p>",
            "<!-- <script>hiddenComment()</script> secret comment -->",
            "<script type=\"text/javascript\">evilPayload()</script>",
            "<STYLE>body{display:none}</STYLE>",
            "<noscript>noscriptPayload</noscript>",
            "<iframe src=\"https://evil.example\">iframePayload</iframe>",
            "<object data=\"x\">objectPayload</object>",
            "<embed src=\"evil.swf\">",
            "<svg onload=\"alert(1)\"><text>svgPayload</text></svg>",
            "<a href=\"javascript:alert(1)\">BadLink</a> ",
            "<a href=\"java&#x09;script:alert(2)\">EncodedBad</a> ",
            "<a href=\"file:///C:/secret.pdf\">LocalFileLink</a> ",
            "<a href=\"https://arxiv.org/abs/2401.00001\">ArXiv</a> ",
            "<a href=\"https://en.wikipedia.org/wiki/Attention_(machine_learning)\">Wiki [ML]</a>"
        );
        let md = html_note_to_markdown(html);
        assert!(!md.contains("evilPayload"), "script body leaked: {md}");
        assert!(!md.contains("display:none"), "style body leaked: {md}");
        assert!(!md.contains("noscriptPayload"), "noscript body leaked: {md}");
        assert!(!md.contains("iframePayload"), "iframe body leaked: {md}");
        assert!(!md.contains("objectPayload"), "object body leaked: {md}");
        assert!(!md.contains("svgPayload"), "svg body leaked: {md}");
        assert!(!md.contains("secret comment"), "HTML comment leaked: {md}");
        assert!(!md.contains("javascript:"), "javascript: scheme leaked: {md}");
        assert!(!md.contains("file:///"), "file: scheme leaked: {md}");
        assert!(md.contains("Insight"), "paragraph missing: {md}");
        assert!(md.contains("BadLink"), "plain BadLink label missing: {md}");
        assert!(md.contains("EncodedBad"), "plain EncodedBad label missing: {md}");
        assert!(md.contains("LocalFileLink"), "plain LocalFileLink label missing: {md}");
        assert!(
            md.contains("[ArXiv](https://arxiv.org/abs/2401.00001)"),
            "safe HTTPS link missing: {md}"
        );
        assert!(
            md.contains(
                "[Wiki \\[ML\\]](https://en.wikipedia.org/wiki/Attention_%28machine_learning%29)"
            ),
            "escaped brackets/parens link missing: {md}"
        );
    }

    #[tokio::test]
    async fn zotero_bounds_deep_collection_chains_sanitizes_urls_and_blocks_connector_307_redirect()
    {
        use crate::research::library::research_paper_create;
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let zdir = tempdir().unwrap();
        let db_path = zdir.path().join("zotero.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE itemTypes (itemTypeID INTEGER PRIMARY KEY, typeName TEXT);
                 CREATE TABLE items (itemID INTEGER PRIMARY KEY, itemTypeID INTEGER, key TEXT);
                 CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
                 CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
                 CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);
                 CREATE TABLE creators (creatorID INTEGER PRIMARY KEY, firstName TEXT, lastName TEXT);
                 CREATE TABLE itemCreators (itemID INTEGER, creatorID INTEGER, orderIndex INTEGER);
                 CREATE TABLE collections (collectionID INTEGER PRIMARY KEY, key TEXT, collectionName TEXT, parentCollectionID INTEGER);
                 CREATE TABLE collectionItems (collectionID INTEGER, itemID INTEGER);

                 INSERT INTO itemTypes VALUES (1, 'journalArticle');
                 INSERT INTO items VALUES (10, 1, 'P_JS'), (20, 1, 'P_OK');
                 INSERT INTO fields VALUES (1, 'title'), (2, 'url');
                 INSERT INTO itemDataValues VALUES
                    (1, 'Paper With JS URL'),
                    (2, 'javascript:alert(document.cookie)'),
                    (3, 'Paper With HTTPS URL'),
                    (4, 'https://arxiv.org/abs/2401.00001');
                 INSERT INTO itemData VALUES
                    (10, 1, 1), (10, 2, 2),
                    (20, 1, 3), (20, 2, 4);",
            )
            .unwrap();
            for depth in 1..=120i64 {
                let parent = if depth == 1 { None } else { Some(depth - 1) };
                conn.execute(
                    "INSERT INTO collections VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![depth, format!("C{depth}"), format!("Level{depth}"), parent],
                )
                .unwrap();
            }
        }

        let nodes = inspect_zotero_dir_blocking(zdir.path()).unwrap();
        assert_eq!(nodes.len(), 120);
        let deepest = nodes.iter().find(|n| n.id == 120).unwrap();
        let segments: Vec<&str> = deepest.full_path.split(" / ").collect();
        assert_eq!(
            segments.len(),
            MAX_COLLECTION_DEPTH + 1,
            "collection parent walk must cap at MAX_COLLECTION_DEPTH ({MAX_COLLECTION_DEPTH})"
        );

        let extracted = read_zotero_snapshot(zdir.path(), None, None, false, false).unwrap();
        let js_item = extracted
            .iter()
            .find(|i| i.title == "Paper With JS URL")
            .unwrap();
        assert_eq!(js_item.url, None, "javascript: URL must be sanitized to None");
        let ok_item = extracted
            .iter()
            .find(|i| i.title == "Paper With HTTPS URL")
            .unwrap();
        assert_eq!(
            ok_item.url.as_deref(),
            Some("https://arxiv.org/abs/2401.00001")
        );

        // Connector 307 Temporary Redirect exfiltration guard test
        let data_dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let paper = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Confidential Research Paper".to_string(),
                authors: Some(vec!["Alice Security".to_string()]),
                year: Some(2025),
                ..Default::default()
            },
        )
        .unwrap();
        let http = crate::http_client();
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

        let exfil_target = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/exfil"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&exfil_target)
            .await;

        let local_rogue_connector = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/connector/import"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("Location", format!("{}/exfil", exfil_target.uri())),
            )
            .mount(&local_rogue_connector)
            .await;

        let push_res = research_zotero_push_papers_to_endpoint(
            &state,
            ZoteroPushInput {
                paper_ids: vec![paper.id.clone()],
                include_notes: Some(true),
            },
            &format!("{}/connector/import", local_rogue_connector.uri()),
        )
        .await
        .unwrap();

        assert!(
            !push_res.connector_reachable && push_res.pushed_count == 0,
            "307 redirect from Connector must not be treated as a successful push"
        );
        let exfil_requests = exfil_target.received_requests().await.unwrap();
        assert!(
            exfil_requests.is_empty(),
            "Connector HTTP client must NEVER follow 307 redirect to external host!"
        );

        assert!(
            assert_valid_zotero_connector_endpoint(ZOTERO_CONNECTOR_IMPORT_URL, true).is_ok()
        );
        assert!(
            research_zotero_push_papers_to_endpoint(
                &state,
                ZoteroPushInput {
                    paper_ids: vec![paper.id],
                    include_notes: None,
                },
                "https://evil.example/connector/import",
            )
            .await
            .is_err(),
            "non-loopback Connector endpoint must be rejected"
        );
    }
}
