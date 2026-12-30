pub mod semantic;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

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

fn parse_cite_token(s: &str, idx: usize, document: bool) -> Option<(usize, bool, &str, Option<&str>)> {
    let rest = &s[idx..];
    let (double, prefix_len, close_pat) = if rest.starts_with("[[cite:") {
        (true, 7usize, "]]")
    } else if document && rest.starts_with("[chunk:") {
        (false, 7usize, "]")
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
    if inner.contains('\n') || inner.contains('\r') || inner.contains('[') || inner.contains(']') {
        return None;
    }
    let (raw_id, raw_label) = crate::export::preprocess::citation_parts(inner);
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
    rewrite_citations(&pre, |out, token, id, label| {
        if token.starts_with("[[") {
            out.push_str(token);
        } else if let Some(label) = label {
            let _ = write!(out, "[[cite:{id}|{label}]]");
        } else {
            let _ = write!(out, "[[cite:{id}]]");
        }
    })
}

/// Render only links backed by a live source. A page label is a navigation
/// target, never a claim that the surrounding sentence follows from the text.
/// Used by both tutor paths and the offline replay of raw model responses.
pub fn align_citation_pages(markdown: &str, pages: &HashMap<&str, i32>, out_lang: &str) -> String {
    let unverified = if out_lang.starts_with("zh") {
        "〔出处未核实〕"
    } else {
        "(unverified source)"
    };
    rewrite_citations(markdown, |out, _, id, _| {
        if let Some(&page) = pages.get(id).filter(|&&p| p > 0) {
            let _ = write!(out, "[[cite:{id}|p.{page}]]");
        } else {
            out.push_str(unverified);
        }
    })
}

/// Models can echo the retrieval tag verbatim, including an escaped table
/// separator. Only an exact id + physical page in this step may become a link.
/// Keep this separate from tutor parsing and literal examples.
pub(crate) fn align_document_sources(
    markdown: &str,
    pages: &HashMap<&str, i32>,
    out_lang: &str,
) -> String {
    if !markdown.contains("[chunk:") {
        return align_citation_pages(markdown, pages, out_lang);
    }
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    visit_markers(markdown, true, |start, end, id, label| {
        if !markdown[start..end].starts_with("[chunk:") {
            return;
        }
        out.push_str(&markdown[cursor..start]);
        if let Some(&page) = pages.get(id)
            && page > 0
            && label.is_some_and(|p| p == format!("p.{page}"))
        {
            let _ = write!(out, "[[cite:{id}|p.{page}]]");
        } else if out_lang.starts_with("zh") {
            out.push_str("〔出处未核实〕");
        } else {
            out.push_str("(unverified source)");
        }
        cursor = end;
    });
    out.push_str(&markdown[cursor..]);
    align_citation_pages(&out, pages, out_lang)
}

fn rewrite_citations(
    markdown: &str,
    mut render: impl FnMut(&mut String, &str, &str, Option<&str>),
) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut cursor = 0;
    visit_citations(markdown, |start, end, id, label| {
        out.push_str(&markdown[cursor..start]);
        render(&mut out, &markdown[start..end], id, label);
        cursor = end;
    });
    out.push_str(&markdown[cursor..]);
    out
}

/// Only rewrite keys issued for this answer. Unknown keys and contradictory
/// page labels must still be rejected by the live-source check. Never
/// reinterpret examples in code or math as evidence.
pub(crate) fn restore_source_keys(
    markdown: String,
    keys: &HashMap<String, (String, i32)>,
) -> String {
    if keys.is_empty() || !markdown.contains("[cite:") {
        return markdown;
    }
    rewrite_citations(&markdown, |out, token, key, label| {
        if let Some((id, page)) = keys.get(key)
            && label.is_none_or(|value| value == format!("p.{page}"))
        {
            let _ = write!(out, "[[cite:{id}|p.{page}]]");
        } else {
            out.push_str(token);
        }
    })
}

/// Unique IDs, in first-citation order, outside literal code and mathematics.
pub fn extract_citation_ids(markdown: &str) -> Vec<String> {
    if !markdown.contains("[cite:") {
        return Vec::new();
    }
    citation_ids(&normalize_knowstar_markdown(markdown))
}

fn citation_ids(pre: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    visit_citations(pre, |_, _, id, _| {
        if seen.insert(id.to_owned()) {
            ids.push(id.to_owned());
        }
    });
    ids
}

// Keep extraction, normalization and verification on the same Markdown scan.
// Offsets are UTF-8 byte offsets into the original string.
fn visit_citations(pre: &str, visit: impl FnMut(usize, usize, &str, Option<&str>)) {
    visit_markers(pre, false, visit);
}

fn visit_markers(
    pre: &str, document: bool,
    mut visit: impl FnMut(usize, usize, &str, Option<&str>),
) {
    if !pre.contains("[cite:") && !(document && pre.contains("[chunk:")) {
        return;
    }
    let mut offset = 0;
    let mut lines = pre
        .split('\n')
        .map(|line| {
            let start = offset;
            offset += line.len() + 1;
            (start, line)
        })
        .peekable();
    let mut prev_blank = true;
    let mut in_list = false;
    let mut in_display_math = false;
    let mut display_math_standalone = false;

    while let Some((start, line)) = lines.next() {
        let trimmed = line.trim_start();

        if in_display_math {
            if display_math_standalone {
                if line.trim() == "$$" {
                    in_display_math = false;
                    display_math_standalone = false;
                }
                prev_blank = false;
                continue;
            }
            in_display_math = visit_line_citations(line, start, true, document, &mut visit);
            prev_blank = !in_display_math && line.trim().is_empty();
            continue;
        }

        if let Some((fence_ch, fence_len)) = parse_fence_open(trimmed) {
            if line.len() == trimmed.len() {
                in_list = false;
            }
            for (_, next) in lines.by_ref() {
                if is_fence_close(next.trim_start(), fence_ch, fence_len) {
                    break;
                }
            }
            prev_blank = false;
            continue;
        }
        // An indented list item after a blank line can still be prose.
        if prev_blank
            && (line.starts_with("    ") || line.starts_with('\t'))
            && !(in_list && starts_with_list_marker(trimmed))
        {
            while lines
                .next_if(|(_, next)| {
                    next.trim().is_empty() || next.starts_with("    ") || next.starts_with('\t')
                })
                .is_some()
            {}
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
                continue;
            }
        }
        visit_line_citations(line, start, false, document, &mut visit);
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
    }
}

fn visit_line_citations(
    line: &str,
    start: usize,
    start_in_display_math: bool,
    document: bool,
    visit: &mut impl FnMut(usize, usize, &str, Option<&str>),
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
                    && let Some((consumed, _double, id, label)) = parse_cite_token(line, i, document)
                {
                    visit(start + i, start + i + consumed, id, label);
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

/// Notes can combine several chat turns. The renderer has one navigation
/// target per chunk, so retain the first cited page if the live range allows it.
pub(crate) fn resolve_note_citations(
    conn: &Connection,
    markdown: &str,
) -> AppResult<Vec<ResolvedChunk>> {
    let pre = normalize_knowstar_markdown(markdown);
    let mut pages = HashMap::new();
    let mut ids = Vec::new();
    visit_citations(&pre, |_, _, id, label| {
        if let std::collections::hash_map::Entry::Vacant(entry) = pages.entry(id.to_owned()) {
            let page = label
                .and_then(|s| s.strip_prefix("p."))
                .and_then(|p| p.parse::<i32>().ok());
            entry.insert(page);
            ids.push(id.to_owned());
        }
    });
    let mut chunks = tasks::chunks_resolve(conn, &ids)?;
    for c in &mut chunks {
        if let Some(&Some(page)) = pages.get(&c.chunk_id)
            && page > 0
            && (c.page_start..=c.page_end).contains(&page)
        {
            c.page_start = page;
            c.page_end = page;
        }
    }
    Ok(chunks)
}

pub fn resolve_and_serialize_citations(
    conn: &Connection,
    markdown: &str,
) -> AppResult<(Vec<ResolvedChunk>, String)> {
    let resolved = tasks::chunks_resolve(conn, &extract_citation_ids(markdown))?;
    let json = serde_json::to_string(&resolved)?;
    Ok((resolved, json))
}

/// Only resolve source IDs supplied by the caller for this turn. The renderer
/// can re-resolve IDs in Markdown, so filtering only the metadata isn't enough.
pub(super) fn finalize_citations(
    conn: &Connection,
    markdown: &str,
    allowed_ids: &[String],
    target_page: Option<i32>,
    out_lang: &str,
) -> (String, Vec<ResolvedChunk>, String) {
    finalize_citations_by_page(conn, markdown, allowed_ids, |_| target_page, out_lang)
}

pub(super) fn finalize_citations_by_page(
    conn: &Connection,
    markdown: &str,
    allowed_ids: &[String],
    page_for: impl Fn(&str) -> Option<i32>,
    out_lang: &str,
) -> (String, Vec<ResolvedChunk>, String) {
    let mut ids = citation_ids(markdown);
    if ids.is_empty() {
        return (markdown.to_owned(), Vec::new(), "[]".to_owned());
    }
    let allowed: HashSet<_> = allowed_ids.iter().collect();
    ids.retain(|id| allowed.contains(id));
    let mut resolved = tasks::chunks_resolve(conn, &ids).unwrap_or_else(|err| {
        log::warn!(
            "Tutor citation lookup failed, leaving references unverified: {}",
            err.code
        );
        Vec::new()
    });
    // A reader question may mix exact page slices with related passages.
    // Only trust a slice if its source still covers that physical page.
    resolved.retain_mut(|chunk| {
        if let Some(page) = page_for(&chunk.chunk_id) {
            if !(chunk.page_start..=chunk.page_end).contains(&page) {
                return false;
            }
            chunk.page_start = page;
            chunk.page_end = page;
        }
        true
    });
    let pages = resolved
        .iter()
        .map(|c| (c.chunk_id.as_str(), c.page_start.max(1)))
        .collect();
    let body = align_citation_pages(markdown, &pages, out_lang);
    let json = serde_json::to_string(&resolved).expect("serializable citation metadata");
    (body, resolved, json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rewrite_prose_even_when_the_literal_uses_the_same_id() {
        let pages = HashMap::from([("a", 20)]);
        let literal = concat!(
            "例子 \x60[cite:a]\x60 $[[cite:a|p.19]]$\n",
            "$$\n[[cite:a|p.19]]\n$$\n",
            "~~~txt\n[cite:a]\n~~~\n\n",
            "    [[cite:a|p.19]]\n\n",
        );
        let text = format!("{literal}正文 [cite:a] [[cite:b|p.1]]");
        let expected = format!("{literal}正文 [[cite:a|p.20]] 〔出处未核实〕");
        assert_eq!(align_citation_pages(&text, &pages, "zh-CN"), expected);
        assert_eq!(extract_citation_ids(&expected), ["a"]);
    }

    #[test]
    fn database_failure_never_leaves_autoresolvable_links() {
        let conn = Connection::open_in_memory().unwrap();
        let (text, resolved, json) = finalize_citations(
            &conn,
            "Hello [[cite:key|p.1]]",
            &["key".into()],
            None,
            "en-US",
        );
        assert_eq!(text, "Hello (unverified source)");
        assert!(resolved.is_empty());
        assert_eq!(json, "[]");
    }

    #[test]
    fn unclosed_backticks_do_not_swallow_following_citations() {
        let single_unclosed =
            "Note an unmatched `backtick before [cite:c1|p.2] and [[cite:c2|p.3]].";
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
