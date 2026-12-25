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

fn find_closing_math(line: &str, mut pos: usize, dollar_len: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos = (pos + 2).min(bytes.len());
            continue;
        }
        if bytes[pos] == b'$' {
            let run = count_char_run(bytes, pos, b'$');
            if run == dollar_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += 1;
        }
    }
    None
}

fn find_closing_code_ticks(bytes: &[u8], mut pos: usize, ticks: usize) -> Option<usize> {
    while pos < bytes.len() {
        if bytes[pos] == b'`' {
            let run = count_char_run(bytes, pos, b'`');
            if run == ticks {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += 1;
        }
    }
    None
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
        if idx > 0 && s.as_bytes()[idx - 1] == b'[' {
            return None;
        }
        (false, 6usize, "]")
    } else {
        return None;
    };

    let after = &rest[prefix_len..];
    let end_rel = after.find(close_pat)?;
    let inner = &after[..end_rel];
    if inner.contains('\n')
        || inner.contains('\r')
        || inner.contains('[')
        || inner.contains(']')
    {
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

fn starts_with_list_marker(trimmed_start: &str) -> bool {
    let bytes = trimmed_start.as_bytes();
    if bytes.len() >= 2
        && matches!(bytes[0], b'-' | b'*' | b'+')
        && matches!(bytes[1], b' ' | b'\t')
    {
        return true;
    }
    let mut digits = 0usize;
    while digits < bytes.len() && digits < 9 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    digits > 0
        && digits + 1 < bytes.len()
        && matches!(bytes[digits], b'.' | b')')
        && matches!(bytes[digits + 1], b' ' | b'\t')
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
    let mut prev_blank = true;
    let mut in_list = false;
    let mut in_display_math = false;
    let mut display_math_standalone = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();

        if in_display_math {
            if display_math_standalone {
                out_lines.push(line.to_string());
                if line.trim() == "$$" {
                    in_display_math = false;
                    display_math_standalone = false;
                }
                prev_blank = false;
                i += 1;
                continue;
            }
            let (norm_line, still_in_math) = normalize_line_citations(line, true);
            out_lines.push(norm_line);
            in_display_math = still_in_math;
            prev_blank = !in_display_math && line.trim().is_empty();
            i += 1;
            continue;
        }

        if let Some((fence_ch, fence_len)) = parse_fence_open(trimmed) {
            out_lines.push(line.to_string());
            if line.len() == trimmed.len() {
                in_list = false;
            }
            i += 1;
            while i < lines.len() {
                out_lines.push(lines[i].to_string());
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_blank = false;
            continue;
        }

        // Preserve 4-space / tab indented code blocks only after a blank line (CommonMark),
        // except loose nested list items while inside a list.
        if prev_blank
            && (line.starts_with("    ") || line.starts_with('\t'))
            && !(in_list && starts_with_list_marker(trimmed))
        {
            out_lines.push(line.to_string());
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t') {
                    out_lines.push(next.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            prev_blank = false;
            continue;
        }

        if line.trim() == "$$" {
            out_lines.push(line.to_string());
            in_display_math = true;
            display_math_standalone = true;
            prev_blank = false;
            if line.len() == trimmed.len() {
                in_list = false;
            }
            i += 1;
            continue;
        }

        // Multi-line `$$ ... $$` display math opening at line start
        if let Some(after_open) = trimmed.strip_prefix("$$") {
            let open_end = line.len() - after_open.len();
            if find_closing_math(line, open_end, 2).is_none() {
                out_lines.push(line.to_string());
                in_display_math = true;
                display_math_standalone = false;
                prev_blank = false;
                if line.len() == trimmed.len() {
                    in_list = false;
                }
                i += 1;
                continue;
            }
        }

        let (norm_line, _) = normalize_line_citations(line, false);
        out_lines.push(norm_line);
        let is_blank = line.trim().is_empty();
        let is_indented = line.len() > trimmed.len();
        if starts_with_list_marker(trimmed)
            && (in_list || (!line.starts_with("    ") && !line.starts_with('\t')))
        {
            in_list = true;
        } else if !is_blank && !is_indented {
            in_list = false;
        }
        prev_blank = is_blank;
        i += 1;
    }

    out_lines.join("\n")
}

fn normalize_line_citations(line: &str, start_in_display_math: bool) -> (String, bool) {
    let bytes = line.as_bytes();
    let mut state = if start_in_display_math {
        ScanState::DisplayMath
    } else {
        ScanState::Text
    };
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;

    while i < bytes.len() {
        match state {
            ScanState::Text => {
                if bytes[i] == b'`' {
                    let ticks = count_char_run(bytes, i, b'`');
                    out.push_str(&line[i..i + ticks]);
                    i += ticks;
                    if find_closing_code_ticks(bytes, i, ticks).is_some() {
                        state = ScanState::InlineCode { ticks };
                    }
                    continue;
                }
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    let run = count_char_run(bytes, i, b'$');
                    if run == 2 && find_closing_math(line, i + 2, 2).is_some() {
                        out.push_str("$$");
                        i += 2;
                        state = ScanState::DisplayMath;
                        continue;
                    }
                    if run == 1 && find_closing_math(line, i + 1, 1).is_some() {
                        out.push('$');
                        i += 1;
                        state = ScanState::InlineMath;
                        continue;
                    }
                    out.push_str(&line[i..i + run]);
                    i += run;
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

    let still_in_display_math = state == ScanState::DisplayMath;
    (out, still_in_display_math)
}

/// Extracts unique citation chunk IDs in first-seen order from `[[cite:...]]` and `[cite:...]`
/// while skipping fenced code blocks, indented code blocks, inline code, `$...$`, and `$$...$$`.
pub fn extract_citation_ids(markdown: &str) -> Vec<String> {
    if !markdown.contains("[cite:") {
        return Vec::new();
    }
    let pre = normalize_knowstar_markdown(markdown);
    if !pre.contains("[cite:") {
        return Vec::new();
    }

    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let lines: Vec<&str> = pre.split('\n').collect();
    let mut i = 0usize;
    let mut prev_blank = true;
    let mut in_list = false;
    let mut in_display_math = false;
    let mut display_math_standalone = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();

        if in_display_math {
            if display_math_standalone {
                if line.trim() == "$$" {
                    in_display_math = false;
                    display_math_standalone = false;
                }
                prev_blank = false;
                i += 1;
                continue;
            }
            in_display_math = collect_line_citation_ids(line, true, &mut ids, &mut seen);
            prev_blank = !in_display_math && line.trim().is_empty();
            i += 1;
            continue;
        }

        if let Some((fence_ch, fence_len)) = parse_fence_open(trimmed) {
            if line.len() == trimmed.len() {
                in_list = false;
            }
            i += 1;
            while i < lines.len() {
                if is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_blank = false;
            continue;
        }
        if prev_blank
            && (line.starts_with("    ") || line.starts_with('\t'))
            && !(in_list && starts_with_list_marker(trimmed))
        {
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t') {
                    i += 1;
                } else {
                    break;
                }
            }
            prev_blank = false;
            continue;
        }
        if line.trim() == "$$" {
            in_display_math = true;
            display_math_standalone = true;
            prev_blank = false;
            if line.len() == trimmed.len() {
                in_list = false;
            }
            i += 1;
            continue;
        }
        if let Some(after_open) = trimmed.strip_prefix("$$") {
            let open_end = line.len() - after_open.len();
            if find_closing_math(line, open_end, 2).is_none() {
                in_display_math = true;
                display_math_standalone = false;
                prev_blank = false;
                if line.len() == trimmed.len() {
                    in_list = false;
                }
                i += 1;
                continue;
            }
        }
        collect_line_citation_ids(line, false, &mut ids, &mut seen);
        let is_blank = line.trim().is_empty();
        let is_indented = line.len() > trimmed.len();
        if starts_with_list_marker(trimmed)
            && (in_list || (!line.starts_with("    ") && !line.starts_with('\t')))
        {
            in_list = true;
        } else if !is_blank && !is_indented {
            in_list = false;
        }
        prev_blank = is_blank;
        i += 1;
    }

    ids
}

fn collect_line_citation_ids(
    line: &str,
    start_in_display_math: bool,
    ids: &mut Vec<String>,
    seen: &mut HashSet<String>,
) -> bool {
    let bytes = line.as_bytes();
    let mut state = if start_in_display_math {
        ScanState::DisplayMath
    } else {
        ScanState::Text
    };
    let mut i = 0usize;

    while i < bytes.len() {
        match state {
            ScanState::Text => {
                if bytes[i] == b'`' {
                    let ticks = count_char_run(bytes, i, b'`');
                    i += ticks;
                    if find_closing_code_ticks(bytes, i, ticks).is_some() {
                        state = ScanState::InlineCode { ticks };
                    }
                    continue;
                }
                if bytes[i] == b'$' && !is_escaped(bytes, i) {
                    let run = count_char_run(bytes, i, b'$');
                    if run == 2 && find_closing_math(line, i + 2, 2).is_some() {
                        i += 2;
                        state = ScanState::DisplayMath;
                        continue;
                    }
                    if run == 1 && find_closing_math(line, i + 1, 1).is_some() {
                        i += 1;
                        state = ScanState::InlineMath;
                        continue;
                    }
                    i += run;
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
    state == ScanState::DisplayMath
}

pub fn resolve_and_serialize_citations(
    conn: &Connection,
    markdown: &str,
) -> AppResult<(Vec<ResolvedChunk>, String)> {
    resolve_turn_citations(conn, markdown, None)
}

pub(super) fn resolve_turn_citations(
    conn: &Connection,
    markdown: &str,
    page_sources: Option<(i32, &[String])>,
) -> AppResult<(Vec<ResolvedChunk>, String)> {
    let mut chunk_ids = extract_citation_ids(markdown);
    if let Some((_, sources)) = page_sources {
        chunk_ids.retain(|id| sources.contains(id));
    }
    if chunk_ids.is_empty() {
        return Ok((Vec::new(), "[]".to_string()));
    }
    let mut resolved = tasks::chunks_resolve(conn, &chunk_ids)?;
    if let Some((page, _)) = page_sources {
        // Preserve the page-specific citation in both the stream and saved
        // message so reopening a spanning chunk lands on the summarized page.
        resolved.retain(|chunk| (chunk.page_start..=chunk.page_end).contains(&page));
        for chunk in &mut resolved {
            chunk.page_start = page;
            chunk.page_end = page;
        }
    }
    let json = serde_json::to_string(&resolved)?;
    Ok((resolved, json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unclosed_backticks_do_not_swallow_following_citations() {
        let single_unclosed = "Note an unmatched `backtick before [cite:c1|p.2] and [[cite:c2|p.3]].";
        let norm_single = normalize_tutor_citations(single_unclosed);
        assert!(
            norm_single.contains("[[cite:c1|p.2]]") && norm_single.contains("[[cite:c2|p.3]]"),
            "norm_single={norm_single}"
        );
        assert_eq!(
            extract_citation_ids(&norm_single),
            vec!["c1".to_string(), "c2".to_string()]
        );

        let double_unclosed = "Stray ``double backtick with `closed_inner` and [cite:c3|p.4]";
        let norm_double = normalize_tutor_citations(double_unclosed);
        assert!(
            norm_double.contains("[[cite:c3|p.4]]"),
            "norm_double={norm_double}"
        );
        assert_eq!(extract_citation_ids(&norm_double), vec!["c3".to_string()]);

        let properly_closed = "Inline code `[cite:skip_code]` but real [cite:keep_real|p.9].";
        let norm_closed = normalize_tutor_citations(properly_closed);
        assert!(norm_closed.contains("`[cite:skip_code]`"));
        assert!(norm_closed.contains("[[cite:keep_real|p.9]]"));
        assert_eq!(
            extract_citation_ids(&norm_closed),
            vec!["keep_real".to_string()]
        );
    }
}
