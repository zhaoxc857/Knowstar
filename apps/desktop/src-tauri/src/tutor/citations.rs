use std::collections::HashSet;

use rusqlite::Connection;

use crate::error::AppResult;
use crate::export::preprocess::normalize_knowstar_markdown;
use crate::tasks::{self, ResolvedChunk};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    Text,
    InlineCode { ticks: usize },
    InlineMath,
    DisplayMath,
}

fn count_char_run(bytes: &[u8], idx: usize, target: u8) -> usize {
    let mut n = 0usize;
    while idx + n < bytes.len() && bytes[idx + n] == target {
        n += 1;
    }
    n
}

fn is_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut backslashes = 0usize;
    let mut p = idx;
    while p > 0 {
        p -= 1;
        if bytes[p] == b'\\' {
            backslashes += 1;
        } else {
            break;
        }
    }
    backslashes % 2 == 1
}

fn parse_fence_open(trimmed: &str) -> Option<(u8, usize)> {
    let bytes = trimmed.as_bytes();
    let ch = *bytes.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let count = count_char_run(bytes, 0, ch);
    if count < 3 {
        return None;
    }
    if ch == b'`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((ch, count))
}

fn is_fence_close(trimmed: &str, ch: u8, min_len: usize) -> bool {
    let bytes = trimmed.as_bytes();
    let count = count_char_run(bytes, 0, ch);
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_cite_token(s: &str, idx: usize) -> Option<(usize, bool, &str, Option<&str>)> {
    let rest = &s[idx..];
    let (double, prefix_len, close_pat) = if rest.starts_with("[[cite:") {
        (true, 7usize, "]]")
    } else if rest.starts_with("[cite:") {
        (false, 6usize, "]")
    } else {
        return None;
    };

    let after = &rest[prefix_len..];
    let end_rel = after.find(close_pat)?;
    let inner = &after[..end_rel];
    if inner.contains('\n') || inner.contains('\r') || inner.contains('[') {
        return None;
    }
    let (raw_id, raw_label) = match inner.split_once('|') {
        Some((id, label)) => (id.trim(), Some(label.trim())),
        None => (inner.trim(), None),
    };
    if raw_id.is_empty() {
        return None;
    }
    let label = raw_label.filter(|l| !l.is_empty());
    let total_len = prefix_len + end_rel + close_pat.len();
    Some((total_len, double, raw_id, label))
}

/// Normalizes single-bracket `[cite:<id>]` / `[cite:<id>|<label>]` outside code/math into
/// `[[cite:<id>]]` / `[[cite:<id>|<label>]]`, and applies `normalize_knowstar_markdown`.
pub fn normalize_tutor_citations(raw: &str) -> String {
    let pre = normalize_knowstar_markdown(raw);
    if !pre.contains("[cite:") {
        return pre;
    }

    let lines: Vec<&str> = pre.split('\n').collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len)) = parse_fence_open(trimmed) {
            out_lines.push(line.to_string());
            i += 1;
            while i < lines.len() {
                out_lines.push(lines[i].to_string());
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        // Preserve 4-space / tab indented code blocks outside fences
        if line.starts_with("    ") || line.starts_with('\t') {
            out_lines.push(line.to_string());
            i += 1;
            continue;
        }

        out_lines.push(normalize_line_citations(line));
        i += 1;
    }

    out_lines.join("\n")
}

fn normalize_line_citations(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut state = ScanState::Text;
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;

    while i < bytes.len() {
        match state {
            ScanState::Text => {
                if bytes[i] == b'`' {
                    let ticks = count_char_run(bytes, i, b'`');
                    out.push_str(&line[i..i + ticks]);
                    i += ticks;
                    state = ScanState::InlineCode { ticks };
                    continue;
                }
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                        out.push_str("$$");
                        i += 2;
                        state = ScanState::DisplayMath;
                        continue;
                    }
                    out.push('$');
                    i += 1;
                    state = ScanState::InlineMath;
                    continue;
                }
                if bytes[i] == b'['
                    && let Some((consumed, double, id, label)) = parse_cite_token(line, i)
                {
                    if double {
                        out.push_str(&line[i..i + consumed]);
                    } else if let Some(lbl) = label {
                        out.push_str(&format!("[[cite:{id}|{lbl}]]"));
                    } else {
                        out.push_str(&format!("[[cite:{id}]]"));
                    }
                    i += consumed;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            ScanState::InlineCode { ticks } => {
                if bytes[i] == b'`' {
                    let run = count_char_run(bytes, i, b'`');
                    out.push_str(&line[i..i + run]);
                    i += run;
                    if run == ticks {
                        state = ScanState::Text;
                    }
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            ScanState::InlineMath => {
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    out.push('$');
                    i += 1;
                    state = ScanState::Text;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            ScanState::DisplayMath => {
                if bytes[i] == b'$'
                    && !is_escaped(bytes, i)
                    && i + 1 < bytes.len()
                    && bytes[i + 1] == b'$'
                {
                    out.push_str("$$");
                    i += 2;
                    state = ScanState::Text;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    out
}

/// Extracts unique citation chunk IDs in first-seen order from `[[cite:...]]` and `[cite:...]`
/// while skipping fenced code blocks, indented code blocks, inline code, `$...$`, and `$$...$$`.
pub fn extract_citation_ids(markdown: &str) -> Vec<String> {
    if !markdown.contains("[cite:") {
        return Vec::new();
    }

    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if let Some((fence_ch, fence_len)) = parse_fence_open(trimmed) {
            i += 1;
            while i < lines.len() {
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') {
            i += 1;
            continue;
        }
        collect_line_citation_ids(line, &mut ids, &mut seen);
        i += 1;
    }

    ids
}

fn collect_line_citation_ids(line: &str, ids: &mut Vec<String>, seen: &mut HashSet<String>) {
    let bytes = line.as_bytes();
    let mut state = ScanState::Text;
    let mut i = 0usize;

    while i < bytes.len() {
        match state {
            ScanState::Text => {
                if bytes[i] == b'`' {
                    let ticks = count_char_run(bytes, i, b'`');
                    i += ticks;
                    state = ScanState::InlineCode { ticks };
                    continue;
                }
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                        i += 2;
                        state = ScanState::DisplayMath;
                        continue;
                    }
                    i += 1;
                    state = ScanState::InlineMath;
                    continue;
                }
                if bytes[i] == b'['
                    && let Some((consumed, _double, id, _label)) = parse_cite_token(line, i)
                {
                    if seen.insert(id.to_string()) {
                        ids.push(id.to_string());
                    }
                    i += consumed;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            ScanState::InlineCode { ticks } => {
                if bytes[i] == b'`' {
                    let run = count_char_run(bytes, i, b'`');
                    i += run;
                    if run == ticks {
                        state = ScanState::Text;
                    }
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            ScanState::InlineMath => {
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    i += 1;
                    state = ScanState::Text;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
            ScanState::DisplayMath => {
                if bytes[i] == b'$'
                    && !is_escaped(bytes, i)
                    && i + 1 < bytes.len()
                    && bytes[i + 1] == b'$'
                {
                    i += 2;
                    state = ScanState::Text;
                    continue;
                }
                let ch = line[i..].chars().next().unwrap();
                i += ch.len_utf8();
            }
        }
    }
}

pub fn resolve_and_serialize_citations(
    conn: &Connection,
    markdown: &str,
) -> AppResult<(Vec<ResolvedChunk>, String)> {
    let chunk_ids = extract_citation_ids(markdown);
    if chunk_ids.is_empty() {
        return Ok((Vec::new(), "[]".to_string()));
    }
    let resolved = tasks::chunks_resolve(conn, &chunk_ids)?;
    let json = serde_json::to_string(&resolved)?;
    Ok((resolved, json))
}
