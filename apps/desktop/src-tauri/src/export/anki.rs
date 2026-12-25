use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use pulldown_cmark::{CowStr, Event as MdEvent, Options as MdOptions, Parser as MdParser, Tag as MdTag, TagEnd as MdTagEnd};
use rusqlite::{Connection, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::settings::get_settings;
use crate::state::AppState;
use crate::tasks::repo::extract_citation_chunk_ids;
use crate::tasks::{ResolvedChunk, chunks_resolve};

use super::preprocess::preprocess_anki_card_pair;
use super::{atomic_write_bytes, ensure_output_parent_dir};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnkiExportFormat {
    Apkg,
    Csv,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportAnkiRequest {
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub material_id: Option<String>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub kp_id: Option<String>,
    #[serde(default)]
    pub card_ids: Option<Vec<String>>,
    pub format: AnkiExportFormat,
    pub output_path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub deck_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExportAnkiResult {
    pub output_path: String,
    pub format: AnkiExportFormat,
    pub card_count: usize,
    pub bytes_written: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnkiApkgCard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<String>,
}

const KNOWSTAR_CARD_STYLESHEET: &str = "\
.card {\n  font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", \"Noto Sans SC\", \"Microsoft YaHei\", sans-serif;\n  font-size: 16px;\n  line-height: 1.6;\n  text-align: left;\n  color: #1e293b;\n  background-color: #ffffff;\n  padding: 16px;\n}\n\
.nightMode .card {\n  color: #e2e8f0;\n  background-color: #0f172a;\n}\n\
pre, code {\n  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;\n  background: rgba(148, 163, 184, 0.15);\n  border-radius: 4px;\n  padding: 2px 4px;\n}\n\
blockquote {\n  border-left: 3px solid #6366f1;\n  margin: 8px 0;\n  padding-left: 12px;\n  color: #475569;\n}\n\
table {\n  border-collapse: collapse;\n  width: 100%;\n  margin-top: 8px;\n  font-size: 13px;\n}\n\
th, td {\n  border: 1px solid rgba(148, 163, 184, 0.35);\n  padding: 4px 8px;\n  text-align: left;\n}\n";

/// Deterministic positive 31-bit Anki identifier derived from SHA-256.
pub fn stable_anki_id(seed: &str) -> i64 {
    let digest = Sha256::digest(seed.as_bytes());
    let raw = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    i64::from((raw & 0x3FFF_FFFF) | 0x4000_0000)
}

fn leading_indent_cols(line: &str) -> (usize, &str) {
    let mut cols = 0usize;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => cols += 1,
            '\t' => cols += 4 - (cols % 4),
            _ => return (cols, &line[idx..]),
        }
    }
    (cols, "")
}

fn is_atx_heading_or_rule(rel_cols: usize, rest: &str) -> bool {
    if rel_cols > 3 {
        return false;
    }
    let stripped = rest.trim_end_matches(['\r', '\n']);
    if stripped.is_empty() {
        return false;
    }
    if stripped.starts_with('#') {
        let hashes = stripped.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes)
            && (hashes == stripped.len() || matches!(stripped.as_bytes()[hashes], b' ' | b'\t'))
        {
            return true;
        }
    }
    let mut rule_ch: Option<char> = None;
    let mut count = 0usize;
    for ch in stripped.chars() {
        if ch == ' ' || ch == '\t' {
            continue;
        }
        if !matches!(ch, '-' | '_' | '*') {
            return false;
        }
        if let Some(expected) = rule_ch {
            if ch != expected {
                return false;
            }
        } else {
            rule_ch = Some(ch);
        }
        count += 1;
    }
    count >= 3
}

fn parse_list_marker(cols: usize, rest: &str) -> Option<(usize, bool)> {
    let stripped = rest.trim_end_matches(['\r', '\n']);
    if stripped.is_empty() {
        return None;
    }
    let bytes = stripped.as_bytes();
    let mut marker_len = 0usize;
    if matches!(bytes[0], b'-' | b'+' | b'*') {
        if bytes.len() == 1 || matches!(bytes[1], b' ' | b'\t') {
            marker_len = 1;
        }
    } else if bytes[0].is_ascii_digit() {
        let digits = bytes
            .iter()
            .take(9)
            .take_while(|b| b.is_ascii_digit())
            .count();
        if digits >= 1
            && digits < bytes.len()
            && matches!(bytes[digits], b'.' | b')')
            && (digits + 1 == bytes.len() || matches!(bytes[digits + 1], b' ' | b'\t'))
        {
            marker_len = digits + 1;
        }
    }
    if marker_len == 0 {
        return None;
    }

    let mut pos = marker_len;
    let mut ws_cols = 0usize;
    let mut col = cols + marker_len;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        if bytes[pos] == b' ' {
            ws_cols += 1;
            col += 1;
        } else {
            let step = 4 - (col % 4);
            ws_cols += step;
            col += step;
        }
        pos += 1;
    }

    if pos == bytes.len() {
        Some((cols + marker_len + 1, false))
    } else if ws_cols >= 5 {
        Some((cols + marker_len + 1, true))
    } else {
        Some((cols + marker_len + ws_cols, false))
    }
}

fn split_lines_keep_ends(raw: &str) -> Vec<&str> {
    if raw.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' || (bytes[i] == b'\r' && i + 1 == bytes.len()) {
            out.push(&raw[start..=i]);
            start = i + 1;
        }
        i += 1;
    }
    if start < bytes.len() {
        out.push(&raw[start..]);
    }
    out
}

fn partition_markdown_code_blocks(raw: &str) -> Vec<(bool, String)> {
    let lines = split_lines_keep_ends(raw);
    let mut segments: Vec<(bool, String)> = Vec::new();
    let mut prose_buf = String::new();
    let mut fence_buf = String::new();
    let mut indented_buf = String::new();
    let mut indented_blank_buf = String::new();
    let mut list_stack: Vec<usize> = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;
    let mut in_indented = false;
    let mut can_start_indented = true;

    for line in lines {
        let (cols, after_ws) = leading_indent_cols(line);
        let is_blank = after_ws.trim_matches(['\r', '\n']).is_empty();
        let mut active_indent = list_stack.last().copied().unwrap_or(0);

        if let Some((fc, flen)) = in_fence {
            fence_buf.push_str(line);
            if cols <= active_indent + 3 {
                let content = after_ws.trim_end_matches(['\r', '\n']);
                let run = content.chars().take_while(|&c| c == fc).count();
                if run >= flen && content[run..].trim_matches([' ', '\t']).is_empty() {
                    segments.push((true, std::mem::take(&mut fence_buf)));
                    in_fence = None;
                    can_start_indented = true;
                }
            }
            continue;
        }

        if in_indented {
            if is_blank {
                indented_blank_buf.push_str(line);
                continue;
            }
            if cols >= active_indent + 4 {
                if !indented_blank_buf.is_empty() {
                    indented_buf.push_str(&indented_blank_buf);
                    indented_blank_buf.clear();
                }
                indented_buf.push_str(line);
                continue;
            }
            segments.push((true, std::mem::take(&mut indented_buf)));
            in_indented = false;
            if !indented_blank_buf.is_empty() {
                prose_buf.push_str(&indented_blank_buf);
                indented_blank_buf.clear();
                can_start_indented = true;
            }
        }

        if !is_blank && can_start_indented {
            while list_stack.last().is_some_and(|&top| cols < top) {
                list_stack.pop();
            }
            active_indent = list_stack.last().copied().unwrap_or(0);
        }

        if !is_blank && cols >= active_indent + 4 && can_start_indented {
            if !prose_buf.is_empty() {
                segments.push((false, std::mem::take(&mut prose_buf)));
            }
            in_indented = true;
            indented_buf.push_str(line);
            continue;
        }

        if !is_blank && cols <= active_indent + 3 {
            if let Some(first) = after_ws.chars().next()
                && (first == '`' || first == '~')
            {
                let content = after_ws.trim_end_matches(['\r', '\n']);
                let run = content.chars().take_while(|&c| c == first).count();
                let info = &content[run..];
                if run >= 3 && (first == '~' || !info.contains('`')) {
                    if !prose_buf.is_empty() {
                        segments.push((false, std::mem::take(&mut prose_buf)));
                    }
                    in_fence = Some((first, run));
                    fence_buf.push_str(line);
                    can_start_indented = false;
                    continue;
                }
            }

            let rel_cols = cols.saturating_sub(active_indent);
            if is_atx_heading_or_rule(rel_cols, after_ws) {
                while list_stack.last().is_some_and(|&top| cols < top) {
                    list_stack.pop();
                }
                prose_buf.push_str(line);
                can_start_indented = true;
                continue;
            }

            if let Some((content_indent, starts_code)) = parse_list_marker(cols, after_ws) {
                while list_stack.last().is_some_and(|&top| cols < top) {
                    list_stack.pop();
                }
                list_stack.push(content_indent);
                if starts_code {
                    if !prose_buf.is_empty() {
                        segments.push((false, std::mem::take(&mut prose_buf)));
                    }
                    segments.push((true, line.to_string()));
                    can_start_indented = true;
                } else {
                    prose_buf.push_str(line);
                    can_start_indented = false;
                }
                continue;
            }
        }

        prose_buf.push_str(line);
        can_start_indented = is_blank;
    }

    if !fence_buf.is_empty() {
        segments.push((true, fence_buf));
    }
    if !indented_buf.is_empty() {
        segments.push((true, indented_buf));
    }
    if !indented_blank_buf.is_empty() {
        prose_buf.push_str(&indented_blank_buf);
    }
    if !prose_buf.is_empty() {
        segments.push((false, prose_buf));
    }
    segments
}

fn find_closing_backtick_run(text: &str, start: usize, tick_count: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut run = 0usize;
            while i + run < bytes.len() && bytes[i + run] == b'`' {
                run += 1;
            }
            if run == tick_count {
                return Some(i + run);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn split_inline_backtick_spans(segment: &str) -> Vec<(bool, &str)> {
    let mut parts = Vec::new();
    let bytes = segment.as_bytes();
    let mut prose_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut run = 0usize;
            while i + run < bytes.len() && bytes[i + run] == b'`' {
                run += 1;
            }
            if let Some(close_end) = find_closing_backtick_run(segment, i + run, run) {
                let span = &segment[i..close_end];
                if !span.contains("\n\n") && !span.contains("\r\n\r\n") {
                    if i > prose_start {
                        parts.push((false, &segment[prose_start..i]));
                    }
                    parts.push((true, span));
                    i = close_end;
                    prose_start = i;
                    continue;
                }
            }
            i += run;
        } else {
            i += 1;
        }
    }
    if prose_start < bytes.len() {
        parts.push((false, &segment[prose_start..]));
    }
    parts
}

fn is_empty_sources_only_line(line: &str) -> bool {
    let trimmed = line.trim_matches([' ', '\t', '\r', '\n']);
    let Some(rest) = trimmed
        .strip_suffix(':')
        .or_else(|| trimmed.strip_suffix('：'))
    else {
        return false;
    };
    let head = rest.trim_matches([' ', '\t']);
    head.eq_ignore_ascii_case("source")
        || head.eq_ignore_ascii_case("sources")
        || head == "依据"
        || head == "参考依据"
}

fn clean_prose_cite_slice(slice: &str) -> String {
    // 1. Replace `[[cite:id|label]]` -> `[label]` and `[[cite:id]]` -> `""`.
    let mut step1 = String::with_capacity(slice.len());
    let bytes = slice.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if slice[idx..].starts_with("[[cite:")
            && let Some(rel_end) = slice[idx + 7..].find("]]")
        {
            let inner = &slice[idx + 7..idx + 7 + rel_end];
            if !inner.contains('\n') && !inner.contains(']') {
                let id_part = inner.split('|').next().unwrap_or("");
                if !id_part.is_empty() {
                    if let Some((_, raw_label)) = inner.split_once('|') {
                        let label = raw_label.trim();
                        if !label.is_empty() {
                            step1.push('[');
                            step1.push_str(label);
                            step1.push(']');
                        }
                    }
                    idx += 7 + rel_end + 2;
                    continue;
                }
            }
        }
        let ch = slice[idx..].chars().next().unwrap();
        step1.push(ch);
        idx += ch.len_utf8();
    }

    // 2. Drop empty `Sources:` / `依据:` lines (matching `(?m)^[ \t]*(?:sources?|依据|参考依据)\s*[:：]\s*$`).
    let mut step2 = String::with_capacity(step1.len());
    for line in split_lines_keep_ends(&step1) {
        if is_empty_sources_only_line(line) {
            if line.ends_with("\r\n") {
                step2.push_str("\r\n");
            } else if line.ends_with('\n') {
                step2.push('\n');
            }
        } else {
            step2.push_str(line);
        }
    }

    // 3. Collapse horizontal whitespace `[ \t]+` immediately before `[.,;:!?]`.
    let mut step3 = String::with_capacity(step2.len());
    let s2_bytes = step2.as_bytes();
    let mut j = 0usize;
    while j < s2_bytes.len() {
        if matches!(s2_bytes[j], b' ' | b'\t') {
            let ws_start = j;
            while j < s2_bytes.len() && matches!(s2_bytes[j], b' ' | b'\t') {
                j += 1;
            }
            if j < s2_bytes.len() && matches!(s2_bytes[j], b'.' | b',' | b';' | b':' | b'!' | b'?') {
                // Drop horizontal whitespace before punctuation (unless it is leading line indentation before e.g. `:`).
                let at_line_start = ws_start == 0 || s2_bytes[ws_start - 1] == b'\n';
                if at_line_start {
                    step3.push_str(&step2[ws_start..j]);
                }
            } else {
                step3.push_str(&step2[ws_start..j]);
            }
            continue;
        }
        let ch = step2[j..].chars().next().unwrap();
        step3.push(ch);
        j += ch.len_utf8();
    }

    // 4. Collapse 3+ consecutive newlines into `\n\n`.
    let normalized = step3.replace("\r\n", "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut nl_run = 0usize;
    for ch in normalized.chars() {
        if ch == '\n' {
            nl_run += 1;
            if nl_run <= 2 {
                out.push('\n');
            }
        } else {
            nl_run = 0;
            out.push(ch);
        }
    }
    out
}

/// Strips raw `[[cite:...]]` tokens and dangling `Sources:` headers while preserving
/// fenced code blocks, 4-space indented code blocks, list indentation, and inline backtick code spans.
pub fn strip_raw_cite_tokens(raw: &str) -> String {
    let segments = partition_markdown_code_blocks(raw);
    let mut rendered = String::with_capacity(raw.len());
    for (is_code, seg) in segments {
        if is_code {
            rendered.push_str(&seg);
        } else {
            for (is_inline_code, sub) in split_inline_backtick_spans(&seg) {
                if is_inline_code {
                    rendered.push_str(sub);
                } else {
                    rendered.push_str(&clean_prose_cite_slice(sub));
                }
            }
        }
    }
    rendered
        .trim_start_matches(['\r', '\n'])
        .trim_end()
        .to_string()
}

fn html_escape_str(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn protect_latex_math_in_prose(prose: &str, prefix: &str, vault: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(prose.len());
    let bytes = prose.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'$' {
            out.push_str("\\$");
            i += 2;
            continue;
        }

        // Display math `$$...$$`
        if i + 1 < bytes.len() && bytes[i] == b'$' && bytes[i + 1] == b'$' {
            let mut close = None;
            let mut k = i + 2;
            while k + 1 < bytes.len() {
                if bytes[k] == b'\\' {
                    k += 2;
                    continue;
                }
                if bytes[k] == b'$' && bytes[k + 1] == b'$' {
                    close = Some(k);
                    break;
                }
                k += 1;
            }
            if let Some(end_pos) = close
                && end_pos > i + 2
            {
                let token_idx = vault.len();
                vault.push(prose[i..end_pos + 2].to_string());
                out.push_str(prefix);
                out.push_str(&token_idx.to_string());
                out.push_str("END");
                i = end_pos + 2;
                continue;
            }
        }

        // Inline math `$...$` (non-empty, not starting/ending with space/newline, not crossing blank line)
        if bytes[i] == b'$' && (i + 1 < bytes.len() && bytes[i + 1] != b'$') {
            let next_ch = prose[i + 1..].chars().next().unwrap_or(' ');
            if !next_ch.is_whitespace() {
                let mut close = None;
                let mut k = i + 1;
                while k < bytes.len() {
                    if bytes[k] == b'\\' {
                        k += 2;
                        continue;
                    }
                    if prose[k..].starts_with("\n\n") || prose[k..].starts_with("\r\n\r\n") {
                        break;
                    }
                    if bytes[k] == b'$' && (k + 1 >= bytes.len() || bytes[k + 1] != b'$') {
                        let prev_ch = prose[..k].chars().next_back().unwrap_or(' ');
                        let after_digit = k + 1 < bytes.len() && bytes[k + 1].is_ascii_digit();
                        if !prev_ch.is_whitespace() && !after_digit {
                            close = Some(k);
                            break;
                        }
                    }
                    k += 1;
                }
                if let Some(end_pos) = close {
                    let token_idx = vault.len();
                    vault.push(prose[i..=end_pos].to_string());
                    out.push_str(prefix);
                    out.push_str(&token_idx.to_string());
                    out.push_str("END");
                    i = end_pos + 1;
                    continue;
                }
            }
        }

        let ch = prose[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Renders card Markdown into safe Anki HTML:
/// - Strips residual `[[cite:...]]` tokens outside code blocks/spans
/// - Protects `$...$` and `$$...$$` LaTeX math from `<em>`/backslash mangling
/// - Escapes raw HTML tags (`<script>` -> `&lt;script&gt;`)
/// - Converts soft line breaks into `<br>\n`
pub fn render_anki_card_html(raw: &str) -> String {
    let cleaned = strip_raw_cite_tokens(raw);
    if cleaned.is_empty() {
        return String::new();
    }

    let mut prefix = String::from("KSMATHSPAN");
    while cleaned.contains(&prefix) {
        prefix.push('X');
    }

    let mut math_vault: Vec<String> = Vec::new();
    let mut protected = String::with_capacity(cleaned.len());
    for (is_code, seg) in partition_markdown_code_blocks(&cleaned) {
        if is_code {
            protected.push_str(&seg);
        } else {
            for (is_inline_code, sub) in split_inline_backtick_spans(&seg) {
                if is_inline_code {
                    protected.push_str(sub);
                } else {
                    protected.push_str(&protect_latex_math_in_prose(sub, &prefix, &mut math_vault));
                }
            }
        }
    }

    let opts = MdOptions::ENABLE_TABLES | MdOptions::ENABLE_STRIKETHROUGH;
    let parser = MdParser::new_ext(&protected, opts);
    let mut in_raw_html_block = false;
    let mut mapped_events: Vec<MdEvent<'_>> = Vec::new();

    for ev in parser {
        match ev {
            MdEvent::Start(MdTag::HtmlBlock) => {
                in_raw_html_block = true;
                mapped_events.push(MdEvent::Start(MdTag::Paragraph));
            }
            MdEvent::End(MdTagEnd::HtmlBlock) => {
                in_raw_html_block = false;
                mapped_events.push(MdEvent::End(MdTagEnd::Paragraph));
            }
            MdEvent::Html(h) => {
                let text = if in_raw_html_block {
                    h.trim_end_matches(['\r', '\n']).to_string()
                } else {
                    h.into_string()
                };
                mapped_events.push(MdEvent::Text(CowStr::Boxed(text.into_boxed_str())));
            }
            MdEvent::InlineHtml(h) => {
                mapped_events.push(MdEvent::Text(h));
            }
            MdEvent::SoftBreak => {
                mapped_events.push(MdEvent::Html(CowStr::Borrowed("<br>\n")));
            }
            other => mapped_events.push(other),
        }
    }

    let mut html_out = String::with_capacity(protected.len() + 64);
    pulldown_cmark::html::push_html(&mut html_out, mapped_events.into_iter());

    if !math_vault.is_empty() {
        for (idx, latex) in math_vault.iter().enumerate() {
            let placeholder = format!("{prefix}{idx}END");
            let escaped_latex = html_escape_str(latex);
            html_out = html_out.replace(&placeholder, &escaped_latex);
        }
    }

    html_out
}

const ANKI_BASE91_ALPHABET: &[u8; 91] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!#$%&()*+,-./:;<=>?@[]^_`{|}~";

fn anki_guid_for(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            hasher.update(b"__");
        }
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let mut val = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    if val == 0 {
        return "a".to_string();
    }
    let mut chars = Vec::with_capacity(10);
    while val > 0 {
        let rem = (val % 91) as usize;
        chars.push(ANKI_BASE91_ALPHABET[rem] as char);
        val /= 91;
    }
    chars.reverse();
    chars.into_iter().collect()
}

fn strip_html_tags_for_sfld(html_in: &str) -> String {
    let mut raw_txt = String::with_capacity(html_in.len());
    let mut in_tag = false;
    for ch in html_in.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                raw_txt.push(' ');
            }
            _ if !in_tag => raw_txt.push(ch),
            _ => {}
        }
    }
    let unescaped = raw_txt
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    unescaped.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn compute_anki_csum(sfld: &str) -> i64 {
    let digest = Sha1::digest(sfld.as_bytes());
    i64::from(u32::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3],
    ]))
}

fn init_anki2_schema(conn: &Connection) -> AppResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         PRAGMA synchronous = OFF;
         CREATE TABLE col (
             id integer primary key,
             crt integer not null,
             mod integer not null,
             scm integer not null,
             ver integer not null,
             dty integer not null,
             usn integer not null,
             ls integer not null,
             conf text not null,
             models text not null,
             decks text not null,
             dconf text not null,
             tags text not null
         );
         CREATE TABLE notes (
             id integer primary key,
             guid text not null,
             mid integer not null,
             mod integer not null,
             usn integer not null,
             tags text not null,
             flds text not null,
             sfld integer not null,
             csum integer not null,
             flags integer not null,
             data text not null
         );
         CREATE TABLE cards (
             id integer primary key,
             nid integer not null,
             did integer not null,
             ord integer not null,
             mod integer not null,
             usn integer not null,
             type integer not null,
             queue integer not null,
             due integer not null,
             ivl integer not null,
             factor integer not null,
             reps integer not null,
             lapses integer not null,
             left integer not null,
             odue integer not null,
             odid integer not null,
             flags integer not null,
             data text not null
         );
         CREATE TABLE revlog (
             id integer primary key,
             cid integer not null,
             usn integer not null,
             ease integer not null,
             ivl integer not null,
             lastIvl integer not null,
             factor integer not null,
             time integer not null,
             type integer not null
         );
         CREATE TABLE graves (
             usn integer not null,
             oid integer not null,
             type integer not null
         );
         CREATE INDEX ix_notes_usn ON notes (usn);
         CREATE INDEX ix_cards_usn ON cards (usn);
         CREATE INDEX ix_revlog_usn ON revlog (usn);
         CREATE INDEX ix_cards_nid ON cards (nid);
         CREATE INDEX ix_cards_sched ON cards (did, queue, due);
         CREATE INDEX ix_revlog_cid ON revlog (cid);
         CREATE INDEX ix_notes_csum ON notes (csum);",
    )
    .map_err(|e| AppError::export_failed(format!("Failed to initialize Anki SQLite schema: {e}")))
}

fn build_anki_col_metadata(
    model_id: i64,
    default_deck_id: i64,
    decks_used: &BTreeMap<i64, String>,
    now_sec: i64,
) -> AppResult<(String, String, String, String)> {
    let conf = serde_json::json!({
        "activeDecks": [1],
        "addToCur": true,
        "collapseTime": 1200,
        "curDeck": default_deck_id,
        "curModel": model_id.to_string(),
        "dueCounts": true,
        "estTimes": true,
        "newBury": true,
        "newSpread": 0,
        "nextPos": 1,
        "sortBackwards": false,
        "sortType": "noteFld",
        "timeLim": 0
    });

    let model_entry = serde_json::json!({
        "id": model_id,
        "name": "KnowStar Basic",
        "type": 0,
        "mod": now_sec,
        "usn": -1,
        "sortf": 0,
        "did": default_deck_id,
        "tmpls": [{
            "name": "Card 1",
            "ord": 0,
            "qfmt": "<div class=\"ks-card ks-front\">{{Front}}</div>",
            "afmt": "<div class=\"ks-card ks-front\">{{Front}}</div><hr id=\"answer\"><div class=\"ks-card ks-back\">{{Back}}</div>",
            "bqfmt": "",
            "bafmt": "",
            "did": serde_json::Value::Null,
            "bfont": "",
            "bsize": 0
        }],
        "flds": [
            {
                "name": "Front",
                "ord": 0,
                "sticky": false,
                "rtl": false,
                "font": "Arial",
                "size": 20,
                "media": []
            },
            {
                "name": "Back",
                "ord": 1,
                "sticky": false,
                "rtl": false,
                "font": "Arial",
                "size": 20,
                "media": []
            }
        ],
        "css": KNOWSTAR_CARD_STYLESHEET,
        "latexPre": "\\documentclass[12pt]{article}\n\\special{papersize=3in,5in}\n\\usepackage[utf8]{inputenc}\n\\usepackage{amssymb,amsmath}\n\\pagestyle{empty}\n\\setlength{\\parindent}{0in}\n\\begin{document}\n",
        "latexPost": "\\end{document}",
        "latexsvg": false,
        "req": [[0, "any", [0]]],
        "tags": [],
        "vers": []
    });
    let mut models_map = serde_json::Map::new();
    models_map.insert(model_id.to_string(), model_entry);

    let make_deck_obj = |did: i64, name: &str| {
        serde_json::json!({
            "id": did,
            "name": name,
            "mod": now_sec,
            "usn": -1,
            "lrnToday": [0, 0],
            "revToday": [0, 0],
            "newToday": [0, 0],
            "timeToday": [0, 0],
            "collapsed": false,
            "browserCollapsed": false,
            "desc": "",
            "dyn": 0,
            "conf": 1,
            "extendNew": 10,
            "extendRev": 50
        })
    };
    let mut decks_map = serde_json::Map::new();
    decks_map.insert("1".to_string(), make_deck_obj(1, "Default"));
    for (&did, dname) in decks_used {
        decks_map.insert(did.to_string(), make_deck_obj(did, dname));
    }

    let dconf = serde_json::json!({
        "1": {
            "id": 1,
            "name": "Default",
            "mod": 0,
            "usn": 0,
            "maxTaken": 60,
            "autoplay": true,
            "timer": 0,
            "replayq": true,
            "new": {
                "bury": false,
                "delays": [1.0, 10.0],
                "initialFactor": 2500,
                "ints": [1, 4, 0],
                "order": 1,
                "perDay": 20
            },
            "rev": {
                "bury": false,
                "ease4": 1.3,
                "ivlFct": 1.0,
                "maxIvl": 36500,
                "perDay": 200,
                "hardFactor": 1.2
            },
            "lapse": {
                "delays": [10.0],
                "leechAction": 1,
                "leechFails": 8,
                "minInt": 1,
                "mult": 0.0
            },
            "dyn": false
        }
    });

    Ok((
        serde_json::to_string(&conf)?,
        serde_json::Value::Object(models_map).to_string(),
        serde_json::Value::Object(decks_map).to_string(),
        serde_json::to_string(&dconf)?,
    ))
}

fn write_apkg_archive_with_hook<F>(
    title: &str,
    cards: &[AnkiApkgCard],
    output_path: &Path,
    after_zip_hook: F,
) -> AppResult<(usize, u64)>
where
    F: FnOnce(&Path) -> AppResult<()>,
{
    let raw_out = output_path.as_os_str();
    if raw_out.is_empty() || output_path.to_string_lossy().trim().is_empty() {
        return Err(AppError::invalid_input("output_path must be a non-empty string"));
    }
    if output_path.exists() && output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "output_path must be a .apkg file path, not a directory: {}",
            output_path.display()
        )));
    }
    let has_apkg_ext = output_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("apkg"));
    if !has_apkg_ext {
        return Err(AppError::invalid_input(
            "output_path must have a .apkg extension",
        ));
    }
    if cards.is_empty() {
        return Err(AppError::invalid_input("cards must be a non-empty array"));
    }

    let fallback_deck_title = {
        let t = title.trim();
        if t.is_empty() {
            "KnowStar Study Deck"
        } else {
            t
        }
    };
    let model_id = stable_anki_id("knowstar.anki.model.v1");

    struct PreparedAnkiRow {
        deck_id: i64,
        guid: String,
        tags_col: String,
        flds: String,
        sfld: String,
        csum: i64,
    }

    let mut decks_used: BTreeMap<i64, String> = BTreeMap::new();
    let mut seen_guids: HashSet<String> = HashSet::with_capacity(cards.len());
    let mut dup_counters: HashMap<(String, String), usize> = HashMap::new();
    let mut prepared_rows: Vec<PreparedAnkiRow> = Vec::with_capacity(cards.len());

    for (idx, card) in cards.iter().enumerate() {
        if card.front.trim().is_empty() {
            return Err(AppError::invalid_input(format!(
                "cards[{idx}].front must be a non-empty string"
            )));
        }
        if card.back.trim().is_empty() {
            return Err(AppError::invalid_input(format!(
                "cards[{idx}].back must be a non-empty string"
            )));
        }

        let front_html = render_anki_card_html(&card.front);
        let back_html = render_anki_card_html(&card.back);
        if front_html.trim().is_empty() && back_html.trim().is_empty() {
            continue;
        }

        let deck_name = card
            .deck
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_deck_title);
        let deck_id = stable_anki_id(&format!("knowstar.deck.{deck_name}"));
        decks_used
            .entry(deck_id)
            .or_insert_with(|| deck_name.to_string());

        let sanitized_tags = sanitize_anki_tags(&card.tags);
        let tags_col = if sanitized_tags.is_empty() {
            String::new()
        } else {
            format!(" {} ", sanitized_tags.join(" "))
        };

        let explicit_id = card
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut guid = match explicit_id {
            Some(cid) => anki_guid_for(&[&front_html, &back_html, cid]),
            None => anki_guid_for(&[&front_html, &back_html]),
        };
        let pair_key = (front_html.clone(), back_html.clone());
        while seen_guids.contains(&guid) {
            let occ = dup_counters.entry(pair_key.clone()).or_insert(0);
            *occ += 1;
            let dup_seed = format!("dup#{}", *occ);
            guid = anki_guid_for(&[&front_html, &back_html, &dup_seed]);
        }
        seen_guids.insert(guid.clone());

        let sfld = strip_html_tags_for_sfld(&front_html);
        let csum = compute_anki_csum(&sfld);
        let flds = format!("{front_html}\x1f{back_html}");

        prepared_rows.push(PreparedAnkiRow {
            deck_id,
            guid,
            tags_col,
            flds,
            sfld,
            csum,
        });
    }

    if prepared_rows.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    let default_deck_id = prepared_rows[0].deck_id;
    let now_ms = now_millis().max(1_700_000_000_000);
    let now_sec = now_ms / 1000;

    let sqlite_tmp_dir = tempfile::tempdir().map_err(|e| {
        AppError::export_failed(format!("Failed to create Anki temp directory: {e}"))
    })?;
    let sqlite_db_path = sqlite_tmp_dir.path().join("collection.anki2");
    {
        let mut conn = Connection::open(&sqlite_db_path).map_err(|e| {
            AppError::export_failed(format!("Failed to open temporary Anki SQLite DB: {e}"))
        })?;
        init_anki2_schema(&conn)?;
        let (conf_json, models_json, decks_json, dconf_json) =
            build_anki_col_metadata(model_id, default_deck_id, &decks_used, now_sec)?;

        let tx = conn.transaction().map_err(|e| {
            AppError::export_failed(format!("Failed to begin Anki SQLite transaction: {e}"))
        })?;
        tx.execute(
            "INSERT INTO col (id, crt, mod, scm, ver, dty, usn, ls, conf, models, decks, dconf, tags)
             VALUES (1, ?1, ?2, ?2, 11, 0, 0, 0, ?3, ?4, ?5, ?6, '{}')",
            params![now_sec, now_ms, conf_json, models_json, decks_json, dconf_json],
        )
        .map_err(|e| AppError::export_failed(format!("Failed to insert Anki col row: {e}")))?;

        {
            let mut note_stmt = tx
                .prepare(
                    "INSERT INTO notes (id, guid, mid, mod, usn, tags, flds, sfld, csum, flags, data)
                     VALUES (?1, ?2, ?3, ?4, -1, ?5, ?6, ?7, ?8, 0, '')",
                )
                .map_err(|e| AppError::export_failed(format!("Prepare Anki notes failed: {e}")))?;
            let mut card_stmt = tx
                .prepare(
                    "INSERT INTO cards (id, nid, did, ord, mod, usn, type, queue, due, ivl, factor, reps, lapses, left, odue, odid, flags, data)
                     VALUES (?1, ?2, ?3, 0, ?4, -1, 0, 0, ?5, 0, 0, 0, 0, 0, 0, 0, 0, '')",
                )
                .map_err(|e| AppError::export_failed(format!("Prepare Anki cards failed: {e}")))?;

            for (idx, row) in prepared_rows.iter().enumerate() {
                let note_id = now_ms + (idx as i64) * 2;
                let card_id = note_id + 1;
                let due = (idx as i64) + 1;
                note_stmt
                    .execute(params![
                        note_id,
                        row.guid,
                        model_id,
                        now_sec,
                        row.tags_col,
                        row.flds,
                        row.sfld,
                        row.csum
                    ])
                    .map_err(|e| {
                        AppError::export_failed(format!("Insert Anki note failed: {e}"))
                    })?;
                card_stmt
                    .execute(params![card_id, note_id, row.deck_id, now_sec, due])
                    .map_err(|e| {
                        AppError::export_failed(format!("Insert Anki card failed: {e}"))
                    })?;
            }
        }
        tx.commit().map_err(|e| {
            AppError::export_failed(format!("Failed to commit Anki SQLite transaction: {e}"))
        })?;
        conn.close().map_err(|(_, e)| {
            AppError::export_failed(format!("Failed to close Anki SQLite DB cleanly: {e}"))
        })?;
    }

    let parent = ensure_output_parent_dir(output_path)?;
    let stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("deck");
    let mut tmp_apkg = tempfile::Builder::new()
        .prefix(&format!(".{stem}.apkg."))
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|e| {
            AppError::export_failed(format!(
                "Failed to create temporary .apkg file in {}: {e}",
                parent.display()
            ))
        })?;

    {
        let mut zip = ZipWriter::new(tmp_apkg.as_file_mut());
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("collection.anki2", opts)
            .map_err(|e| AppError::export_failed(format!("ZIP start collection.anki2 failed: {e}")))?;
        let mut db_file = std::fs::File::open(&sqlite_db_path).map_err(|e| {
            AppError::export_failed(format!("Failed to read staged collection.anki2: {e}"))
        })?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = db_file.read(&mut buf).map_err(|e| {
                AppError::export_failed(format!("Failed while streaming collection.anki2: {e}"))
            })?;
            if n == 0 {
                break;
            }
            zip.write_all(&buf[..n]).map_err(|e| {
                AppError::export_failed(format!("Failed writing collection.anki2 to .apkg: {e}"))
            })?;
        }

        zip.start_file("media", opts)
            .map_err(|e| AppError::export_failed(format!("ZIP start media failed: {e}")))?;
        zip.write_all(b"{}")
            .map_err(|e| AppError::export_failed(format!("Failed writing media JSON to .apkg: {e}")))?;

        zip.finish()
            .map_err(|e| AppError::export_failed(format!("Failed finalizing .apkg archive: {e}")))?;
    }

    tmp_apkg.as_file_mut().flush().map_err(|e| {
        AppError::export_failed(format!(
            "Failed flushing temporary .apkg archive {}: {e}",
            output_path.display()
        ))
    })?;

    let temp_path = tmp_apkg.into_temp_path();
    after_zip_hook(&temp_path)?;
    let bytes_written = std::fs::metadata(&temp_path).map(|m| m.len()).unwrap_or(0);
    if bytes_written == 0 {
        return Err(AppError::export_failed("Failed to write non-empty Anki .apkg archive"));
    }
    temp_path.persist(output_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to persist Anki .apkg output {}: {}",
            output_path.display(),
            e.error
        ))
    })?;

    Ok((prepared_rows.len(), bytes_written))
}

/// Writes a valid Anki v2 `.apkg` archive (`collection.anki2` SQLite database + `media` JSON
/// inside a Deflate ZIP archive) directly in pure Rust with atomic temp-file replacement.
pub fn write_apkg_file(
    title: &str,
    cards: &[AnkiApkgCard],
    output_path: &Path,
) -> AppResult<(usize, u64)> {
    write_apkg_archive_with_hook(title, cards, output_path, |_| Ok(()))
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_string()
    }
}

fn sanitize_anki_tag(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut prev_ws = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                out.push('_');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn sanitize_anki_tags(raw_tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in raw_tags {
        if let Some(tag) = sanitize_anki_tag(raw) {
            let key = tag.to_lowercase();
            if seen.insert(key) {
                out.push(tag);
            }
        }
    }
    out
}

fn strip_residual_cite_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut idx = 0usize;
    let mut in_fence: Option<(char, usize)> = None;

    while idx < bytes.len() {
        let line_start = idx == 0 || bytes[idx - 1] == b'\n';
        if line_start {
            let line_end = input[idx..].find('\n').map_or(input.len(), |rel| idx + rel);
            let trimmed = input[idx..line_end].trim_start();
            if let Some((fc, flen)) = in_fence {
                out.push_str(&input[idx..line_end]);
                if line_end < input.len() {
                    out.push('\n');
                    idx = line_end + 1;
                } else {
                    idx = line_end;
                }
                let run = trimmed.bytes().take_while(|&b| b == fc as u8).count();
                if run >= flen && trimmed[run..].trim().is_empty() {
                    in_fence = None;
                }
                continue;
            }
            if let Some(first) = trimmed.chars().next()
                && (first == '`' || first == '~')
            {
                let run = trimmed.bytes().take_while(|&b| b == first as u8).count();
                let info = trimmed[run..].trim();
                if run >= 3 && (first == '~' || !info.contains('`')) {
                    in_fence = Some((first, run));
                    out.push_str(&input[idx..line_end]);
                    if line_end < input.len() {
                        out.push('\n');
                        idx = line_end + 1;
                    } else {
                        idx = line_end;
                    }
                    continue;
                }
            }
        }

        if bytes[idx] == b'`' {
            let mut ticks = 0usize;
            while idx + ticks < bytes.len() && bytes[idx + ticks] == b'`' {
                ticks += 1;
            }
            let closer = "`".repeat(ticks);
            if let Some(rel_close) = input[idx + ticks..].find(&closer) {
                let end = idx + ticks + rel_close + ticks;
                out.push_str(&input[idx..end]);
                idx = end;
                continue;
            }
            out.push_str(&input[idx..idx + ticks]);
            idx += ticks;
            continue;
        }

        if input[idx..].starts_with("[[cite:")
            && let Some(rel_end) = input[idx + 7..].find("]]")
            && !input[idx + 7..idx + 7 + rel_end].contains('\n')
        {
            let inner = &input[idx + 7..idx + 7 + rel_end];
            if let Some((_, raw_label)) = inner.split_once('|') {
                let label = raw_label.trim();
                if !label.is_empty() {
                    out.push('[');
                    out.push_str(label);
                    out.push(']');
                }
            } else {
                let after = &input[idx + 7 + rel_end + 2..];
                if out.ends_with(' ')
                    && after
                        .chars()
                        .next()
                        .is_none_or(|c| matches!(c, ' ' | '\n' | '\r' | '.' | ',' | ';' | ':' | '!' | '?'))
                {
                    out.pop();
                }
            }
            idx = idx + 7 + rel_end + 2;
            continue;
        }

        let ch = input[idx..].chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }

    out
}

fn clean_anki_rendered_segment(raw_md: &str) -> String {
    let cleaned = strip_residual_cite_tokens(raw_md);

    let mut filtered_lines: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for line in cleaned.lines() {
        let trimmed = line.trim();
        let is_empty_sources_header = matches!(
            trimmed,
            "Sources:" | "Sources：" | "依据:" | "依据："
        );
        if is_empty_sources_header {
            continue;
        }
        if trimmed.is_empty() {
            if !prev_blank && !filtered_lines.is_empty() {
                filtered_lines.push(String::new());
                prev_blank = true;
            }
        } else {
            filtered_lines.push(line.trim_end().to_string());
            prev_blank = false;
        }
    }
    while filtered_lines.last().is_some_and(|l| l.is_empty()) {
        filtered_lines.pop();
    }

    filtered_lines.join("\n").trim().to_string()
}

#[cfg(test)]
fn format_anki_card_field(
    raw: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> String {
    let (front_md, _, _) = preprocess_anki_card_pair(raw, "", citations, out_lang);
    clean_anki_rendered_segment(&front_md)
}

fn format_anki_card_pair(
    raw_front: &str,
    raw_back: &str,
    citations: &HashMap<String, ResolvedChunk>,
    out_lang: &str,
) -> Option<(String, String)> {
    let (front_md, back_md, refs_md) =
        preprocess_anki_card_pair(raw_front, raw_back, citations, out_lang);
    let front = clean_anki_rendered_segment(&front_md);
    let mut back = clean_anki_rendered_segment(&back_md);
    if front.is_empty() || back.is_empty() {
        return None;
    }
    let refs_trimmed = refs_md.trim();
    if !refs_trimmed.is_empty() {
        back.push_str("\n\n");
        back.push_str(refs_trimmed);
    }
    Some((front, back))
}

pub async fn export_anki(state: &AppState, req: ExportAnkiRequest) -> AppResult<ExportAnkiResult> {
    let out_trimmed = req.output_path.trim();
    if out_trimmed.is_empty() {
        return Err(AppError::invalid_input("outputPath must not be empty"));
    }
    let keep_ids: Option<HashSet<String>> = match req.card_ids.as_ref() {
        None => None,
        Some(ids) => {
            let set: HashSet<String> = ids
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if set.is_empty() {
                return Err(AppError::invalid_input("No flashcards selected to export"));
            }
            Some(set)
        }
    };
    let output_path = PathBuf::from(out_trimmed);
    if output_path.is_dir() {
        return Err(AppError::invalid_input(format!(
            "outputPath must be a file path, not a directory: {}",
            output_path.display()
        )));
    }

    let explicit_deck = req
        .deck_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let title = req
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| explicit_deck.clone())
        .unwrap_or_else(|| "KnowStar Deck".to_string());

    let (cards, citations, out_lang): (Vec<AnkiApkgCard>, HashMap<String, ResolvedChunk>, String) = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let settings = get_settings(&conn)?;
        let out_lang = settings
            .output_lang
            .clone()
            .unwrap_or_else(|| settings.ui_lang.clone());
        let mut clauses = vec![
            "fc.deleted_at IS NULL".to_string(),
            "c.deleted_at IS NULL".to_string(),
            "(kp_raw.id IS NULL OR kp_raw.material_id IS NULL OR km.deleted_at IS NULL)".to_string(),
        ];
        let mut bind: Vec<SqlValue> = Vec::new();
        crate::learning::review::apply_card_material_scope(
            req.material_id.as_deref(),
            &mut clauses,
            &mut bind,
        );
        let mut idx = bind.len() + 1;

        if let Some(cid) = req
            .course_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!("fc.course_id = ?{idx}"));
            bind.push(SqlValue::Text(cid.to_string()));
            idx += 1;
        }

        if let Some(pid) = req
            .plan_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!(
                "(
                    kp_raw.material_id IN (
                        SELECT pm0.material_id
                        FROM plan_material pm0
                        JOIN material m0 ON m0.id = pm0.material_id
                        WHERE pm0.plan_id = ?{idx} AND m0.deleted_at IS NULL
                    )
                    OR (
                        (kp_raw.material_id IS NULL OR NOT EXISTS (SELECT 1 FROM plan_material WHERE plan_id = ?{idx}))
                        AND (
                            fc.course_id = (SELECT course_id FROM study_plan WHERE id = ?{idx} AND deleted_at IS NULL)
                            OR fc.course_id IN (
                                SELECT DISTINCT m2.course_id
                                FROM plan_material pm2
                                JOIN material m2 ON m2.id = pm2.material_id
                                WHERE pm2.plan_id = ?{idx} AND m2.deleted_at IS NULL
                            )
                        )
                    )
                )"
            ));
            bind.push(SqlValue::Text(pid.to_string()));
            idx += 1;
        }

        if let Some(kid) = req
            .kp_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            clauses.push(format!("(kp.id IS NOT NULL AND fc.kp_id = ?{idx})"));
            bind.push(SqlValue::Text(kid.to_string()));
        }

        let sql = format!(
            "SELECT fc.id, fc.front, fc.back, fc.tags_json, c.title
             FROM flashcard fc
             JOIN course c ON c.id = fc.course_id
             LEFT JOIN knowledge_point kp ON kp.id = fc.kp_id AND kp.deleted_at IS NULL
             LEFT JOIN knowledge_point kp_raw ON kp_raw.id = fc.kp_id
             LEFT JOIN material km ON km.id = kp_raw.material_id
             WHERE {}
             ORDER BY fc.created_at ASC, fc.id ASC",
            clauses.join(" AND ")
        );

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;

        let mut collected = Vec::new();
        let mut all_cited_ids = Vec::new();
        let mut seen_cited_ids = HashSet::new();
        for row in rows {
            let (id, front, back, tags_json, course_title) = row?;
            if let Some(ref set) = keep_ids
                && !set.contains(&id)
            {
                continue;
            }
            for cid in extract_citation_chunk_ids(&front)
                .into_iter()
                .chain(extract_citation_chunk_ids(&back))
            {
                if seen_cited_ids.insert(cid.clone()) {
                    all_cited_ids.push(cid);
                }
            }
            let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
            let deck = explicit_deck
                .clone()
                .unwrap_or_else(|| format!("KnowStar::{course_title}"));
            collected.push(AnkiApkgCard {
                id: Some(id),
                front,
                back,
                tags,
                deck: Some(deck),
            });
        }
        let resolved = chunks_resolve(&conn, &all_cited_ids)?;
        let citations: HashMap<String, ResolvedChunk> = resolved
            .into_iter()
            .map(|c| (c.chunk_id.clone(), c))
            .collect();
        (collected, citations, out_lang)
    };

    if cards.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    let cards: Vec<AnkiApkgCard> = cards
        .into_iter()
        .filter_map(|card| {
            let (front, back) =
                format_anki_card_pair(&card.front, &card.back, &citations, &out_lang)?;
            Some(AnkiApkgCard {
                id: card.id,
                front,
                back,
                tags: sanitize_anki_tags(&card.tags),
                deck: card.deck,
            })
        })
        .collect();

    if cards.is_empty() {
        return Err(AppError::invalid_input("No flashcards found to export"));
    }

    match req.format {
        AnkiExportFormat::Apkg => {
            let out_for_task = output_path.clone();
            let title_for_task = title.clone();
            let (exported_count, bytes_written) = tokio::task::spawn_blocking(move || {
                write_apkg_file(&title_for_task, &cards, &out_for_task)
            })
            .await
            .map_err(|e| AppError::export_failed(format!("Anki export worker panicked: {e}")))??;
            Ok(ExportAnkiResult {
                output_path: output_path.to_string_lossy().into_owned(),
                format: AnkiExportFormat::Apkg,
                card_count: exported_count,
                bytes_written,
            })
        }
        AnkiExportFormat::Csv => {
            let mut csv = String::from("\u{FEFF}front,back,tags,deck\r\n");
            let count = cards.len();
            for card in cards {
                let tags_joined = card.tags.join(" ");
                let deck_str = card.deck.unwrap_or_else(|| title.clone());
                csv.push_str(&format!(
                    "{},{},{},{}\r\n",
                    csv_escape(&card.front),
                    csv_escape(&card.back),
                    csv_escape(&tags_joined),
                    csv_escape(&deck_str),
                ));
            }
            let bytes_written = atomic_write_bytes(&output_path, csv.as_bytes())?;
            Ok(ExportAnkiResult {
                output_path: output_path.to_string_lossy().into_owned(),
                format: AnkiExportFormat::Csv,
                card_count: count,
                bytes_written,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_db};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    #[tokio::test]
    async fn export_anki_distinguishes_explicit_empty_card_ids_from_none() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki.db")).unwrap();
        let course = course_create(&conn, "Anki Selection Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_1', ?1, 'Front 1', 'Back 1', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_2', ?1, 'Front 2', 'Back 2', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let empty_err = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec![]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("empty_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(empty_err.code, "invalid_input");

        let blank_err = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["   ".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("blank_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(blank_err.code, "invalid_input");

        let missing_err = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["does_not_exist".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("missing_sel.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, "invalid_input");

        let one_path = dir.path().join("one.csv");
        let one_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["fc_1".to_string()]),
                format: AnkiExportFormat::Csv,
                output_path: one_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(one_res.card_count, 1);
        let one_csv = std::fs::read_to_string(&one_path).unwrap();
        assert!(one_csv.contains("Front 1") && !one_csv.contains("Front 2"));

        let all_path = dir.path().join("all.csv");
        let all_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: all_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(all_res.card_count, 2);
    }

    #[tokio::test]
    async fn export_anki_excludes_flashcards_from_soft_deleted_material() {
        use crate::materials::{StudyPlanInput, material_delete, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_mat_del.db")).unwrap();
        let course = course_create(&conn, "Anki Mat Del Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_a1', ?1, 'pdf', 'M1.pdf', 'm1.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_a2', ?1, 'pdf', 'M2.pdf', 'm2.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at)
             VALUES ('kp_a1', ?1, 'mat_a1', 'KP A1', 'S1', ?2, ?2),
                    ('kp_a2', ?1, 'mat_a2', 'KP A2', 'S2', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_a1', ?1, 'kp_a1', 'Deleted Mat Front', 'B1', '[]', ?2, ?2),
                    ('fc_a2', ?1, 'kp_a2', 'Active Mat Front', 'B2', '[]', ?2, ?2),
                    ('fc_null', ?1, NULL, 'Standalone Front', 'B3', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Anki Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["mat_a1".to_string()],
            },
        )
        .unwrap();

        material_delete(&mut conn, "mat_a1").unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let course_csv_path = dir.path().join("course.csv");
        let course_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: course_csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(course_res.card_count, 2);
        let course_csv = std::fs::read_to_string(&course_csv_path).unwrap();
        assert!(!course_csv.contains("Deleted Mat Front"));
        assert!(course_csv.contains("Active Mat Front"));
        assert!(course_csv.contains("Standalone Front"));

        let plan_csv_path = dir.path().join("plan.csv");
        let plan_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: plan_csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(plan_res.card_count, 2);
        let plan_csv = std::fs::read_to_string(&plan_csv_path).unwrap();
        assert!(!plan_csv.contains("Deleted Mat Front"));
        assert!(plan_csv.contains("Standalone Front"));
    }

    #[tokio::test]
    async fn export_anki_plan_excludes_soft_deleted_kp_in_excluded_material() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_excl_del_kp.db")).unwrap();
        let course = course_create(&conn, "Anki Excl Del KP Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('am_in', ?1, 'pdf', 'In.pdf', 'in.pdf', 'a', 'ready', ?2, ?2),
                    ('am_ex', ?1, 'pdf', 'Ex.pdf', 'ex.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_am_in', ?1, 'am_in', 'KP In', 'S1', ?2, ?2, NULL),
                    ('kp_am_ex_del', ?1, 'am_ex', 'KP Ex Del', 'S2', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_am_in', ?1, 'kp_am_in', 'FC_IN_PLAN', 'B1', '[]', ?2, ?2),
                    ('fc_am_ex_del', ?1, 'kp_am_ex_del', 'FC_FROM_EXCLUDED_MAT_DEL_KP', 'B2', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Anki In Only".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id),
                material_ids: vec!["am_in".to_string()],
            },
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let out_csv = dir.path().join("excl_del_kp.csv");
        let res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: out_csv.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(res.card_count, 1);
        let csv = std::fs::read_to_string(&out_csv).unwrap();
        assert!(csv.contains("FC_IN_PLAN"));
        assert!(!csv.contains("FC_FROM_EXCLUDED_MAT_DEL_KP"));
    }

    #[tokio::test]
    async fn export_anki_soft_deleted_kp_aligns_plan_and_kp_filters() {
        use crate::materials::{StudyPlanInput, plan_upsert};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_soft_kp.db")).unwrap();
        let course = course_create(&conn, "Anki Soft KP Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('am_act', ?1, 'pdf', 'Act.pdf', 'act.pdf', 'a', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO knowledge_point (id, course_id, material_id, title, summary, created_at, updated_at, deleted_at)
             VALUES ('kp_soft', ?1, 'am_act', 'KP Soft', 'S', ?2, ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO flashcard (id, course_id, kp_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_soft', ?1, 'kp_soft', 'FC_SOFT', 'B', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let plan = plan_upsert(
            &mut conn,
            StudyPlanInput {
                id: None,
                title: "Soft KP Plan".to_string(),
                goal: None,
                deadline: None,
                course_id: Some(course.id.clone()),
                material_ids: vec!["am_act".to_string()],
            },
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let plan_csv = dir.path().join("plan_soft.csv");
        let plan_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: None,
                plan_id: Some(plan.id),
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: plan_csv.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(plan_res.card_count, 1);

        let kp_err = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: None,
                plan_id: None,
                kp_id: Some("kp_soft".to_string()),
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: dir.path().join("kp_soft.csv").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(kp_err.code, "invalid_input");
    }

    type InspectedApkgRow = (String, String, String, i64);

    fn inspect_apkg_sqlite(
        apkg_path: &Path,
    ) -> (
        Vec<InspectedApkgRow>,
        usize,
        serde_json::Value,
        serde_json::Value,
    ) {
        let file = std::fs::File::open(apkg_path).expect("open .apkg");
        let mut archive = zip::ZipArchive::new(file).expect("valid .apkg zip");

        let mut media_str = String::new();
        archive
            .by_name("media")
            .expect(".apkg contains media entry")
            .read_to_string(&mut media_str)
            .unwrap();
        assert_eq!(media_str, "{}");

        let mut db_bytes = Vec::new();
        archive
            .by_name("collection.anki2")
            .expect(".apkg contains collection.anki2")
            .read_to_end(&mut db_bytes)
            .unwrap();

        let td = tempdir().unwrap();
        let db_file = td.path().join("collection.anki2");
        std::fs::write(&db_file, &db_bytes).unwrap();
        let conn = Connection::open(&db_file).unwrap();

        for tbl in ["col", "notes", "cards", "revlog", "graves"] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [tbl],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing Anki table {tbl}");
        }
        for idx_name in [
            "ix_notes_usn",
            "ix_cards_usn",
            "ix_revlog_usn",
            "ix_cards_nid",
            "ix_cards_sched",
            "ix_revlog_cid",
            "ix_notes_csum",
        ] {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [idx_name],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing Anki index {idx_name}");
        }

        let (models_raw, decks_raw): (String, String) = conn
            .query_row("SELECT models, decks FROM col WHERE id = 1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let models_val: serde_json::Value = serde_json::from_str(&models_raw).unwrap();
        let decks_val: serde_json::Value = serde_json::from_str(&decks_raw).unwrap();

        let mut stmt = conn
            .prepare("SELECT guid, flds, tags, csum FROM notes ORDER BY id ASC")
            .unwrap();
        let notes: Vec<(String, String, String, i64)> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let card_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM cards", [], |r| r.get(0))
            .unwrap();
        (notes, card_count as usize, models_val, decks_val)
    }

    #[tokio::test]
    async fn export_anki_csv_and_apkg_resolve_citations_and_strip_unresolved_tokens() {
        use crate::materials::material_delete;
        use crate::settings::{AppSettings, Theme, set_settings};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut conn = open_db(&data_dir.join("anki_cites.db")).unwrap();
        let course = course_create(&conn, "Linear Algebra", None).unwrap();
        let now = now_millis();

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles: HashMap::new(),
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();

        conn.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256, parse_status, created_at, updated_at)
             VALUES ('mat_active', ?1, 'pdf', 'LA Textbook', 'la.pdf', 'a', 'ready', ?2, ?2),
                    ('mat_deleted', ?1, 'pdf', 'Deleted Book', 'del.pdf', 'b', 'ready', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO section (id, material_id, parent_id, ord, level, title, page_start, page_end)
             VALUES ('sec_active', 'mat_active', NULL, 0, 1, 'Spectral Theorem', 4, 5),
                    ('sec_deleted', 'mat_deleted', NULL, 0, 1, 'Hidden Sec', 1, 1)",
            [],
        )
        .unwrap();

        let active_cid = "0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let deleted_cid = "0193ffff-0000-1111-2222-333333333333";
        let missing_cid = "0193dead-beef-0000-0000-000000000000";

        conn.execute(
            "INSERT INTO chunk (id, section_id, material_id, ord, text, page_start, page_end, bbox_json, token_count)
             VALUES (?1, 'sec_active', 'mat_active', 0, 'Symmetric matrices are orthogonally diagonalizable.', 4, 4, NULL, 10),
                    (?2, 'sec_deleted', 'mat_deleted', 0, 'Deleted secret excerpt.', 9, 9, NULL, 5)",
            params![active_cid, deleted_cid],
        )
        .unwrap();
        material_delete(&mut conn, "mat_deleted").unwrap();

        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_cite_ok', ?1, 'What is the Spectral Theorem? [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]',
                     'Symmetric matrices are orthogonally diagonalizable.\n\n> **Hint**: Real eigenvalues\n\nSources: [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]', '[\"eigen\"]', ?2, ?2),
                    ('fc_cite_del', ?1, 'Deleted source card',
                     'Body text\n\nSources: [[cite:0193ffff-0000-1111-2222-333333333333]] [[cite:0193dead-beef-0000-0000-000000000000|p.7]]', '[]', ?2, ?2),
                    ('fc_cite_empty_src', ?1, 'Empty sources header check',
                     'Keep this body.\n\nSources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        // 1. Verify CSV export resolves active citations and strips raw UUID tokens & empty Sources:
        let csv_path = dir.path().join("cites.csv");
        export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();

        let csv_content = std::fs::read_to_string(&csv_path).unwrap();
        assert!(!csv_content.contains("[[cite:"), "CSV leaked raw [[cite: token: {csv_content}");
        assert!(!csv_content.contains(active_cid), "CSV leaked active UUID: {csv_content}");
        assert!(!csv_content.contains(deleted_cid), "CSV leaked deleted UUID: {csv_content}");
        assert!(!csv_content.contains(missing_cid), "CSV leaked missing UUID: {csv_content}");
        assert!(!csv_content.contains("Deleted secret excerpt"), "CSV leaked deleted material text");
        assert!(csv_content.contains("[p.4][1]"), "CSV missing formatted citation ref: {csv_content}");
        assert!(csv_content.contains("LA Textbook"), "CSV missing resolved material title: {csv_content}");
        assert!(csv_content.contains("Spectral Theorem"), "CSV missing resolved section title: {csv_content}");
        assert!(csv_content.contains("Keep this body."));
        assert!(
            !csv_content.contains("Keep this body.\n\nSources:"),
            "CSV left dangling empty Sources: header: {csv_content}"
        );

        // 2. Verify pure-Rust .apkg SQLite notes contain formatted HTML without raw [[cite:...]] tokens
        let apkg_path = dir.path().join("cites.apkg");
        let apkg_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(apkg_res.card_count, 3);
        assert!(apkg_res.bytes_written > 0);

        let (notes, card_count, _, _) = inspect_apkg_sqlite(&apkg_path);
        assert_eq!(notes.len(), 3);
        assert_eq!(card_count, 3);
        for (_, flds, _, _) in &notes {
            assert!(!flds.contains("[[cite:"), "APKG leaked [[cite:: {flds}");
            assert!(!flds.contains(active_cid));
            assert!(!flds.contains(deleted_cid) && !flds.contains(missing_cid));
        }
        let (_, ref flds0, _, _) = notes[0];
        assert!(flds0.contains("Body text") && flds0.contains("[p.7]"));
        let (_, ref flds1, _, _) = notes[1];
        assert!(flds1.contains("Keep this body.") && !flds1.contains("Sources:"));
        let (_, ref flds2, _, _) = notes[2];
        let (front2, back2) = flds2.split_once('\x1f').expect("field separator");
        assert!(front2.contains("What is the Spectral Theorem? [p.4][1]"));
        assert!(
            !front2.contains("References") && !front2.contains("orthogonally diagonalizable"),
            "flashcard front must NEVER append spoiler reference excerpts: {front2}"
        );
        assert!(back2.contains("<h2>References</h2>") || back2.contains("References"));
        assert!(back2.contains("<table>"));
        assert!(back2.contains("LA Textbook"));
    }

    #[test]
    fn format_anki_card_pair_merges_front_and_back_citations_onto_back_only() {
        let mut citations = HashMap::new();
        citations.insert(
            "ck_front".to_string(),
            ResolvedChunk {
                chunk_id: "ck_front".to_string(),
                material_id: "m1".to_string(),
                material_title: "Book A".to_string(),
                section_id: "s1".to_string(),
                section_title: "Sec 1".to_string(),
                page_start: 10,
                page_end: 10,
                bbox_json: None,
                snippet: "SPOILER_ANSWER_FROM_FRONT_CHUNK".to_string(),
            },
        );
        citations.insert(
            "ck_back".to_string(),
            ResolvedChunk {
                chunk_id: "ck_back".to_string(),
                material_id: "m1".to_string(),
                material_title: "Book A".to_string(),
                section_id: "s2".to_string(),
                section_title: "Sec 2".to_string(),
                page_start: 22,
                page_end: 22,
                bbox_json: None,
                snippet: "ADDITIONAL_BACK_EXCERPT".to_string(),
            },
        );

        let (front, back) = format_anki_card_pair(
            "Define X [[cite:ck_front|p.10]]",
            "X is Y [[cite:ck_front|p.10]] and Z [[cite:ck_back|p.22]].",
            &citations,
            "en-US",
        )
        .unwrap();

        assert_eq!(front, "Define X [p.10][1]");
        assert!(!front.contains("SPOILER_ANSWER_FROM_FRONT_CHUNK"));
        assert!(!front.contains("## References"));
        assert!(back.contains("X is Y [p.10][1] and Z [p.22][2]."));
        assert!(back.contains("| [1] | Book A | Sec 1 | p.10 | SPOILER_ANSWER_FROM_FRONT_CHUNK |"));
        assert!(back.contains("| [2] | Book A | Sec 2 | p.22 | ADDITIONAL_BACK_EXCERPT |"));
        assert_eq!(back.matches("## References").count(), 1);
    }

    #[tokio::test]
    async fn export_anki_skips_cite_only_and_sources_only_cards_without_leaking_tokens() {
        use crate::settings::{AppSettings, Theme, set_settings};

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki_cite_only.db")).unwrap();
        let course = course_create(&conn, "Cite Only Course", None).unwrap();
        let now = now_millis();

        set_settings(
            &conn,
            &AppSettings {
                ui_lang: "en-US".to_string(),
                output_lang: Some("en-US".to_string()),
                theme: Theme::Light,
                roles: HashMap::new(),
                pandoc_path: None,
                typst_path: None,
                onboarding_completed: false,
                ..AppSettings::default()
            },
        )
        .unwrap();

        let missing_uuid = "0193dead-beef-0000-0000-000000000000";
        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_cite_only', ?1, '[[cite:0193dead-beef-0000-0000-000000000000]]',
                     'Sources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2),
                    ('fc_half_empty', ?1, 'Valid Question',
                     'Sources: [[cite:0193dead-beef-0000-0000-000000000000]]', '[]', ?2, ?2),
                    ('fc_valid', ?1, 'What is 2 + 2?', '4', '[\"math\"]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let empty_map = HashMap::new();
        assert_eq!(
            format_anki_card_field("[[cite:0193dead-beef-0000-0000-000000000000]]", &empty_map, "en-US"),
            ""
        );
        assert_eq!(
            format_anki_card_field("Sources: [[cite:0193dead-beef-0000-0000-000000000000]]", &empty_map, "en-US"),
            ""
        );

        let csv_path = dir.path().join("cite_only.csv");
        let csv_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(csv_res.card_count, 1);
        let csv_body = std::fs::read_to_string(&csv_path).unwrap();
        assert!(!csv_body.contains("[[cite:"), "CSV leaked [[cite:: {csv_body}");
        assert!(!csv_body.contains(missing_uuid), "CSV leaked UUID: {csv_body}");
        assert!(!csv_body.contains("Valid Question"), "CSV should skip half-empty card: {csv_body}");
        assert!(csv_body.contains("What is 2 + 2?"));

        let apkg_path = dir.path().join("cite_only.apkg");
        let apkg_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(apkg_res.card_count, 1);
        let (notes, card_count, _, _) = inspect_apkg_sqlite(&apkg_path);
        assert_eq!(notes.len(), 1);
        assert_eq!(card_count, 1);
        assert!(notes[0].1.contains("What is 2 + 2?"));
        assert!(notes[0].1.contains('4'));
        assert!(!notes[0].1.contains("[[cite:") && !notes[0].1.contains(missing_uuid));

        let only_err = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: Some(vec!["fc_cite_only".to_string()]),
                format: AnkiExportFormat::Apkg,
                output_path: dir.path().join("only_empty.apkg").to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(only_err.code, "invalid_input");
    }

    #[tokio::test]
    async fn export_anki_csv_and_apkg_sanitize_whitespace_and_deduplicate_tags() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_db(&data_dir.join("anki_tags.db")).unwrap();
        let course = course_create(&conn, "Tag Parity Course", None).unwrap();
        let now = now_millis();

        conn.execute(
            "INSERT INTO flashcard (id, course_id, front, back, tags_json, created_at, updated_at)
             VALUES ('fc_tags', ?1, 'What is SVD?', 'Singular Value Decomposition',
                     '[\"linear algebra\", \"matrix 101\", \"Linear Algebra\", \"  \"]', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let http = crate::http_client();
        let state = AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
        };

        let csv_path = dir.path().join("tags.csv");
        let csv_res = export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id.clone()),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Csv,
                output_path: csv_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(csv_res.card_count, 1);
        let csv_body = std::fs::read_to_string(&csv_path).unwrap();
        let data_line = csv_body.lines().nth(1).expect("CSV data row");
        assert_eq!(
            data_line,
            "What is SVD?,Singular Value Decomposition,linear_algebra matrix_101,KnowStar::Tag Parity Course"
        );

        let apkg_path = dir.path().join("tags.apkg");
        export_anki(
            &state,
            ExportAnkiRequest {
                material_id: None,
                course_id: Some(course.id),
                plan_id: None,
                kp_id: None,
                card_ids: None,
                format: AnkiExportFormat::Apkg,
                output_path: apkg_path.to_string_lossy().into_owned(),
                title: None,
                deck_name: None,
            },
        )
        .await
        .unwrap();
        let (notes, card_count, _, _) = inspect_apkg_sqlite(&apkg_path);
        assert_eq!(card_count, 1);
        assert_eq!(notes[0].2, " linear_algebra matrix_101 ");
    }

    #[test]
    fn write_apkg_file_generates_valid_schema_models_decks_latex_and_escaped_html() {
        let dir = tempdir().unwrap();
        let out_apkg = dir.path().join("calculus_review.apkg");
        let cards = vec![
            AnkiApkgCard {
                id: None,
                front: "What is $\\frac{d}{dx} e^x$? <script>alert(1)</script>".to_string(),
                back: "$e^x$\nLine two\n\n> Remember the exponential function is its own derivative.".to_string(),
                tags: vec!["calculus".to_string(), "chapter 1".to_string()],
                deck: Some("Calculus Review".to_string()),
            },
            AnkiApkgCard {
                id: None,
                front: "极限 $\\lim_{x\\to 0} \\frac{\\sin x}{x}$ 与 $f_{k}(x_0) * x_1$ 的值？".to_string(),
                back: "$$A_{i,j} = \\sum_{k=1}^{n} B_{i,k} * C_{k,j}$$\n\n等于 $1$。".to_string(),
                tags: vec!["limits".to_string()],
                deck: None,
            },
        ];

        let (count, bytes) = write_apkg_file("Calculus Fallback", &cards, &out_apkg).unwrap();
        assert_eq!(count, 2);
        assert!(bytes > 0 && out_apkg.is_file());

        let (notes, card_count, models, decks) = inspect_apkg_sqlite(&out_apkg);
        assert_eq!(notes.len(), 2);
        assert_eq!(card_count, 2);

        let model_id_str = stable_anki_id("knowstar.anki.model.v1").to_string();
        assert_eq!(models[&model_id_str]["name"], "KnowStar Basic");

        let deck1_id_str = stable_anki_id("knowstar.deck.Calculus Review").to_string();
        let deck2_id_str = stable_anki_id("knowstar.deck.Calculus Fallback").to_string();
        assert_eq!(decks["1"]["name"], "Default");
        assert_eq!(decks[&deck1_id_str]["name"], "Calculus Review");
        assert_eq!(decks[&deck2_id_str]["name"], "Calculus Fallback");

        // Raw HTML escaped, soft break converted to <br>, LaTeX underscores/asterisks NOT mangled into <em>
        assert!(notes[0].1.contains("$\\frac{d}{dx} e^x$"));
        assert!(notes[0].1.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!notes[0].1.contains("<script>"));
        assert!(notes[0].1.contains("<br>\nLine two"));
        assert!(notes[0].2.contains("chapter_1"));

        assert!(notes[1].1.contains("$f_{k}(x_0) * x_1$"));
        assert!(notes[1].1.contains("$$A_{i,j} = \\sum_{k=1}^{n} B_{i,k} * C_{k,j}$$"));
        assert!(!notes[1].1.contains("<em>"));
        assert!(notes[1].1.contains("等于 $1$。"));
    }

    #[test]
    fn write_apkg_file_rejects_empty_cards_directory_and_non_apkg_extension() {
        let dir = tempdir().unwrap();
        let empty_err = write_apkg_file("Empty", &[], &dir.path().join("empty.apkg")).unwrap_err();
        assert_eq!(empty_err.code, "invalid_input");

        let one_card = vec![AnkiApkgCard {
            id: None,
            front: "Q".to_string(),
            back: "A".to_string(),
            tags: vec![],
            deck: None,
        }];
        let dir_err = write_apkg_file("Dir", &one_card, dir.path()).unwrap_err();
        assert_eq!(dir_err.code, "invalid_input");

        let bad_ext = dir.path().join("wrong_ext.txt");
        let ext_err = write_apkg_file("Bad Ext", &one_card, &bad_ext).unwrap_err();
        assert_eq!(ext_err.code, "invalid_input");
        assert!(!bad_ext.exists());
    }

    #[test]
    fn write_apkg_file_disambiguates_duplicate_guids_and_strips_raw_citations() {
        let dir = tempdir().unwrap();
        let out_apkg = dir.path().join("dups_and_cites.apkg");
        let cards = vec![
            AnkiApkgCard {
                id: Some("d1".to_string()),
                front: "Same Q $a_1 + b_2$".to_string(),
                back: "Same A".to_string(),
                tags: vec!["数学 重点".to_string(), "线性代数".to_string()],
                deck: None,
            },
            AnkiApkgCard {
                id: Some("d2".to_string()),
                front: "Same Q $a_1 + b_2$".to_string(),
                back: "Same A".to_string(),
                tags: vec!["数学 重点".to_string(), "线性代数".to_string()],
                deck: None,
            },
            AnkiApkgCard {
                id: None,
                front: "Identical No-ID [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]".to_string(),
                back: "Same Back\n\nSources: [[cite:0193dead-beef-0000-0000-000000000000]]\n\n| Col1 | Col2 |\n| --- | --- |\n| V1 | V2 |".to_string(),
                tags: vec![],
                deck: None,
            },
            AnkiApkgCard {
                id: None,
                front: "Identical No-ID [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]".to_string(),
                back: "Same Back\n\nSources: [[cite:0193dead-beef-0000-0000-000000000000]]\n\n| Col1 | Col2 |\n| --- | --- |\n| V1 | V2 |".to_string(),
                tags: vec![],
                deck: None,
            },
        ];

        let (count, _) = write_apkg_file("Duplicates", &cards, &out_apkg).unwrap();
        assert_eq!(count, 4);

        let (notes, card_count, _, _) = inspect_apkg_sqlite(&out_apkg);
        assert_eq!(notes.len(), 4);
        assert_eq!(card_count, 4);
        let guids: HashSet<String> = notes.iter().map(|n| n.0.clone()).collect();
        assert_eq!(guids.len(), 4, "Expected 4 distinct GUIDs, got {guids:?}");
        assert!(notes[0].1.contains("$a_1 + b_2$"));
        assert!(notes[0].2.contains("数学_重点"));
        assert!(notes[2].1.contains("[p.4]") && notes[2].1.contains("<table>"));
        assert!(!notes[2].1.contains("[[cite:") && !notes[2].1.contains("Sources:"));
    }

    #[test]
    fn strip_raw_cite_tokens_and_render_html_preserve_fences_indented_code_and_list_continuations() {
        let raw_fenced = concat!(
            "Prose explanation [[cite:ck_1|p.2]] .\n\n",
            "Inline example `def f(x) : [[cite:ck_2|p.5]]` and ``nested `a : b` [[cite:ck_3]]`` here [[cite:ck_4]].\n\n",
            "```python\n",
            "def f(x) :\n",
            "    return \"[[cite:ck_1|p.2]]\"\n",
            "\n\n\n",
            "Sources:\n",
            "```\n\n",
            "~~~rust\n",
            "fn g(y : i32) { /* [[cite:ck_5|p.9]] */ }\n",
            "~~~\n\n",
            "Sources: [[cite:ck_6]]\n"
        );
        let cleaned = strip_raw_cite_tokens(raw_fenced);
        assert!(cleaned.contains("Prose explanation [p.2]."));
        assert!(cleaned.contains("`def f(x) : [[cite:ck_2|p.5]]`"));
        assert!(cleaned.contains("``nested `a : b` [[cite:ck_3]]``"));
        assert!(cleaned.contains("here."));
        assert!(cleaned.contains("def f(x) :\n    return \"[[cite:ck_1|p.2]]\"\n\n\n\nSources:\n"));
        assert!(cleaned.contains("fn g(y : i32) { /* [[cite:ck_5|p.9]] */ }"));
        assert!(!cleaned.ends_with("Sources:"));

        let rendered = render_anki_card_html(raw_fenced);
        assert!(rendered.contains("def f(x) :"));
        assert!(
            rendered.contains("return \"[[cite:ck_1|p.2]]\"")
                || rendered.contains("return &quot;[[cite:ck_1|p.2]]&quot;"),
            "rendered code block missing citation literal: {rendered}"
        );
        assert!(rendered.contains("<code>def f(x) : [[cite:ck_2|p.5]]</code>"));
        assert!(rendered.contains("Prose explanation [p.2]."));
        assert!(!rendered.contains("ck_6"));

        // 4-space indented code vs 4-space ``` vs 3-space fence
        let four_space_backticks =
            "    ```\n    def f(): pass\n\nLater prose [[cite:ck_1|p.2]] and foo : bar\n";
        let rendered_4sp = render_anki_card_html(four_space_backticks);
        assert!(rendered_4sp.contains("<pre><code>```\ndef f(): pass"));
        assert!(rendered_4sp.contains("Later prose [p.2] and foo: bar"));
        assert!(!rendered_4sp.contains("[[cite:ck_1|p.2]]"));

        let three_space_fence =
            "   ```python\n   x = '[[cite:ck_9|p.4]]'\n   ```\n\nAfter fence [[cite:ck_10|p.5]]\n";
        let rendered_3sp = render_anki_card_html(three_space_fence);
        assert!(rendered_3sp.contains("[[cite:ck_9|p.4]]"));
        assert!(rendered_3sp.contains("After fence [p.5]"));
        assert!(!rendered_3sp.contains("[[cite:ck_10|p.5]]"));

        // List continuation paragraphs vs nested code blocks inside lists
        let list_md = concat!(
            "- First item [[cite:ck_1|p.1]]\n\n",
            "    Continuation paragraph with [[cite:abc|p.2]] and **bold**\n\n",
            "      indented_in_bullet(\"[[cite:keep_bullet|p.9]]\")\n\n",
            "1. Ordered item\n\n",
            "    Ordered continuation [[cite:ck_2|p.3]]\n\n",
            "       indented_in_ordered(\"[[cite:keep_ord|p.8]]\")\n\n",
            "- Outer item\n",
            "  - Inner item\n\n",
            "      Nested continuation [[cite:ck_3|p.4]]\n\n",
            "        nested_code(\"[[cite:keep_nested|p.7]]\")\n\n",
            "Top-level prose [[cite:ck_4|p.5]]\n\n",
            "    top_level_code(\"[[cite:keep_top|p.6]]\")\n"
        );
        let rendered_list = render_anki_card_html(list_md);
        assert!(rendered_list.contains("Continuation paragraph with [p.2] and <strong>bold</strong>"));
        assert!(!rendered_list.contains("[[cite:abc|p.2]]"));
        assert!(!rendered_list.contains("[[cite:ck_2|p.3]]"));
        assert!(!rendered_list.contains("[[cite:ck_3|p.4]]"));
        assert!(rendered_list.contains("[[cite:keep_bullet|p.9]]"));
        assert!(rendered_list.contains("[[cite:keep_ord|p.8]]"));
        assert!(rendered_list.contains("[[cite:keep_nested|p.7]]"));
        assert!(rendered_list.contains("[[cite:keep_top|p.6]]"));
    }

    #[test]
    fn write_apkg_atomic_rollback_preserves_existing_file_and_cleans_tmp_on_error() {
        let dir = tempdir().unwrap();
        let target_apkg = dir.path().join("atomic_deck.apkg");
        std::fs::write(&target_apkg, b"ORIGINAL_INTACT_APKG").unwrap();

        let cards = vec![AnkiApkgCard {
            id: None,
            front: "Q1".to_string(),
            back: "A1".to_string(),
            tags: vec![],
            deck: None,
        }];
        let err = write_apkg_archive_with_hook("Atomic Test", &cards, &target_apkg, |_tmp| {
            Err(AppError::export_failed("simulated disk write interruption"))
        })
        .unwrap_err();
        assert_eq!(err.code, "export_failed");
        assert_eq!(std::fs::read(&target_apkg).unwrap(), b"ORIGINAL_INTACT_APKG");

        let leftover_tmps: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "leftover tmp files: {leftover_tmps:?}");
    }
}
