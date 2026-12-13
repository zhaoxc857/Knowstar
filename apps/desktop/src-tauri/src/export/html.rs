use std::collections::HashMap;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::error::AppResult;
use crate::interactive::sandbox::{
    SANDBOX_CSP, find_html_tag_open, inline_sandbox_libs, reescape_ks_data_scripts,
    validate_and_sanitize_html,
};
use crate::research::bibtex::AcademicBibliography;
use crate::tasks::ResolvedChunk;

use super::image_util::{prepare_typst_local_image, process_typst_data_uri, read_bounded_local_image};
use super::preprocess::{PreprocessTarget, preprocess_knowstar_doc_with_bib};
use super::{ExportFormat, ExportResult, atomic_write_bytes};

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn push_unique_warning(warnings: &mut Vec<String>, code: &str) {
    if !warnings.iter().any(|w| w == code) {
        warnings.push(code.to_string());
    }
}

fn count_repeating(bytes: &[u8], start: usize, target: u8) -> usize {
    let mut n = 0;
    while start + n < bytes.len() && bytes[start + n] == target {
        n += 1;
    }
    n
}

fn next_escaped_advance(s: &str, backslash_pos: usize) -> usize {
    1 + s[backslash_pos + 1..]
        .chars()
        .next()
        .map(char::len_utf8)
        .unwrap_or(0)
}

fn find_closing_ticks(bytes: &[u8], mut pos: usize, tick_len: usize) -> Option<usize> {
    while pos < bytes.len() {
        if bytes[pos] == b'`' {
            let run = count_repeating(bytes, pos, b'`');
            if run == tick_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += 1;
        }
    }
    None
}

fn find_closing_dollars(s: &str, dollar_len: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'$' {
            let run = count_repeating(bytes, pos, b'$');
            if run == dollar_len {
                return Some(pos);
            }
            pos += run;
        } else {
            pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    None
}

fn find_closing_delim(s: &str, delim: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if s[pos..].starts_with(delim) {
            return Some(pos);
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn find_closing_single_star(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if bytes[pos] == b'*' {
            let run = count_repeating(bytes, pos, b'*');
            if run == 1 && pos > 0 && !bytes[pos - 1].is_ascii_whitespace() {
                return Some(pos);
            }
            pos += run;
            continue;
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn find_closing_word_underscore(s: &str, run_target: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] == b'\\' {
            pos += next_escaped_advance(s, pos);
            continue;
        }
        if bytes[pos] == b'`' {
            let ticks = count_repeating(bytes, pos, b'`');
            if let Some(close) = find_closing_ticks(bytes, pos + ticks, ticks) {
                pos = close + ticks;
                continue;
            }
        }
        if bytes[pos] == b'$' {
            let dlen = count_repeating(bytes, pos, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&s[pos + dlen..], dlen)
            {
                pos = pos + dlen + close_rel + dlen;
                continue;
            }
        }
        if bytes[pos] == b'_' {
            let run = count_repeating(bytes, pos, b'_');
            let next_is_word = pos + run < bytes.len()
                && s[pos + run..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric());
            if run == run_target && pos > 0 && !bytes[pos - 1].is_ascii_whitespace() && !next_is_word
            {
                return Some(pos);
            }
            pos += run;
            continue;
        }
        pos += s[pos..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn parse_bracket_paren_span(slice: &str, prefix: &str) -> Option<(String, String, usize)> {
    if !slice.starts_with(prefix) {
        return None;
    }
    let bytes = slice.as_bytes();
    let mut i = prefix.len();
    let mut depth = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += next_escaped_advance(slice, i);
            continue;
        }
        if bytes[i] == b'[' {
            depth += 1;
        } else if bytes[i] == b']' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        i += slice[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    if depth != 0 || bytes.get(i + 1) != Some(&b'(') {
        return None;
    }
    let label = slice[prefix.len()..i].to_string();
    let mut j = i + 2;
    let mut paren_depth = 1usize;
    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += next_escaped_advance(slice, j);
            continue;
        }
        if bytes[j] == b'(' {
            paren_depth += 1;
        } else if bytes[j] == b')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                let dest = slice[i + 2..j].to_string();
                return Some((label, dest, j + 1));
            }
        }
        j += slice[j..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn split_dest_and_title(raw: &str) -> (&str, Option<String>) {
    let trimmed = raw.trim();
    if let Some(after_lt) = trimmed.strip_prefix('<')
        && let Some(end_gt) = after_lt.find('>')
    {
        let dest = &after_lt[..end_gt];
        let rest = after_lt[end_gt + 1..].trim();
        return (dest, unquote_optional_title(rest));
    }
    for (idx, ch) in trimmed.char_indices() {
        if ch.is_whitespace() {
            let dest = &trimmed[..idx];
            let rest = trimmed[idx..].trim();
            return (dest, unquote_optional_title(rest));
        }
    }
    (trimmed, None)
}

fn unquote_optional_title(raw: &str) -> Option<String> {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        let inner = t[1..t.len() - 1].trim();
        if !inner.is_empty() {
            return Some(inner.to_string());
        }
    }
    None
}

fn resolve_html_image_src(
    raw_dest: &str,
    asset_data_uris: &HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> Option<(String, Option<String>)> {
    let (path_token, title_opt) = split_dest_and_title(raw_dest);
    if path_token.is_empty() {
        push_unique_warning(warnings, "asset_skipped");
        return None;
    }
    if let Some(data_uri) = asset_data_uris.get(path_token) {
        return Some((data_uri.clone(), title_opt));
    }
    if path_token
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
        && let Ok(validated) = process_typst_data_uri(path_token)
    {
        return Some((validated, title_opt));
    }
    push_unique_warning(warnings, "asset_skipped");
    None
}

fn render_img_element(src: &str, alt: &str, title: Option<&str>) -> String {
    if let Some(t) = title.filter(|s| !s.is_empty()) {
        format!(
            "<img src=\"{}\" alt=\"{}\" title=\"{}\" />",
            escape_html(src),
            escape_html(alt),
            escape_html(t)
        )
    } else {
        format!(
            "<img src=\"{}\" alt=\"{}\" />",
            escape_html(src),
            escape_html(alt)
        )
    }
}

fn is_safe_hyperlink_url(url: &str) -> Option<(&str, bool)> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed.starts_with('#') {
        return Some((trimmed, false));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some((trimmed, true));
    }
    if lower.starts_with("mailto:") {
        return Some((trimmed, false));
    }
    None
}

fn render_inline_markdown_ctx(
    line: &str,
    asset_data_uris: &HashMap<String, String>,
    warnings: &mut Vec<String>,
    allow_links: bool,
) -> String {
    let mut out = String::with_capacity(line.len() + 32);
    let bytes = line.as_bytes();
    let mut idx = 0usize;

    while idx < bytes.len() {
        // 1. Inline code (`...` or ``...``)
        if bytes[idx] == b'`' {
            let ticks = count_repeating(bytes, idx, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                let inner = &line[idx + ticks..close_pos];
                let trimmed_inner =
                    if inner.len() >= 2 && inner.starts_with(' ') && inner.ends_with(' ') {
                        &inner[1..inner.len() - 1]
                    } else {
                        inner
                    };
                out.push_str("<code>");
                out.push_str(&escape_html(trimmed_inner));
                out.push_str("</code>");
                idx = close_pos + ticks;
                continue;
            }
            for _ in 0..ticks {
                out.push('`');
            }
            idx += ticks;
            continue;
        }

        // 2. Backslash escapes & \(...\) / \[...\] math
        if bytes[idx] == b'\\' && idx + 1 < bytes.len() {
            if line[idx..].starts_with("\\(")
                && let Some(rel_end) = line[idx + 2..].find("\\)")
            {
                let inner = line[idx + 2..idx + 2 + rel_end].trim();
                out.push_str("<span class=\"math-inline\">$");
                out.push_str(&escape_html(inner));
                out.push_str("$</span>");
                idx += 2 + rel_end + 2;
                continue;
            }
            if line[idx..].starts_with("\\[")
                && let Some(rel_end) = line[idx + 2..].find("\\]")
            {
                let inner = line[idx + 2..idx + 2 + rel_end].trim();
                out.push_str("<span class=\"math-inline math-display\">$$");
                out.push_str(&escape_html(inner));
                out.push_str("$$</span>");
                idx += 2 + rel_end + 2;
                continue;
            }
            if bytes[idx + 1].is_ascii_punctuation() {
                let ch = bytes[idx + 1] as char;
                out.push_str(&escape_html(&ch.to_string()));
                idx += 2;
                continue;
            }
        }

        // 3. Inline math ($...$ or $$...$$)
        if bytes[idx] == b'$' {
            let dlen = count_repeating(bytes, idx, b'$');
            if dlen <= 2
                && let Some(close_rel) = find_closing_dollars(&line[idx + dlen..], dlen)
            {
                let inner = &line[idx + dlen..idx + dlen + close_rel];
                if dlen == 2 {
                    out.push_str("<span class=\"math-inline math-display\">$$");
                    out.push_str(&escape_html(inner));
                    out.push_str("$$</span>");
                } else {
                    out.push_str("<span class=\"math-inline\">$");
                    out.push_str(&escape_html(inner));
                    out.push_str("$</span>");
                }
                idx += dlen + close_rel + dlen;
                continue;
            }
            for _ in 0..dlen {
                out.push('$');
            }
            idx += dlen;
            continue;
        }

        // 4. Inline Markdown image ![alt](dest)
        if line[idx..].starts_with("![")
            && let Some((alt, raw_dest, consumed)) = parse_bracket_paren_span(&line[idx..], "![")
        {
            if let Some((safe_src, title_opt)) =
                resolve_html_image_src(&raw_dest, asset_data_uris, warnings)
            {
                out.push_str(&render_img_element(&safe_src, &alt, title_opt.as_deref()));
            } else if !alt.trim().is_empty() {
                out.push('[');
                out.push_str(&escape_html(alt.trim()));
                out.push(']');
            }
            idx += consumed;
            continue;
        }

        // 5. Markdown link [label](url)
        if bytes[idx] == b'['
            && let Some((label, raw_url, consumed)) = parse_bracket_paren_span(&line[idx..], "[")
        {
            let rendered_label =
                render_inline_markdown_ctx(&label, asset_data_uris, warnings, false);
            let (url_token, title_opt) = split_dest_and_title(&raw_url);
            if allow_links && let Some((safe_url, external)) = is_safe_hyperlink_url(url_token) {
                let title_attr = title_opt
                    .as_deref()
                    .map(|t| format!(" title=\"{}\"", escape_html(t)))
                    .unwrap_or_default();
                let ext_attrs = if external {
                    " target=\"_blank\" rel=\"noopener noreferrer\""
                } else {
                    ""
                };
                out.push_str(&format!(
                    "<a href=\"{}\"{title_attr}{ext_attrs}>{rendered_label}</a>",
                    escape_html(safe_url)
                ));
            } else {
                out.push_str(&rendered_label);
            }
            idx += consumed;
            continue;
        }

        // 6. Strikethrough ~~...~~
        if line[idx..].starts_with("~~")
            && let Some(rel_end) = find_closing_delim(&line[idx + 2..], "~~")
            && rel_end > 0
        {
            let inner = &line[idx + 2..idx + 2 + rel_end];
            out.push_str("<del>");
            out.push_str(&render_inline_markdown_ctx(
                inner,
                asset_data_uris,
                warnings,
                allow_links,
            ));
            out.push_str("</del>");
            idx += 2 + rel_end + 2;
            continue;
        }

        // 7. Bold+Italic ***...***, Bold **...**, Italic *...*, and word-bounded __...__ / _..._
        if line[idx..].starts_with("***")
            && let Some(rel_end) = find_closing_delim(&line[idx + 3..], "***")
            && rel_end > 0
        {
            let inner = &line[idx + 3..idx + 3 + rel_end];
            out.push_str("<strong><em>");
            out.push_str(&render_inline_markdown_ctx(
                inner,
                asset_data_uris,
                warnings,
                allow_links,
            ));
            out.push_str("</em></strong>");
            idx += 3 + rel_end + 3;
            continue;
        }

        if line[idx..].starts_with("**")
            && let Some(rel_end) = find_closing_delim(&line[idx + 2..], "**")
            && rel_end > 0
        {
            let inner = &line[idx + 2..idx + 2 + rel_end];
            out.push_str("<strong>");
            out.push_str(&render_inline_markdown_ctx(
                inner,
                asset_data_uris,
                warnings,
                allow_links,
            ));
            out.push_str("</strong>");
            idx += 2 + rel_end + 2;
            continue;
        }

        if bytes[idx] == b'*'
            && idx + 1 < bytes.len()
            && !bytes[idx + 1].is_ascii_whitespace()
            && bytes[idx + 1] != b'*'
            && let Some(rel_end) = find_closing_single_star(&line[idx + 1..])
            && rel_end > 0
        {
            let inner = &line[idx + 1..idx + 1 + rel_end];
            out.push_str("<em>");
            out.push_str(&render_inline_markdown_ctx(
                inner,
                asset_data_uris,
                warnings,
                allow_links,
            ));
            out.push_str("</em>");
            idx += 1 + rel_end + 1;
            continue;
        }

        if bytes[idx] == b'_' {
            let prev_is_word = idx > 0
                && line[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric());
            if !prev_is_word {
                if line[idx..].starts_with("__")
                    && idx + 2 < bytes.len()
                    && !bytes[idx + 2].is_ascii_whitespace()
                    && bytes[idx + 2] != b'_'
                    && let Some(rel_end) = find_closing_word_underscore(&line[idx + 2..], 2)
                    && rel_end > 0
                {
                    let inner = &line[idx + 2..idx + 2 + rel_end];
                    out.push_str("<strong>");
                    out.push_str(&render_inline_markdown_ctx(
                        inner,
                        asset_data_uris,
                        warnings,
                        allow_links,
                    ));
                    out.push_str("</strong>");
                    idx += 2 + rel_end + 2;
                    continue;
                }
                if idx + 1 < bytes.len()
                    && !bytes[idx + 1].is_ascii_whitespace()
                    && bytes[idx + 1] != b'_'
                    && let Some(rel_end) = find_closing_word_underscore(&line[idx + 1..], 1)
                    && rel_end > 0
                {
                    let inner = &line[idx + 1..idx + 1 + rel_end];
                    out.push_str("<em>");
                    out.push_str(&render_inline_markdown_ctx(
                        inner,
                        asset_data_uris,
                        warnings,
                        allow_links,
                    ));
                    out.push_str("</em>");
                    idx += 1 + rel_end + 1;
                    continue;
                }
            }
        }

        let ch = line[idx..].chars().next().unwrap();
        out.push_str(&escape_html(&ch.to_string()));
        idx += ch.len_utf8();
    }

    out
}

fn parse_fence_open(trimmed_start: &str) -> Option<(char, usize, &str)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed_start.bytes().take_while(|&b| b == first as u8).count();
    if len < 3 {
        return None;
    }
    let info = trimmed_start[len..].trim();
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, len, info))
}

fn is_fence_close(trimmed_start: &str, fence_ch: char, open_len: usize) -> bool {
    let len = trimmed_start
        .bytes()
        .take_while(|&b| b == fence_ch as u8)
        .count();
    len >= open_len && trimmed_start[len..].trim().is_empty()
}

fn parse_atx_heading(trimmed: &str) -> Option<(usize, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let trimmed_rest = rest.trim();
    let without_trailing = trimmed_rest.trim_end_matches('#');
    let text = if without_trailing.len() < trimmed_rest.len() {
        if without_trailing.is_empty() {
            ""
        } else if without_trailing.ends_with([' ', '\t']) {
            without_trailing.trim_end()
        } else {
            trimmed_rest
        }
    } else {
        trimmed_rest
    };
    if text.is_empty() {
        None
    } else {
        Some((hashes, text))
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 3 {
        return false;
    }
    let first = compact.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && compact.chars().all(|c| c == first)
}

fn is_byte_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut slashes = 0usize;
    let mut k = idx;
    while k > 0 && bytes[k - 1] == b'\\' {
        slashes += 1;
        k -= 1;
    }
    slashes % 2 == 1
}

fn split_pipe_table_row(line: &str) -> Vec<String> {
    let mut s = line.trim();
    if let Some(stripped) = s.strip_prefix('|') {
        s = stripped;
    }
    if let Some(stripped) = s.strip_suffix('|') {
        let trailing_slashes = stripped.bytes().rev().take_while(|&b| b == b'\\').count();
        if trailing_slashes % 2 == 0 {
            s = stripped;
        }
    }

    let mut cells = Vec::new();
    let mut current = String::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut in_code: Option<usize> = None;
    let mut in_math: Option<usize> = None;

    while i < bytes.len() {
        if let Some(open_ticks) = in_code {
            if bytes[i] == b'`' {
                let run = count_repeating(bytes, i, b'`');
                current.push_str(&s[i..i + run]);
                if run == open_ticks {
                    in_code = None;
                }
                i += run;
                continue;
            }
            let ch = s[i..].chars().next().unwrap();
            current.push(ch);
            i += ch.len_utf8();
            continue;
        }

        if bytes[i] == b'`' && !is_byte_escaped(bytes, i) {
            let run = count_repeating(bytes, i, b'`');
            if find_closing_ticks(bytes, i + run, run).is_some() {
                in_code = Some(run);
            }
            current.push_str(&s[i..i + run]);
            i += run;
            continue;
        }

        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'|' {
                current.push('|');
                i += 2;
                continue;
            }
            current.push('\\');
            let ch = s[i + 1..].chars().next().unwrap();
            current.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }

        if bytes[i] == b'$' && !is_byte_escaped(bytes, i) {
            let dlen = count_repeating(bytes, i, b'$');
            match in_math {
                Some(open_dlen) if dlen == open_dlen => {
                    in_math = None;
                }
                None if dlen <= 2 && find_closing_dollars(&s[i + dlen..], dlen).is_some() => {
                    in_math = Some(dlen);
                }
                _ => {}
            }
            current.push_str(&s[i..i + dlen]);
            i += dlen;
            continue;
        }

        if bytes[i] == b'|' && in_math.is_none() {
            cells.push(current.trim().to_string());
            current.clear();
            i += 1;
            continue;
        }

        let ch = s[i..].chars().next().unwrap();
        current.push(ch);
        i += ch.len_utf8();
    }
    cells.push(current.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<&'static str>> {
    let trimmed = line.trim();
    if !trimmed.contains('|') || !trimmed.contains('-') {
        return None;
    }
    let cells = split_pipe_table_row(trimmed);
    if cells.len() < 2 {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let c = cell.trim();
        if c.is_empty() {
            return None;
        }
        let left_colon = c.starts_with(':');
        let right_colon = c.ends_with(':');
        let inner = c.trim_start_matches(':').trim_end_matches(':');
        if inner.is_empty() || !inner.chars().all(|ch| ch == '-') {
            return None;
        }
        aligns.push(match (left_colon, right_colon) {
            (true, true) => "center",
            (false, true) => "right",
            _ => "left",
        });
    }
    Some(aligns)
}

fn parse_list_item(line: &str) -> Option<(usize, bool, &str)> {
    let indent = line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| if b == b'\t' { 4 } else { 1 })
        .sum();
    let trimmed = line.trim_start();
    if is_horizontal_rule(trimmed) {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
    {
        return Some((indent, false, rest.trim()));
    }
    let digit_end = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end > 0
        && digit_end <= 9
        && let Some(after_digits) = trimmed.get(digit_end..)
        && let Some(rest) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
    {
        return Some((indent, true, rest.trim()));
    }
    None
}

fn parse_callout_first_line(
    quote_lines: &[&str],
    is_zh: bool,
) -> Option<(&'static str, String, usize)> {
    let first = quote_lines.first()?.trim();
    if !first.starts_with("[!") {
        return None;
    }
    let close = first.find(']')?;
    let marker = &first[2..close];
    let (cls, label) = match (marker.to_ascii_uppercase().as_str(), is_zh) {
        ("NOTE", true) => ("note", "注记"),
        ("TIP", true) => ("tip", "提示"),
        ("IMPORTANT", true) => ("important", "重要"),
        ("WARNING", true) => ("warning", "警告"),
        ("CAUTION", true) => ("caution", "注意"),
        ("NOTE", false) => ("note", "Note"),
        ("TIP", false) => ("tip", "Tip"),
        ("IMPORTANT", false) => ("important", "Important"),
        ("WARNING", false) => ("warning", "Warning"),
        ("CAUTION", false) => ("caution", "Caution"),
        _ => return None,
    };
    let custom = first[close + 1..].trim();
    let title = if custom.is_empty() {
        label.to_string()
    } else {
        format!("{label} — {custom}")
    };
    Some((cls, title, 1))
}

fn extract_bib_anchor_id(item_text: &str) -> Option<&str> {
    let after = item_text.strip_prefix("**[")?;
    let close = after.find("]**")?;
    let key = &after[..close];
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
    {
        Some(key)
    } else {
        None
    }
}

fn render_list_item_html(
    item_text: &str,
    asset_data_uris: &HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> String {
    if let Some(rest) = item_text
        .strip_prefix("[x] ")
        .or_else(|| item_text.strip_prefix("[X] "))
    {
        format!(
            "<input type=\"checkbox\" disabled checked /> {}",
            render_inline_markdown_ctx(rest, asset_data_uris, warnings, true)
        )
    } else if let Some(rest) = item_text.strip_prefix("[ ] ") {
        format!(
            "<input type=\"checkbox\" disabled /> {}",
            render_inline_markdown_ctx(rest, asset_data_uris, warnings, true)
        )
    } else {
        render_inline_markdown_ctx(item_text, asset_data_uris, warnings, true)
    }
}

fn markdown_to_html_body_with_assets(
    markdown: &str,
    is_zh: bool,
    asset_data_uris: &HashMap<String, String>,
    warnings: &mut Vec<String>,
) -> String {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut out = String::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // 1. Fenced code block (``` or ~~~)
        if let Some((fence_ch, fence_len, info)) = parse_fence_open(trimmed_start) {
            let lang = info.split_whitespace().next().unwrap_or("");
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !is_fence_close(lines[i].trim_start(), fence_ch, fence_len) {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let code_body = escape_html(&code_lines.join("\n"));
            if lang.is_empty() {
                out.push_str(&format!("<pre><code>{code_body}</code></pre>\n"));
            } else {
                out.push_str(&format!(
                    "<pre><code class=\"language-{}\">{code_body}</code></pre>\n",
                    escape_html(lang)
                ));
            }
            continue;
        }

        // 2. Display math block ($$ ... $$)
        if let Some(after_open) = trimmed_start.strip_prefix("$$") {
            if let Some(close_rel) = find_closing_dollars(after_open, 2) {
                let math_inner = after_open[..close_rel].trim();
                let suffix = after_open[close_rel + 2..].trim();
                out.push_str(&format!(
                    "<div class=\"math-block\">$${}$$</div>\n",
                    escape_html(math_inner)
                ));
                if !suffix.is_empty() {
                    out.push_str(&format!(
                        "<p>{}</p>\n",
                        render_inline_markdown_ctx(suffix, asset_data_uris, warnings, true)
                    ));
                }
                i += 1;
                continue;
            }
            let mut math_lines = Vec::new();
            if !after_open.trim().is_empty() {
                math_lines.push(after_open);
            }
            let mut j = i + 1;
            let mut trailing_suffix = String::new();
            let mut found_close = false;
            while j < lines.len() {
                let candidate_trimmed_start = lines[j].trim_start();
                let candidate_trimmed = lines[j].trim();
                if parse_fence_open(candidate_trimmed_start).is_some()
                    || parse_atx_heading(candidate_trimmed).is_some()
                    || is_horizontal_rule(candidate_trimmed)
                {
                    break;
                }
                if let Some(close_pos) = find_closing_dollars(lines[j], 2) {
                    let before = lines[j][..close_pos].trim_end();
                    if !before.is_empty() {
                        math_lines.push(before);
                    }
                    trailing_suffix = lines[j][close_pos + 2..].trim().to_string();
                    j += 1;
                    found_close = true;
                    break;
                }
                math_lines.push(lines[j]);
                j += 1;
            }
            if found_close {
                out.push_str(&format!(
                    "<div class=\"math-block\">$$\n{}\n$$</div>\n",
                    escape_html(&math_lines.join("\n"))
                ));
                if !trailing_suffix.is_empty() {
                    out.push_str(&format!(
                        "<p>{}</p>\n",
                        render_inline_markdown_ctx(&trailing_suffix, asset_data_uris, warnings, true)
                    ));
                }
                i = j;
                continue;
            }
            // Unclosed `$$`: render the opening line as literal text instead of swallowing
            // trailing prose or fenced code blocks into a `<div class="math-block">` at EOF.
            out.push_str(&format!(
                "<p>{}</p>\n",
                render_inline_markdown_ctx(trimmed, asset_data_uris, warnings, true)
            ));
            i += 1;
            continue;
        }

        // 3. Headings (#..######)
        if let Some((level, text)) = parse_atx_heading(trimmed) {
            out.push_str(&format!(
                "<h{level}>{}</h{level}>\n",
                render_inline_markdown_ctx(text, asset_data_uris, warnings, true)
            ));
            i += 1;
            continue;
        }

        // 4. Horizontal rule
        if is_horizontal_rule(trimmed) {
            out.push_str("<hr />\n");
            i += 1;
            continue;
        }

        // 5. GFM Pipe Table
        if i + 1 < lines.len()
            && line.contains('|')
            && let Some(aligns) = parse_table_separator(lines[i + 1])
        {
            let headers = split_pipe_table_row(line);
            if headers.len() >= 2 && aligns.len() >= 2 {
                let col_count = headers.len().max(aligns.len());
                out.push_str("<div class=\"table-wrap\"><table>\n<thead>\n<tr>");
                for col_idx in 0..col_count {
                    let align = aligns.get(col_idx).copied().unwrap_or("left");
                    let cell = headers.get(col_idx).map(String::as_str).unwrap_or("");
                    let align_attr = if align == "left" {
                        String::new()
                    } else {
                        format!(" style=\"text-align: {align}\"")
                    };
                    out.push_str(&format!(
                        "<th{align_attr}>{}</th>",
                        render_inline_markdown_ctx(cell, asset_data_uris, warnings, true)
                    ));
                }
                out.push_str("</tr>\n</thead>\n<tbody>\n");
                i += 2;
                while i < lines.len() {
                    let r = lines[i].trim();
                    if r.is_empty() || !r.contains('|') {
                        break;
                    }
                    let row = split_pipe_table_row(r);
                    out.push_str("<tr>");
                    for col_idx in 0..col_count {
                        let align = aligns.get(col_idx).copied().unwrap_or("left");
                        let cell = row.get(col_idx).map(String::as_str).unwrap_or("");
                        let align_attr = if align == "left" {
                            String::new()
                        } else {
                            format!(" style=\"text-align: {align}\"")
                        };
                        out.push_str(&format!(
                            "<td{align_attr}>{}</td>",
                            render_inline_markdown_ctx(cell, asset_data_uris, warnings, true)
                        ));
                    }
                    out.push_str("</tr>\n");
                    i += 1;
                }
                out.push_str("</tbody>\n</table></div>\n");
                continue;
            }
        }

        // 6. Standalone image paragraph -> <figure>
        if let Some((alt, raw_dest, consumed)) = parse_bracket_paren_span(trimmed, "![")
            && consumed == trimmed.len()
        {
            if let Some((safe_src, title_opt)) =
                resolve_html_image_src(&raw_dest, asset_data_uris, warnings)
            {
                let img_tag = render_img_element(&safe_src, &alt, title_opt.as_deref());
                if alt.trim().is_empty() {
                    out.push_str(&format!("<figure>{img_tag}</figure>\n"));
                } else {
                    out.push_str(&format!(
                        "<figure>{img_tag}<figcaption>{}</figcaption></figure>\n",
                        escape_html(alt.trim())
                    ));
                }
            } else if !alt.trim().is_empty() {
                out.push_str(&format!("<p>[{}]</p>\n", escape_html(alt.trim())));
            }
            i += 1;
            continue;
        }

        // 7. Blockquotes & Callouts (recursive block parsing)
        if trimmed_start.starts_with('>') {
            let mut bq_lines = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let raw = lines[i].trim_start();
                let stripped = raw
                    .strip_prefix("> ")
                    .or_else(|| raw.strip_prefix('>'))
                    .unwrap_or("");
                bq_lines.push(stripped);
                i += 1;
            }
            if let Some((cls, callout_title, body_start)) =
                parse_callout_first_line(&bq_lines, is_zh)
            {
                let title_html =
                    render_inline_markdown_ctx(&callout_title, asset_data_uris, warnings, true);
                let inner_md = bq_lines[body_start..].join("\n");
                let inner_html = markdown_to_html_body_with_assets(
                    &inner_md,
                    is_zh,
                    asset_data_uris,
                    warnings,
                );
                out.push_str(&format!(
                    "<blockquote class=\"callout callout-{cls}\"><div class=\"callout-title\">{title_html}</div>\n{inner_html}</blockquote>\n"
                ));
            } else {
                let inner_md = bq_lines.join("\n");
                let inner_html = markdown_to_html_body_with_assets(
                    &inner_md,
                    is_zh,
                    asset_data_uris,
                    warnings,
                );
                out.push_str(&format!("<blockquote>\n{inner_html}</blockquote>\n"));
            }
            continue;
        }

        // 8. Lists (unordered & ordered, nested indentation stack, task lists, bib anchor IDs)
        if parse_list_item(line).is_some() {
            let mut items: Vec<(usize, bool, String)> = Vec::new();
            while i < lines.len() {
                let cur = lines[i];
                if cur.trim().is_empty() {
                    if i + 1 < lines.len() && parse_list_item(lines[i + 1]).is_some() {
                        i += 1;
                        continue;
                    }
                    break;
                }
                if let Some((indent, ordered, text)) = parse_list_item(cur) {
                    items.push((indent, ordered, text.to_string()));
                    i += 1;
                } else if !items.is_empty() && (cur.starts_with("  ") || cur.starts_with('\t')) {
                    if let Some(last) = items.last_mut() {
                        last.2.push(' ');
                        last.2.push_str(cur.trim());
                    }
                    i += 1;
                } else {
                    break;
                }
            }

            let mut stack: Vec<(usize, bool, bool)> = Vec::new();
            for (indent, ordered, text) in items {
                while let Some(&(top_indent, top_ordered, open_li)) = stack.last() {
                    if indent < top_indent || (indent == top_indent && ordered != top_ordered) {
                        if open_li {
                            out.push_str("</li>\n");
                        }
                        out.push_str(if top_ordered { "</ol>\n" } else { "</ul>\n" });
                        stack.pop();
                    } else {
                        break;
                    }
                }
                if stack.last().is_none_or(|&(top_indent, _, _)| indent > top_indent) {
                    if stack.last().is_some_and(|&(_, _, open_li)| open_li) {
                        out.push('\n');
                    }
                    out.push_str(if ordered { "<ol>\n" } else { "<ul>\n" });
                    stack.push((indent, ordered, false));
                } else if let Some(top) = stack.last_mut()
                    && top.2
                {
                    out.push_str("</li>\n");
                    top.2 = false;
                }

                let li_open = if let Some(anchor_key) = extract_bib_anchor_id(&text) {
                    format!("  <li id=\"ref-{}\">", escape_html(anchor_key))
                } else {
                    "  <li>".to_string()
                };
                out.push_str(&li_open);
                out.push_str(&render_list_item_html(&text, asset_data_uris, warnings));
                if let Some(top) = stack.last_mut() {
                    top.2 = true;
                }
            }
            while let Some((_, top_ordered, open_li)) = stack.pop() {
                if open_li {
                    out.push_str("</li>\n");
                }
                out.push_str(if top_ordered { "</ol>\n" } else { "</ul>\n" });
            }
            continue;
        }

        // 9. Paragraph
        let mut para = Vec::new();
        while i < lines.len() {
            let cur = lines[i];
            let t = cur.trim();
            if t.is_empty() {
                break;
            }
            if i > 0
                && !para.is_empty()
                && (parse_atx_heading(t).is_some()
                    || parse_fence_open(cur.trim_start()).is_some()
                    || cur.trim_start().starts_with("$$")
                    || cur.trim_start().starts_with('>')
                    || is_horizontal_rule(t)
                    || parse_list_item(cur).is_some()
                    || (parse_bracket_paren_span(t, "![").is_some_and(|(_, _, c)| c == t.len()))
                    || (i + 1 < lines.len()
                        && cur.contains('|')
                        && parse_table_separator(lines[i + 1]).is_some()))
            {
                break;
            }
            para.push(t);
            i += 1;
        }
        if !para.is_empty() {
            out.push_str(&format!(
                "<p>{}</p>\n",
                render_inline_markdown_ctx(&para.join(" "), asset_data_uris, warnings, true)
            ));
        }
    }

    out
}

fn inject_strict_csp_meta(html: &str) -> String {
    let csp_meta = format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">"
    );
    if let Some((_, head_gt)) = find_html_tag_open(html, "head") {
        let insert_at = head_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 2);
        out.push_str(&html[..insert_at]);
        out.push('\n');
        out.push_str(&csp_meta);
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((_, html_gt)) = find_html_tag_open(html, "html") {
        let insert_at = html_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..insert_at]);
        out.push_str("\n<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>");
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((_, doc_gt)) = find_html_tag_open(html, "!doctype") {
        let insert_at = doc_gt + 1;
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..insert_at]);
        out.push_str("\n<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>");
        out.push_str(&html[insert_at..]);
        return out;
    }
    if let Some((body_lt, _)) = find_html_tag_open(html, "body") {
        let mut out = String::with_capacity(html.len() + csp_meta.len() + 20);
        out.push_str(&html[..body_lt]);
        out.push_str("<head>\n");
        out.push_str(&csp_meta);
        out.push_str("\n</head>\n");
        out.push_str(&html[body_lt..]);
        return out;
    }
    format!("<head>\n{csp_meta}\n</head>\n{html}")
}

pub fn export_interactive_html(
    raw_html: &str,
    output_path: &Path,
    artifact_count: usize,
) -> AppResult<ExportResult> {
    let reescaped = reescape_ks_data_scripts(raw_html);
    let sanitized = validate_and_sanitize_html(&reescaped)?;
    let inlined = inline_sandbox_libs(&sanitized.html)?;
    let with_csp = inject_strict_csp_meta(&inlined);

    let bytes_written = atomic_write_bytes(output_path, with_csp.as_bytes())?;

    let mut warnings = Vec::new();
    if !sanitized.stripped_external_refs.is_empty() {
        warnings.push("external_refs_stripped".to_string());
    }

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Html,
        bytes_written,
        artifact_count,
        missing_citations: 0,
        warnings,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_html(
    title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    export_markdown_html_with_bibliography(
        title,
        content_md,
        citations,
        None,
        include_citations,
        out_lang,
        output_path,
        artifact_count,
        allowed_asset_root,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_html_with_bibliography(
    title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    let preprocessed = preprocess_knowstar_doc_with_bib(
        content_md,
        citations,
        bibliography,
        include_citations,
        out_lang,
        PreprocessTarget::MarkdownZip,
        allowed_asset_root,
    );

    let mut warnings = preprocessed.warnings;
    let mut asset_data_uris: HashMap<String, String> = HashMap::new();
    for asset in &preprocessed.assets {
        let ext_hint = asset
            .source_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        if let Some(ref transcoded) = asset.transcoded_bytes {
            let mime = if asset.archive_rel_path.ends_with(".svg") {
                "image/svg+xml"
            } else {
                "image/png"
            };
            asset_data_uris.insert(
                asset.archive_rel_path.clone(),
                format!("data:{mime};base64,{}", STANDARD.encode(transcoded)),
            );
        } else if let Ok(raw_bytes) = read_bounded_local_image(&asset.source_path)
            && let Ok(prepared) = prepare_typst_local_image(&raw_bytes, ext_hint.as_deref())
        {
            let (mime, payload) = match (prepared.ext, prepared.transcoded_png.as_deref()) {
                (_, Some(png_bytes)) => ("image/png", png_bytes),
                ("png", None) => ("image/png", raw_bytes.as_slice()),
                ("jpg" | "jpeg", None) => ("image/jpeg", raw_bytes.as_slice()),
                ("gif", None) => ("image/gif", raw_bytes.as_slice()),
                ("webp", None) => ("image/webp", raw_bytes.as_slice()),
                ("svg", None) => ("image/svg+xml", raw_bytes.as_slice()),
                _ => ("image/png", raw_bytes.as_slice()),
            };
            asset_data_uris.insert(
                asset.archive_rel_path.clone(),
                format!("data:{mime};base64,{}", STANDARD.encode(payload)),
            );
        } else {
            push_unique_warning(&mut warnings, "asset_skipped");
        }
    }

    let is_zh = out_lang.to_ascii_lowercase().starts_with("zh");
    let body_html = markdown_to_html_body_with_assets(
        &preprocessed.markdown,
        is_zh,
        &asset_data_uris,
        &mut warnings,
    );
    let html_lang = if is_zh { "zh-CN" } else { "en" };
    let escaped_title = escape_html(title);

    let full_html = format!(
        r#"<!doctype html>
<html lang="{html_lang}">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>{escaped_title}</title>
  <style>
    :root {{ color-scheme: light dark; }}
    body {{
      font-family: "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans SC", system-ui, -apple-system, sans-serif;
      max-width: 860px;
      margin: 2rem auto;
      padding: 0 1.25rem;
      line-height: 1.7;
      color: #1e293b;
      background: #ffffff;
    }}
    @media (prefers-color-scheme: dark) {{
      body {{ color: #e2e8f0; background: #0f172a; }}
      blockquote {{ background: #1e293b; border-left-color: #60a5fa; }}
      pre, code, th {{ background: #1e293b; }}
      table, th, td, hr {{ border-color: #334155; }}
      a {{ color: #93c5fd; }}
    }}
    h1, h2, h3, h4 {{ line-height: 1.35; margin-top: 1.5em; }}
    a {{ color: #2563eb; text-decoration: underline; }}
    blockquote {{
      margin: 1rem 0;
      padding: 0.75rem 1rem;
      border-left: 4px solid #3b82f6;
      background: #f8fafc;
      border-radius: 0 6px 6px 0;
    }}
    blockquote.callout-tip {{ border-left-color: #10b981; }}
    blockquote.callout-important {{ border-left-color: #8b5cf6; }}
    blockquote.callout-warning {{ border-left-color: #f59e0b; }}
    blockquote.callout-caution {{ border-left-color: #ef4444; }}
    .callout-title {{ font-weight: 600; margin-bottom: 0.35rem; }}
    .table-wrap {{ overflow-x: auto; margin: 1rem 0; }}
    table {{ border-collapse: collapse; width: 100%; font-size: 0.95em; }}
    th, td {{ border: 1px solid #cbd5e1; padding: 0.45rem 0.7rem; vertical-align: top; }}
    th {{ background: #f1f5f9; font-weight: 600; }}
    figure {{ margin: 1.25rem 0; text-align: center; }}
    img {{ max-width: 100%; height: auto; border-radius: 4px; }}
    figcaption {{ font-size: 0.88em; color: #64748b; margin-top: 0.4rem; }}
    .math-block {{
      margin: 1rem 0;
      padding: 0.6rem 0.75rem;
      overflow-x: auto;
      text-align: center;
      white-space: pre-wrap;
      font-family: "Cambria Math", "Latin Modern Math", ui-monospace, serif;
    }}
    .math-inline {{
      font-family: "Cambria Math", "Latin Modern Math", ui-monospace, serif;
    }}
    pre {{
      padding: 0.9rem 1rem;
      background: #f1f5f9;
      border-radius: 6px;
      overflow-x: auto;
    }}
    code {{
      font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 0.9em;
      padding: 0.1em 0.3em;
      background: #f1f5f9;
      border-radius: 4px;
    }}
    pre code {{ padding: 0; background: transparent; }}
    hr {{ border: none; border-top: 1px solid #e2e8f0; margin: 1.5rem 0; }}
  </style>
</head>
<body>
{body_html}
</body>
</html>
"#
    );

    let bytes_written = atomic_write_bytes(output_path, full_html.as_bytes())?;

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Html,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use crate::research::bibtex::build_academic_bibliography;
    use crate::research::types::PaperCreateInput;

    use super::*;

    #[test]
    fn export_interactive_html_inlines_whitelisted_libs_and_strips_external_scripts() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("interactive.html");
        let raw = r#"<!doctype html>
<html>
<head>
  <link rel="stylesheet" href="ks-lib://katex">
  <script src="ks-lib://katex"></script>
  <script src="https://evil.com/steal.js"></script>
</head>
<body><div id="root">Offline Interactive</div></body>
</html>"#;

        let res = export_interactive_html(raw, &out_file, 1).unwrap();
        assert_eq!(res.format, ExportFormat::Html);
        assert!(res.warnings.contains(&"external_refs_stripped".to_string()));
        let written = std::fs::read_to_string(&out_file).unwrap();
        assert!(!written.contains("https://evil.com"));
        assert!(!written.contains("ks-lib://"));
        assert!(written.contains("data-ks-lib=\"katex\""));
        assert!(written.contains("Offline Interactive"));
        assert!(written.contains(&format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">"
        )));
    }

    #[test]
    fn export_markdown_html_renders_offline_document_with_citations() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("notes.html");
        let mut citations = HashMap::new();
        citations.insert(
            "ck_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_1".to_string(),
                material_id: "mat_1".to_string(),
                material_title: "Calculus".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Limits".to_string(),
                page_start: 2,
                page_end: 2,
                bbox_json: None,
                snippet: "Limit definition".to_string(),
            },
        );
        let res = export_markdown_html(
            "Lecture Notes",
            "# Lecture Notes\n\nKey theorem [[cite:ck_1|p.2]].\n",
            &citations,
            true,
            "en-US",
            &out_file,
            1,
            None,
        )
        .unwrap();
        assert_eq!(res.format, ExportFormat::Html);
        assert_eq!(res.missing_citations, 0);
        let html = std::fs::read_to_string(&out_file).unwrap();
        assert!(html.contains("<h1>Lecture Notes</h1>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("Calculus"));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
    }

    #[test]
    fn export_interactive_html_creates_head_instead_of_matching_header_and_reescapes_ks_data() {
        let dir = tempdir().unwrap();
        let out_file = dir.path().join("header_and_ks_data.html");
        let raw = r#"<!doctype html><html><header>Top</header><body><script type="application/json" id="ks-data">{"payload":"</script><script>alert(1)</script>"}</script><div>OK</div></body></html>"#;

        export_interactive_html(raw, &out_file, 1).unwrap();
        let written = std::fs::read_to_string(&out_file).unwrap();
        assert!(!written.contains("<header>\n<meta http-equiv=\"Content-Security-Policy\""));
        assert!(written.contains(&format!(
            "<head>\n<meta http-equiv=\"Content-Security-Policy\" content=\"{SANDBOX_CSP};\">\n</head>"
        )));
        assert!(!written.contains("</script><script>alert(1)</script>"));
        assert!(written.contains("\\u003c/script\\u003e\\u003cscript\\u003ealert(1)\\u003c/script\\u003e"));
    }

    #[test]
    fn export_markdown_html_renders_tables_callouts_links_images_nested_lists_math_and_bib() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let dir = tempdir().unwrap();
        let img_path = dir.path().join("chart.png");
        std::fs::write(&img_path, VALID_1X1_PNG).unwrap();

        let conn = crate::db::open_memory().unwrap();
        let paper = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec!["Ashish Vaswani".to_string()]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        let bib = build_academic_bibliography(&[paper]);

        let md = format!(
            concat!(
                "# C#\n\n",
                "Safe [Rust Docs](https://doc.rust-lang.org) and blocked [XSS](javascript:alert(1)).\n\n",
                "Cite @vaswani2017attention with inline math $a_1 * b_2 < c$:\n\n",
                "$$\nE = mc^2 - 1\n$$\n\n",
                "> [!TIP] Callout Heading\n",
                "> - Outer bullet\n",
                ">   1. Nested ordered\n\n",
                "| Col A | Col B |\n",
                "| :--- | ---: |\n",
                "| **v1** | 42 |\n\n",
                "![Chart Caption]({})\n",
            ),
            img_path.display()
        );

        let out_html = dir.path().join("full.html");
        let res = export_markdown_html_with_bibliography(
            "Rich HTML",
            &md,
            &HashMap::new(),
            Some(&bib),
            true,
            "en-US",
            &out_html,
            1,
            Some(dir.path()),
        )
        .unwrap();

        assert!(res.warnings.is_empty(), "unexpected warnings: {:?}", res.warnings);
        let html = std::fs::read_to_string(&out_html).unwrap();
        assert!(html.contains("<h1>C#</h1>"));
        assert!(html.contains(
            "<a href=\"https://doc.rust-lang.org\" target=\"_blank\" rel=\"noopener noreferrer\">Rust Docs</a>"
        ));
        assert!(!html.contains("javascript:alert"));
        assert!(html.contains("<span class=\"math-inline\">$a_1 * b_2 &lt; c$</span>"));
        assert!(html.contains("<div class=\"math-block\">$$\nE = mc^2 - 1\n$$</div>"));
        assert!(html.contains("<blockquote class=\"callout callout-tip\">"));
        assert!(html.contains("<ul>\n  <li>Outer bullet\n<ol>\n  <li>Nested ordered</li>\n</ol>\n</li>\n</ul>"));
        assert!(html.contains("<table>"));
        assert!(html.contains("<th style=\"text-align: right\">Col B</th>"));
        assert!(html.contains("<td><strong>v1</strong></td>"));
        assert!(html.contains("<figure><img src=\"data:image/png;base64,"));
        assert!(html.contains("<figcaption>Chart Caption</figcaption></figure>"));
        assert!(html.contains("<a href=\"#ref-vaswani2017attention\">@vaswani2017attention</a>"));
        assert!(html.contains("<li id=\"ref-vaswani2017attention\">"));
        assert!(html.contains("Attention Is All You Need"));
    }

    #[test]
    fn resolve_html_image_src_handles_multibyte_utf8_without_panicking() {
        let assets = HashMap::new();
        let mut warnings = Vec::new();
        assert!(resolve_html_image_src("图表.png", &assets, &mut warnings).is_none());
        assert!(resolve_html_image_src("属性", &assets, &mut warnings).is_none());
        assert!(resolve_html_image_src("a图表", &assets, &mut warnings).is_none());
        assert!(warnings.contains(&"asset_skipped".to_string()));

        let rendered = render_inline_markdown_ctx(
            "图 ![图解](图表.png) 与 ![属](属性)",
            &assets,
            &mut warnings,
            true,
        );
        assert!(rendered.contains("[图解]"));
        assert!(rendered.contains("[属]"));
    }

    #[test]
    fn export_markdown_html_neutralizes_unclosed_display_math_without_swallowing_trailing_blocks() {
        let dir = tempdir().unwrap();
        let out_html = dir.path().join("unclosed_math.html");
        let md = concat!(
            "# Title\n\n",
            "$$ unclosed_expr\n\n",
            "```rust\n",
            "fn ok() {}\n",
            "```\n\n",
            "Trailing paragraph.\n",
        );

        export_markdown_html(
            "Unclosed Math",
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_html,
            1,
            Some(dir.path()),
        )
        .unwrap();

        let html = std::fs::read_to_string(&out_html).unwrap();
        assert!(!html.contains("<div class=\"math-block\">"));
        assert!(html.contains("<p>$$ unclosed_expr</p>"));
        assert!(html.contains("<pre><code class=\"language-rust\">fn ok() {}</code></pre>"));
        assert!(html.contains("<p>Trailing paragraph.</p>"));

        // Direct HTML renderer guard on raw unclosed `$$` must never emit `<div class="math-block">`
        let mut raw_warnings = Vec::new();
        let raw_eof_html = markdown_to_html_body_with_assets(
            "$$\nx^2 + 1\n\nTrailing text without close.\n",
            false,
            &HashMap::new(),
            &mut raw_warnings,
        );
        assert!(!raw_eof_html.contains("<div class=\"math-block\">"));
        assert!(raw_eof_html.contains("<p>Trailing text without close.</p>"));

        // Orphan standalone `$$` with zero formula lines escapes cleanly without math-block
        let out_orphan = dir.path().join("unclosed_orphan.html");
        export_markdown_html(
            "Unclosed Orphan",
            "$$\n\nTrailing text without close.\n",
            &HashMap::new(),
            false,
            "en-US",
            &out_orphan,
            1,
            Some(dir.path()),
        )
        .unwrap();
        let html_orphan = std::fs::read_to_string(&out_orphan).unwrap();
        assert!(!html_orphan.contains("<div class=\"math-block\">"));
        assert!(html_orphan.contains("<p>Trailing text without close.</p>"));

        // Unclosed single-paragraph `$$\nx^2 + 1` before blank line is bounded to that paragraph (R8-02)
        let out_eof = dir.path().join("unclosed_eof.html");
        export_markdown_html(
            "Unclosed EOF",
            "$$\nx^2 + 1\n\nTrailing text without close.\n",
            &HashMap::new(),
            false,
            "en-US",
            &out_eof,
            1,
            Some(dir.path()),
        )
        .unwrap();
        let html_eof = std::fs::read_to_string(&out_eof).unwrap();
        assert!(html_eof.contains("<div class=\"math-block\">$$\nx^2 + 1\n$$</div>"));
        assert!(html_eof.contains("<p>Trailing text without close.</p>"));
    }

    #[test]
    fn split_pipe_table_row_preserves_columns_with_escaped_currency_and_double_dollar_math() {
        let cells = split_pipe_table_row("| 成本 \\$100 | $E=mc^2$ |");
        assert_eq!(cells, vec!["成本 \\$100", "$E=mc^2$"]);

        let cells_double = split_pipe_table_row("| 行列式 | $$|A| = 0$$ |");
        assert_eq!(cells_double, vec!["行列式", "$$|A| = 0$$"]);

        let dir = tempdir().unwrap();
        let out_html = dir.path().join("currency_table.html");
        let md = concat!(
            "| 项目 | 公式 |\n",
            "| --- | --- |\n",
            "| 成本 $100美元 | $E=mc^2$ |\n",
            "| 预算 \\$100 | $$|X - \\mu| < \\varepsilon$$ |\n",
        );
        export_markdown_html(
            "Currency Table",
            md,
            &HashMap::new(),
            false,
            "zh-CN",
            &out_html,
            1,
            Some(dir.path()),
        )
        .unwrap();
        let html = std::fs::read_to_string(&out_html).unwrap();
        assert!(html.contains("<td>成本 $100美元</td><td><span class=\"math-inline\">$E=mc^2$</span></td>"));
        assert!(html.contains("<td>预算 $100</td><td><span class=\"math-inline math-display\">$$|X - \\mu| &lt; \\varepsilon$$</span></td>"));
    }
}
