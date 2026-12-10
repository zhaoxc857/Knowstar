use rusqlite::OptionalExtension;

use crate::error::{AppError, AppResult};
use crate::interactive::types::SanitizedHtml;
use crate::settings::{Theme, get_settings};
use crate::state::AppState;

pub const SANDBOX_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'";

const MAX_SRCDOC_DEPTH: usize = 8;

pub const WHITELISTED_SANDBOX_LIBS: &[&str] = &["katex", "chart", "d3", "mermaid", "matter"];

pub const SANDBOX_KATEX_JS: &str = include_str!("../../assets/sandbox-libs/katex.js");
pub const SANDBOX_KATEX_CSS: &str = include_str!("../../assets/sandbox-libs/katex.css");
pub const SANDBOX_CHART_JS: &str = include_str!("../../assets/sandbox-libs/chart.js");
pub const SANDBOX_D3_JS: &str = include_str!("../../assets/sandbox-libs/d3.js");
pub const SANDBOX_MERMAID_JS: &str = include_str!("../../assets/sandbox-libs/mermaid.js");
pub const SANDBOX_MATTER_JS: &str = include_str!("../../assets/sandbox-libs/matter.js");

pub fn escape_json_for_script_tag(json_str: &str) -> String {
    let mut out = String::with_capacity(json_str.len() + 16);
    for ch in json_str.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

fn find_ascii_ci(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(haystack.len()));
    }
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    if from >= h_bytes.len() || n_bytes.len() > h_bytes.len() - from {
        return None;
    }
    for i in from..=(h_bytes.len() - n_bytes.len()) {
        if h_bytes[i..i + n_bytes.len()].eq_ignore_ascii_case(n_bytes) {
            return Some(i);
        }
    }
    None
}

fn find_html_comment_end(html: &str, comment_start: usize) -> Option<usize> {
    let after = html.get(comment_start + 4..)?;
    if after.starts_with('>') {
        Some(comment_start + 5)
    } else if after.starts_with("->") {
        Some(comment_start + 6)
    } else {
        after.find("-->").map(|rel| comment_start + 4 + rel + 3)
    }
}

fn validate_ks_lib_url(raw: &str) -> AppResult<()> {
    let norm = normalize_url_for_check(raw);
    if norm.len() >= "ks-lib://".len()
        && norm[.."ks-lib://".len()].eq_ignore_ascii_case("ks-lib://")
        && parse_ks_lib_name(&norm).is_none()
    {
        return Err(AppError::new(
            "sandbox_invalid",
            format!("Invalid sandbox HTML: disallowed ks-lib:// resource '{norm}'"),
        ));
    }
    Ok(())
}

fn validate_ks_lib_in_css(css: &str) -> AppResult<()> {
    let clean_comments = strip_css_comments(css);
    let bytes = clean_comments.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = skip_css_quoted_string(&clean_comments, i);
            continue;
        }
        if is_css_ident_start(&clean_comments, i) {
            let ident_end = read_css_ident_end(&clean_comments, i);
            let ident = &clean_comments[i..ident_end];
            if bytes.get(ident_end) == Some(&b'(') {
                let fn_name = decode_css_escapes(ident).to_ascii_lowercase();
                if fn_name == "url" {
                    if let Some(close_paren) = find_css_paren_end(&clean_comments, ident_end) {
                        let inner_raw = &clean_comments[ident_end + 1..close_paren];
                        let inner_unquoted = strip_outer_quotes(inner_raw.trim());
                        let css_decoded = decode_css_escapes(inner_unquoted);
                        validate_ks_lib_url(&css_decoded)?;
                        i = close_paren + 1;
                        continue;
                    }
                } else if (fn_name == "image-set" || fn_name == "-webkit-image-set")
                    && let Some(close_paren) = find_css_paren_end(&clean_comments, ident_end)
                {
                    let body = &clean_comments[ident_end + 1..close_paren];
                    for cand in split_css_top_level_commas(body) {
                        if let Some(u) = extract_image_set_candidate_url(cand) {
                            let css_decoded = decode_css_escapes(u);
                            validate_ks_lib_url(&css_decoded)?;
                        }
                    }
                    i = close_paren + 1;
                    continue;
                }
            }
            i = ident_end;
            continue;
        }
        let ch = clean_comments[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    Ok(())
}

pub fn validate_ks_lib_references(html: &str) -> AppResult<()> {
    let mut i = 0usize;
    while i < html.len() {
        let Some(lt_pos) = html[i..].find('<').map(|p| i + p) else {
            break;
        };
        if html[lt_pos..].starts_with("<!--")
            && let Some(end) = find_html_comment_end(html, lt_pos)
        {
            i = end;
            continue;
        }
        let Some(gt_pos) = find_tag_end(html, lt_pos) else {
            break;
        };
        let tag_inner = &html[lt_pos + 1..gt_pos];
        if tag_inner.trim_start().starts_with('/') {
            i = gt_pos + 1;
            continue;
        }
        let (tag_name, attrs) = parse_tag_attrs(tag_inner);
        for attr in attrs {
            if !attr.has_value {
                continue;
            }
            let name_lower = attr.name.to_ascii_lowercase();
            if matches!(
                name_lower.as_str(),
                "src" | "href" | "xlink:href" | "data"
            ) {
                validate_ks_lib_url(attr.raw_value)?;
            } else if name_lower == "style" {
                let decoded_style = decode_html_entities(attr.raw_value);
                validate_ks_lib_in_css(&decoded_style)?;
            }
        }
        let is_self_closing = tag_inner.trim_end().ends_with('/');
        if !is_self_closing && tag_name.eq_ignore_ascii_case("script") {
            if let Some(close_lt) = find_ascii_ci(html, "</script", gt_pos + 1)
                && let Some(close_gt) = find_tag_end(html, close_lt)
            {
                i = close_gt + 1;
                continue;
            }
        } else if !is_self_closing
            && tag_name.eq_ignore_ascii_case("style")
            && let Some(close_lt) = find_ascii_ci(html, "</style", gt_pos + 1)
            && let Some(close_gt) = find_tag_end(html, close_lt)
        {
            validate_ks_lib_in_css(&html[gt_pos + 1..close_lt])?;
            i = close_gt + 1;
            continue;
        }
        i = gt_pos + 1;
    }
    Ok(())
}

/// Finds the end index (exclusive of `>`) of an HTML opening tag starting at `tag_start` (pointing to `<`).
/// Matches `parse_tag_attrs` quote rules so unquoted values containing `'` or `"` do not swallow later tags.
fn find_tag_end(html: &str, tag_start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = tag_start + 1;
    if i >= bytes.len() {
        return None;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'/' {
        i += 1;
    }
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' && bytes[i] != b'>' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'>' {
        return Some(i);
    }

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            return Some(i);
        }
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            return Some(i);
        }
        if bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                return None;
            }
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                i += 1;
            } else {
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'>' {
                    return Some(i);
                }
            }
        }
    }
    None
}

fn extract_tag_name(tag_inner: &str) -> &str {
    let trimmed = tag_inner.trim_start();
    let end = trimmed
        .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
        .unwrap_or(trimmed.len());
    &trimmed[..end]
}

#[derive(Debug, Clone, Copy)]
struct ParsedAttr<'a> {
    name: &'a str,
    raw_value: &'a str,
    has_value: bool,
    full_start: usize,
    full_end: usize,
}

fn parse_tag_attrs(tag_inner: &str) -> (&str, Vec<ParsedAttr<'_>>) {
    let bytes = tag_inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let tag_start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    let tag_name = &tag_inner[tag_start..i];
    let mut attrs = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let full_start = i;
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &tag_inner[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let (raw_value, has_value) = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = &tag_inner[v_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                (v, true)
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                (&tag_inner[v_start..i], true)
            }
        } else {
            ("", false)
        };
        let full_end = i;
        if !name.is_empty() {
            attrs.push(ParsedAttr {
                name,
                raw_value,
                has_value,
                full_start,
                full_end,
            });
        }
    }

    (tag_name, attrs)
}

fn extract_attr(tag_inner: &str, attr_name: &str) -> Option<String> {
    let (_, attrs) = parse_tag_attrs(tag_inner);
    attrs
        .into_iter()
        .find(|a| a.name.eq_ignore_ascii_case(attr_name))
        .map(|a| a.raw_value.to_string())
}

pub fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;

    while i < raw.len() {
        if bytes[i] == b'&' {
            let rest = &raw[i + 1..];
            if let Some(after_hash) = rest.strip_prefix('#') {
                if let Some(after_hex) = after_hash
                    .strip_prefix('x')
                    .or_else(|| after_hash.strip_prefix('X'))
                {
                    let total_hex = after_hex
                        .bytes()
                        .take_while(|b| b.is_ascii_hexdigit())
                        .count();
                    let digits = &after_hex[..total_hex];
                    let sig = digits.trim_start_matches('0');
                    if total_hex > 0
                        && !sig.is_empty()
                        && sig.len() <= 6
                        && let Ok(cp) = u32::from_str_radix(sig, 16)
                        && cp != 0
                        && let Some(ch) = char::from_u32(cp)
                    {
                        out.push(ch);
                        let semi = if after_hex.as_bytes().get(total_hex) == Some(&b';') {
                            1
                        } else {
                            0
                        };
                        i += 3 + total_hex + semi;
                        continue;
                    }
                } else {
                    let total_dec = after_hash
                        .bytes()
                        .take_while(|b| b.is_ascii_digit())
                        .count();
                    let digits = &after_hash[..total_dec];
                    let sig = digits.trim_start_matches('0');
                    if total_dec > 0
                        && !sig.is_empty()
                        && sig.len() <= 7
                        && let Ok(cp) = sig.parse::<u32>()
                        && cp != 0
                        && let Some(ch) = char::from_u32(cp)
                    {
                        out.push(ch);
                        let semi = if after_hash.as_bytes().get(total_dec) == Some(&b';') {
                            1
                        } else {
                            0
                        };
                        i += 2 + total_dec + semi;
                        continue;
                    }
                }
            } else if let Some(semi_rel) = rest.find(';')
                && semi_rel > 0
                && semi_rel <= 12
            {
                let entity = &rest[..semi_rel];
                let decoded = match entity.to_ascii_lowercase().as_str() {
                    "colon" => Some(':'),
                    "sol" => Some('/'),
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "tab" => Some('\t'),
                    "newline" => Some('\n'),
                    "nbsp" => Some(' '),
                    "num" => Some('#'),
                    "lpar" => Some('('),
                    "rpar" => Some(')'),
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i += 1 + semi_rel + 1;
                    continue;
                }
            }
        }

        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn normalize_url_for_check(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    decoded
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect::<String>()
        .trim()
        .to_string()
}

fn is_external_url(raw: &str) -> bool {
    let lower = normalize_url_for_check(raw).to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("ftp://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("file://")
}

fn is_disallowed_external_script_src(raw: &str) -> bool {
    let norm = normalize_url_for_check(raw);
    if norm.is_empty() {
        return false;
    }
    let lower = norm.to_ascii_lowercase();
    if lower.starts_with("ks-lib://")
        || lower.starts_with("data:text/javascript")
        || lower.starts_with("data:application/javascript")
    {
        return false;
    }
    true
}

fn skip_css_quoted_string(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let q = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == q {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn strip_css_comments(css: &str) -> String {
    if !css.contains("/*") {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let end = skip_css_quoted_string(css, i);
            out.push_str(&css[i..end]);
            i = end;
            continue;
        }
        if css[i..].starts_with("/*") {
            if let Some(end_rel) = css[i + 2..].find("*/") {
                out.push(' ');
                i = i + 2 + end_rel + 2;
            } else {
                break;
            }
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_css_escapes(raw: &str) -> String {
    if !raw.contains('\\') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 >= bytes.len() {
                out.push('\\');
                break;
            }
            let hex_len = bytes[i + 1..]
                .iter()
                .take(6)
                .take_while(|b| b.is_ascii_hexdigit())
                .count();
            if hex_len > 0 {
                let hex_str = &raw[i + 1..i + 1 + hex_len];
                if let Ok(cp) = u32::from_str_radix(hex_str, 16) {
                    let ch = if cp == 0 || cp > 0x10FFFF {
                        '\u{FFFD}'
                    } else {
                        char::from_u32(cp).unwrap_or('\u{FFFD}')
                    };
                    out.push(ch);
                }
                i += 1 + hex_len;
                if i < bytes.len() && bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else if i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
                {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'\r' && bytes.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
            if matches!(bytes[i + 1], b'\n' | b'\r' | 0x0c) {
                i += 2;
                continue;
            }
            let ch = raw[i + 1..].chars().next().unwrap();
            out.push(ch);
            i += 1 + ch.len_utf8();
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_disallowed_css_url(raw: &str) -> bool {
    let css_decoded = decode_css_escapes(raw);
    let norm = normalize_url_for_check(&css_decoded);
    let lower = norm.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("//")
        || lower.starts_with("ftp://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("file://")
        || lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
}

fn strip_outer_quotes(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn is_css_ident_start(css: &str, i: usize) -> bool {
    let bytes = css.as_bytes();
    let b = bytes[i];
    b.is_ascii_alphabetic() || b == b'-' || b == b'_' || b == b'\\' || !b.is_ascii()
}

fn read_css_ident_end(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            if i + 1 >= bytes.len() {
                return i + 1;
            }
            let hex_len = bytes[i + 1..]
                .iter()
                .take(6)
                .take_while(|c| c.is_ascii_hexdigit())
                .count();
            if hex_len > 0 {
                i += 1 + hex_len;
                if i < bytes.len() && bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else if i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
                {
                    i += 1;
                }
            } else {
                let ch = css[i + 1..].chars().next().unwrap();
                i += 1 + ch.len_utf8();
            }
        } else if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || !b.is_ascii() {
            let ch = css[i..].chars().next().unwrap();
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    i
}

fn find_css_paren_end(css: &str, open_paren: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut i = open_paren + 1;
    let mut depth = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = skip_css_quoted_string(css, i);
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn split_css_top_level_commas(body: &str) -> Vec<&str> {
    let bytes = body.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = skip_css_quoted_string(body, i);
            continue;
        }
        if b == b'(' {
            depth += 1;
        } else if b == b')' {
            depth = depth.saturating_sub(1);
        } else if b == b',' && depth == 0 {
            parts.push(&body[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    parts.push(&body[start..]);
    parts
}

fn extract_image_set_candidate_url(cand: &str) -> Option<&str> {
    let trimmed = cand.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        let end = skip_css_quoted_string(trimmed, 0);
        return Some(strip_outer_quotes(&trimmed[..end]));
    }
    if is_css_ident_start(trimmed, 0) {
        let ident_end = read_css_ident_end(trimmed, 0);
        if trimmed.as_bytes().get(ident_end) == Some(&b'(')
            && decode_css_escapes(&trimmed[..ident_end]).eq_ignore_ascii_case("url")
            && let Some(close_paren) = find_css_paren_end(trimmed, ident_end)
        {
            return Some(strip_outer_quotes(trimmed[ident_end + 1..close_paren].trim()));
        }
    }
    trimmed.split_ascii_whitespace().next()
}

fn is_disallowed_css_import_stmt(stmt: &str) -> bool {
    let decoded = decode_css_escapes(stmt);
    let norm = normalize_url_for_check(&decoded);
    let lower = norm.to_ascii_lowercase();
    if lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("ftp://")
        || lower.contains("ws://")
        || lower.contains("wss://")
        || lower.contains("file://")
        || lower.contains("javascript:")
        || lower.contains("vbscript:")
    {
        return true;
    }
    // Check protocol-relative `//` inside @import target (string or url(...))
    let bytes = lower.as_bytes();
    for (idx, w) in bytes.windows(2).enumerate() {
        if w == b"//" {
            let prev = idx.checked_sub(1).map(|p| bytes[p]);
            if matches!(prev, None | Some(b' ' | b'\t' | b'"' | b'\'' | b'(')) {
                return true;
            }
        }
    }
    false
}

fn find_css_import_stmt_end(css: &str, start: usize) -> usize {
    let bytes = css.as_bytes();
    let mut i = start;
    let mut paren_depth = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' {
            i = skip_css_quoted_string(css, i);
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
        } else if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
        } else if paren_depth == 0 {
            if b == b';' {
                return i + 1;
            }
            if b == b'\n' {
                return i + 1;
            }
            if b == b'}' {
                return i;
            }
        }
        i += 1;
    }
    bytes.len()
}

fn sanitize_style_body(css: &str, stripped: &mut Vec<String>) -> String {
    let clean_comments = strip_css_comments(css);
    let mut out = String::with_capacity(clean_comments.len());
    let bytes = clean_comments.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let end = skip_css_quoted_string(&clean_comments, i);
            out.push_str(&clean_comments[i..end]);
            i = end;
            continue;
        }
        if b == b'@' && i + 1 < bytes.len() && is_css_ident_start(&clean_comments, i + 1) {
            let ident_end = read_css_ident_end(&clean_comments, i + 1);
            if decode_css_escapes(&clean_comments[i + 1..ident_end]).eq_ignore_ascii_case("import")
            {
                let stmt_end = find_css_import_stmt_end(&clean_comments, ident_end);
                let stmt = &clean_comments[i..stmt_end];
                if is_disallowed_css_import_stmt(stmt) {
                    stripped.push(stmt.trim().to_string());
                } else {
                    out.push_str(stmt);
                }
                i = stmt_end;
                continue;
            }
        }
        if is_css_ident_start(&clean_comments, i) {
            let ident_end = read_css_ident_end(&clean_comments, i);
            let ident = &clean_comments[i..ident_end];
            if bytes.get(ident_end) == Some(&b'(') {
                let fn_name = decode_css_escapes(ident).to_ascii_lowercase();
                if fn_name == "url" {
                    if let Some(close_paren) = find_css_paren_end(&clean_comments, ident_end) {
                        let inner_raw = &clean_comments[ident_end + 1..close_paren];
                        let inner = strip_outer_quotes(inner_raw.trim());
                        if is_disallowed_css_url(inner) {
                            stripped.push(normalize_url_for_check(&decode_css_escapes(inner)));
                            out.push_str("url(about:blank)");
                        } else {
                            out.push_str(&clean_comments[i..=close_paren]);
                        }
                        i = close_paren + 1;
                        continue;
                    }
                } else if (fn_name == "image-set" || fn_name == "-webkit-image-set")
                    && let Some(close_paren) = find_css_paren_end(&clean_comments, ident_end)
                {
                    let body = &clean_comments[ident_end + 1..close_paren];
                    let mut kept = Vec::new();
                    let mut any_stripped = false;
                    for cand in split_css_top_level_commas(body) {
                        if let Some(u) = extract_image_set_candidate_url(cand)
                            && is_disallowed_css_url(u)
                        {
                            stripped.push(normalize_url_for_check(&decode_css_escapes(u)));
                            any_stripped = true;
                        } else if !cand.trim().is_empty() {
                            kept.push(cand.trim());
                        }
                    }
                    if any_stripped {
                        if kept.is_empty() {
                            out.push_str("url(about:blank)");
                        } else {
                            out.push_str(ident);
                            out.push('(');
                            out.push_str(&kept.join(", "));
                            out.push(')');
                        }
                    } else {
                        out.push_str(&clean_comments[i..=close_paren]);
                    }
                    i = close_paren + 1;
                    continue;
                }
            }
            out.push_str(ident);
            i = ident_end;
            continue;
        }
        let ch = clean_comments[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn escape_html_attr_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_srcset_value(raw: &str, stripped: &mut Vec<String>) -> Option<String> {
    let decoded = decode_html_entities(raw);
    let bytes = decoded.as_bytes();
    let mut i = 0usize;
    let mut kept = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let url_start = i;
        let is_data_uri = decoded[i..].len() >= 5 && decoded[i..i + 5].eq_ignore_ascii_case("data:");
        let mut saw_data_comma = false;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            if bytes[i] == b',' {
                if is_data_uri && !saw_data_comma {
                    saw_data_comma = true;
                } else {
                    break;
                }
            }
            i += 1;
        }
        let url_part = decoded[url_start..i].trim();

        let desc_start = i;
        while i < bytes.len() && bytes[i] != b',' {
            i += 1;
        }
        let descriptor = decoded[desc_start..i].trim();
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        }

        if url_part.is_empty() {
            continue;
        }
        if is_external_url(url_part) {
            stripped.push(url_part.to_string());
        } else if descriptor.is_empty() {
            kept.push(url_part.to_string());
        } else {
            kept.push(format!("{url_part} {descriptor}"));
        }
    }

    if kept.is_empty() {
        None
    } else {
        Some(kept.join(", "))
    }
}

fn sanitize_generic_tag(
    tag_inner: &str,
    stripped: &mut Vec<String>,
    depth: usize,
) -> AppResult<String> {
    let (tag_name, attrs) = parse_tag_attrs(tag_inner);
    if attrs.is_empty() {
        return Ok(format!("<{tag_inner}>"));
    }

    let is_svg_ref_tag = tag_name.eq_ignore_ascii_case("use")
        || tag_name.eq_ignore_ascii_case("image")
        || tag_name.eq_ignore_ascii_case("feImage");
    let is_nav_link_tag =
        tag_name.eq_ignore_ascii_case("a") || tag_name.eq_ignore_ascii_case("area");
    let is_iframe_tag = tag_name.eq_ignore_ascii_case("iframe");

    let mut mutated = false;
    let mut rebuilt_attrs = Vec::with_capacity(attrs.len());

    for attr in &attrs {
        let name_lower = attr.name.to_ascii_lowercase();
        let val = attr.raw_value;

        if name_lower == "style" && attr.has_value {
            let decoded_style = decode_html_entities(val);
            let before_len = stripped.len();
            let clean_style = sanitize_style_body(&decoded_style, stripped);
            if stripped.len() != before_len || clean_style != decoded_style {
                mutated = true;
                rebuilt_attrs.push(format!("style=\"{}\"", escape_html_attr_value(&clean_style)));
                continue;
            }
        } else if is_iframe_tag && name_lower == "srcdoc" && attr.has_value {
            let decoded_srcdoc = decode_html_entities(val);
            if !decoded_srcdoc.trim().is_empty() {
                if depth >= MAX_SRCDOC_DEPTH {
                    stripped.push("iframe-srcdoc-depth".to_string());
                    mutated = true;
                    continue;
                }
                let inner_sanitized =
                    validate_and_sanitize_html_with_depth(&decoded_srcdoc, depth + 1)?;
                if !inner_sanitized.stripped_external_refs.is_empty()
                    || inner_sanitized.html != decoded_srcdoc
                {
                    stripped.extend(inner_sanitized.stripped_external_refs);
                    mutated = true;
                    rebuilt_attrs.push(format!(
                        "srcdoc=\"{}\"",
                        escape_html_attr_value(&inner_sanitized.html)
                    ));
                    continue;
                }
            }
        } else if name_lower == "srcset" && attr.has_value {
            let before_len = stripped.len();
            let cleaned = sanitize_srcset_value(val, stripped);
            if stripped.len() != before_len {
                mutated = true;
                if let Some(kept) = cleaned {
                    rebuilt_attrs.push(format!("srcset=\"{}\"", escape_html_attr_value(&kept)));
                }
                continue;
            }
        } else if name_lower == "ping" && attr.has_value {
            let decoded_ping = decode_html_entities(val);
            let mut kept_tokens = Vec::new();
            let mut ping_stripped = false;
            for token in decoded_ping.split_ascii_whitespace() {
                if is_external_url(token) {
                    stripped.push(normalize_url_for_check(token));
                    ping_stripped = true;
                } else {
                    kept_tokens.push(token);
                }
            }
            if ping_stripped {
                mutated = true;
                if !kept_tokens.is_empty() {
                    rebuilt_attrs.push(format!(
                        "ping=\"{}\"",
                        escape_html_attr_value(&kept_tokens.join(" "))
                    ));
                }
                continue;
            }
        } else if (name_lower == "src"
            || name_lower == "poster"
            || name_lower == "background"
            || name_lower == "data"
            || name_lower == "action"
            || name_lower == "formaction"
            || ((name_lower == "href" || name_lower == "xlink:href")
                && (is_svg_ref_tag || !is_nav_link_tag)))
            && attr.has_value
            && is_external_url(val)
        {
            stripped.push(normalize_url_for_check(val));
            mutated = true;
            continue;
        }

        rebuilt_attrs.push(tag_inner[attr.full_start..attr.full_end].to_string());
    }

    if !mutated {
        return Ok(format!("<{tag_inner}>"));
    }

    let is_self_closing = tag_inner.trim_end().ends_with('/');
    let mut out = String::from("<");
    out.push_str(tag_name);
    for a in rebuilt_attrs {
        out.push(' ');
        out.push_str(&a);
    }
    if is_self_closing {
        out.push_str(" />");
    } else {
        out.push('>');
    }
    Ok(out)
}

pub fn validate_and_sanitize_html(raw_html: &str) -> AppResult<SanitizedHtml> {
    validate_and_sanitize_html_with_depth(raw_html, 0)
}

fn validate_and_sanitize_html_with_depth(raw_html: &str, depth: usize) -> AppResult<SanitizedHtml> {
    if raw_html.trim().is_empty() {
        return Err(AppError::new(
            "sandbox_invalid",
            "Invalid sandbox HTML: HTML content cannot be empty",
        ));
    }

    validate_ks_lib_references(raw_html)?;

    let mut out = String::with_capacity(raw_html.len());
    let mut stripped_external_refs = Vec::new();
    let mut i = 0usize;

    while i < raw_html.len() {
        let Some(lt_pos) = raw_html[i..].find('<').map(|p| i + p) else {
            out.push_str(&raw_html[i..]);
            break;
        };
        out.push_str(&raw_html[i..lt_pos]);

        if raw_html[lt_pos..].starts_with("<!--")
            && let Some(end) = find_html_comment_end(raw_html, lt_pos)
        {
            out.push_str(&raw_html[lt_pos..end]);
            i = end;
            continue;
        }

        let Some(gt_pos) = find_tag_end(raw_html, lt_pos) else {
            out.push_str(&raw_html[lt_pos..]);
            break;
        };

        let tag_inner = &raw_html[lt_pos + 1..gt_pos];
        let is_closing = tag_inner.trim_start().starts_with('/');
        if is_closing {
            out.push_str(&raw_html[lt_pos..=gt_pos]);
            i = gt_pos + 1;
            continue;
        }

        let tag_name = extract_tag_name(tag_inner);
        let is_self_closing = tag_inner.trim_end().ends_with('/');

        if tag_name.eq_ignore_ascii_case("script") {
            let script_url = extract_attr(tag_inner, "src")
                .or_else(|| extract_attr(tag_inner, "href"))
                .or_else(|| extract_attr(tag_inner, "xlink:href"));
            if let Some(ref raw_u) = script_url {
                validate_ks_lib_url(raw_u)?;
            }

            let body_start = gt_pos + 1;
            let body_end_and_close = if is_self_closing {
                None
            } else {
                find_ascii_ci(raw_html, "</script", body_start).and_then(|close_lt| {
                    find_tag_end(raw_html, close_lt).map(|close_gt| (close_lt, close_gt + 1))
                })
            };

            if let Some(src_val) = script_url
                && is_disallowed_external_script_src(&src_val)
            {
                stripped_external_refs.push(normalize_url_for_check(&src_val));
                i = body_end_and_close
                    .map(|(_, after_close)| after_close)
                    .unwrap_or(gt_pos + 1);
                continue;
            }

            if let Some((_, after_close)) = body_end_and_close {
                out.push_str(&raw_html[lt_pos..after_close]);
                i = after_close;
            } else {
                out.push_str(&raw_html[lt_pos..=gt_pos]);
                i = gt_pos + 1;
            }
            continue;
        }

        if tag_name.eq_ignore_ascii_case("style") {
            out.push_str(&raw_html[lt_pos..=gt_pos]);
            if !is_self_closing {
                let body_start = gt_pos + 1;
                if let Some(close_lt) = find_ascii_ci(raw_html, "</style", body_start)
                    && let Some(close_gt) = find_tag_end(raw_html, close_lt)
                {
                    let sanitized_css =
                        sanitize_style_body(&raw_html[body_start..close_lt], &mut stripped_external_refs);
                    out.push_str(&sanitized_css);
                    out.push_str(&raw_html[close_lt..=close_gt]);
                    i = close_gt + 1;
                    continue;
                }
            }
            i = gt_pos + 1;
            continue;
        }

        if tag_name.eq_ignore_ascii_case("link") {
            let link_url = extract_attr(tag_inner, "href")
                .or_else(|| extract_attr(tag_inner, "xlink:href"));
            if let Some(ref raw_u) = link_url {
                let decoded_u = normalize_url_for_check(raw_u);
                validate_ks_lib_url(raw_u)?;
                if is_external_url(raw_u) {
                    stripped_external_refs.push(decoded_u);
                    i = gt_pos + 1;
                    continue;
                }
            }
            if let Some(img_srcset) = extract_attr(tag_inner, "imagesrcset") {
                let before_len = stripped_external_refs.len();
                let _ = sanitize_srcset_value(&img_srcset, &mut stripped_external_refs);
                if stripped_external_refs.len() != before_len {
                    i = gt_pos + 1;
                    continue;
                }
            }
        }

        if tag_name.eq_ignore_ascii_case("iframe")
            || tag_name.eq_ignore_ascii_case("frame")
            || tag_name.eq_ignore_ascii_case("object")
            || tag_name.eq_ignore_ascii_case("embed")
            || tag_name.eq_ignore_ascii_case("base")
            || tag_name.eq_ignore_ascii_case("portal")
        {
            let ext_attr = extract_attr(tag_inner, "src")
                .or_else(|| extract_attr(tag_inner, "data"))
                .or_else(|| extract_attr(tag_inner, "href"))
                .or_else(|| extract_attr(tag_inner, "xlink:href"));
            let should_strip = tag_name.eq_ignore_ascii_case("base")
                || tag_name.eq_ignore_ascii_case("object")
                || tag_name.eq_ignore_ascii_case("embed")
                || ext_attr.as_deref().is_some_and(is_external_url);
            if should_strip {
                if let Some(ref u) = ext_attr {
                    stripped_external_refs.push(normalize_url_for_check(u));
                }
                if !is_self_closing
                    && let Some(close_lt) =
                        find_ascii_ci(raw_html, &format!("</{}", tag_name.to_ascii_lowercase()), gt_pos + 1)
                    && let Some(close_gt) = find_tag_end(raw_html, close_lt)
                {
                    i = close_gt + 1;
                    continue;
                }
                i = gt_pos + 1;
                continue;
            }
        }

        if tag_name.eq_ignore_ascii_case("meta")
            && let Some(http_equiv) = extract_attr(tag_inner, "http-equiv")
        {
            let norm_equiv = normalize_url_for_check(&http_equiv);
            if norm_equiv.eq_ignore_ascii_case("refresh") {
                stripped_external_refs.push("meta-refresh".to_string());
                i = gt_pos + 1;
                continue;
            }
            if norm_equiv.eq_ignore_ascii_case("content-security-policy") {
                i = gt_pos + 1;
                continue;
            }
        }

        out.push_str(&sanitize_generic_tag(tag_inner, &mut stripped_external_refs, depth)?);
        i = gt_pos + 1;
    }

    Ok(SanitizedHtml {
        html: out,
        stripped_external_refs,
    })
}

fn parse_ks_lib_name(url: &str) -> Option<&'static str> {
    let norm = normalize_url_for_check(url);
    if norm.len() <= "ks-lib://".len() || !norm[..9].eq_ignore_ascii_case("ks-lib://") {
        return None;
    }
    let name = norm[9..].trim_end_matches('/');
    match name.to_ascii_lowercase().as_str() {
        "katex" => Some("katex"),
        "chart" => Some("chart"),
        "d3" => Some("d3"),
        "mermaid" => Some("mermaid"),
        "matter" => Some("matter"),
        _ => None,
    }
}

pub fn inline_sandbox_libs(html: &str) -> AppResult<String> {
    validate_ks_lib_references(html)?;

    let mut out = String::with_capacity(html.len());
    let mut katex_css_injected = false;
    let mut i = 0usize;

    while i < html.len() {
        let Some(lt_pos) = html[i..].find('<').map(|p| i + p) else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..lt_pos]);

        if html[lt_pos..].starts_with("<!--")
            && let Some(end) = find_html_comment_end(html, lt_pos)
        {
            out.push_str(&html[lt_pos..end]);
            i = end;
            continue;
        }

        let Some(gt_pos) = find_tag_end(html, lt_pos) else {
            out.push_str(&html[lt_pos..]);
            break;
        };

        let tag_inner = &html[lt_pos + 1..gt_pos];
        let is_closing = tag_inner.trim_start().starts_with('/');
        if is_closing {
            out.push_str(&html[lt_pos..=gt_pos]);
            i = gt_pos + 1;
            continue;
        }

        let tag_name = extract_tag_name(tag_inner);
        let is_self_closing = tag_inner.trim_end().ends_with('/');

        if tag_name.eq_ignore_ascii_case("link")
            && let Some(href_val) = extract_attr(tag_inner, "href")
            && let Some(lib_name) = parse_ks_lib_name(&href_val)
        {
            if lib_name == "katex" && !katex_css_injected {
                out.push_str("<style data-ks-lib=\"katex\">");
                out.push_str(SANDBOX_KATEX_CSS);
                out.push_str("</style>");
                katex_css_injected = true;
            }
            i = gt_pos + 1;
            continue;
        }

        if tag_name.eq_ignore_ascii_case("script") {
            let body_start = gt_pos + 1;
            let body_end_and_close = if is_self_closing {
                None
            } else {
                find_ascii_ci(html, "</script", body_start).and_then(|close_lt| {
                    find_tag_end(html, close_lt).map(|close_gt| (close_lt, close_gt + 1))
                })
            };

            let script_url = extract_attr(tag_inner, "src")
                .or_else(|| extract_attr(tag_inner, "href"))
                .or_else(|| extract_attr(tag_inner, "xlink:href"));
            if let Some(ref raw_u) = script_url {
                validate_ks_lib_url(raw_u)?;
            }
            if let Some(src_val) = script_url
                && let Some(lib_name) = parse_ks_lib_name(&src_val)
            {
                match lib_name {
                    "katex" => {
                        if !katex_css_injected {
                            out.push_str("<style data-ks-lib=\"katex\">");
                            out.push_str(SANDBOX_KATEX_CSS);
                            out.push_str("</style>\n");
                            katex_css_injected = true;
                        }
                        out.push_str("<script data-ks-lib=\"katex\">");
                        out.push_str(SANDBOX_KATEX_JS);
                        out.push_str("</script>");
                    }
                    "chart" => {
                        out.push_str("<script data-ks-lib=\"chart\">");
                        out.push_str(SANDBOX_CHART_JS);
                        out.push_str("</script>");
                    }
                    "d3" => {
                        out.push_str("<script data-ks-lib=\"d3\">");
                        out.push_str(SANDBOX_D3_JS);
                        out.push_str("</script>");
                    }
                    "mermaid" => {
                        out.push_str("<script data-ks-lib=\"mermaid\">");
                        out.push_str(SANDBOX_MERMAID_JS);
                        out.push_str("</script>");
                    }
                    "matter" => {
                        out.push_str("<script data-ks-lib=\"matter\">");
                        out.push_str(SANDBOX_MATTER_JS);
                        out.push_str("</script>");
                    }
                    _ => {}
                }
                i = body_end_and_close
                    .map(|(_, after_close)| after_close)
                    .unwrap_or(gt_pos + 1);
                continue;
            }

            if let Some((_, after_close)) = body_end_and_close {
                out.push_str(&html[lt_pos..after_close]);
                i = after_close;
            } else {
                out.push_str(&html[lt_pos..=gt_pos]);
                i = gt_pos + 1;
            }
            continue;
        }

        out.push_str(&html[lt_pos..=gt_pos]);
        i = gt_pos + 1;
    }

    Ok(out)
}

pub fn inject_ks_data(template_html: &str, ks_data_json: &str) -> AppResult<String> {
    let trimmed = ks_data_json.trim();
    if trimmed.is_empty() {
        return Err(AppError::json_invalid("ksDataJson cannot be empty"));
    }
    let _: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|e| AppError::json_invalid(format!("Invalid ksDataJson: {e}")))?;

    let escaped = escape_json_for_script_tag(trimmed);
    let replacement_tag = format!("<script type=\"application/json\" id=\"ks-data\">{escaped}</script>");

    let mut pos = 0usize;
    while let Some(lt_pos) = find_ascii_ci(template_html, "<script", pos) {
        if let Some(gt_pos) = find_tag_end(template_html, lt_pos) {
            let tag_inner = &template_html[lt_pos + 1..gt_pos];
            if extract_attr(tag_inner, "id").as_deref() == Some("ks-data") {
                let body_start = gt_pos + 1;
                if let Some(close_lt) = find_ascii_ci(template_html, "</script", body_start)
                    && let Some(close_gt) = find_tag_end(template_html, close_lt)
                {
                    let mut out = String::with_capacity(template_html.len() + escaped.len());
                    out.push_str(&template_html[..lt_pos]);
                    out.push_str(&replacement_tag);
                    out.push_str(&template_html[close_gt + 1..]);
                    return Ok(out);
                }
            }
            pos = gt_pos + 1;
        } else {
            break;
        }
    }

    if let Some(body_close) = find_ascii_ci(template_html, "</body>", 0) {
        let mut out = String::with_capacity(template_html.len() + replacement_tag.len() + 2);
        out.push_str(&template_html[..body_close]);
        out.push_str(&replacement_tag);
        out.push('\n');
        out.push_str(&template_html[body_close..]);
        Ok(out)
    } else {
        Ok(format!("{template_html}\n{replacement_tag}"))
    }
}

fn set_html_theme_attribute(html: &str, theme_str: &str) -> String {
    let mut pos = 0usize;
    while let Some(lt_pos) = find_ascii_ci(html, "<html", pos) {
        let after = &html[lt_pos + 5..];
        let is_html_tag = after
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/');
        if is_html_tag && let Some(gt_pos) = find_tag_end(html, lt_pos) {
            let tag_inner = &html[lt_pos + 1..gt_pos];
            let mut cleaned = String::from("<");
            // Rebuild attributes while replacing any existing data-theme
            if let Some(sep_idx) = tag_inner.find(|c: char| c.is_whitespace() || c == '/') {
                cleaned.push_str(&tag_inner[..sep_idx]);
                let attrs = &tag_inner[sep_idx..];
                let mut rest = attrs;
                let mut out_attrs = String::new();
                while let Some(dt_idx) = find_ascii_ci(rest, "data-theme", 0) {
                    out_attrs.push_str(&rest[..dt_idx]);
                    let after_dt = &rest[dt_idx + "data-theme".len()..];
                    let trimmed_eq = after_dt.trim_start();
                    if let Some(after_eq) = trimmed_eq.strip_prefix('=') {
                        let after_eq_ws = after_eq.trim_start();
                        if after_eq_ws.starts_with('"') || after_eq_ws.starts_with('\'') {
                            let q = after_eq_ws.chars().next().unwrap();
                            let body = &after_eq_ws[1..];
                            if let Some(end_q) = body.find(q) {
                                rest = &body[end_q + 1..];
                                continue;
                            }
                        } else {
                            let end_val = after_eq_ws
                                .find(char::is_whitespace)
                                .unwrap_or(after_eq_ws.len());
                            rest = &after_eq_ws[end_val..];
                            continue;
                        }
                    }
                    rest = after_dt;
                }
                out_attrs.push_str(rest);
                cleaned.push_str(&out_attrs);
            } else {
                cleaned.push_str(tag_inner);
            }
            cleaned.push_str(&format!(" data-theme=\"{theme_str}\">"));

            let mut out = String::with_capacity(html.len() + 24);
            out.push_str(&html[..lt_pos]);
            out.push_str(&cleaned);
            out.push_str(&html[gt_pos + 1..]);
            return out;
        }
        pos = lt_pos + 5;
    }

    format!("<!doctype html><html data-theme=\"{theme_str}\"><head><meta charset=\"UTF-8\"></head><body>{html}</body></html>")
}

fn build_runtime_error_reporter(artifact_id: &str) -> String {
    let serialized_id = serde_json::to_string(artifact_id).unwrap_or_else(|_| "\"\"".to_string());
    let escaped_id = escape_json_for_script_tag(&serialized_id);
    format!(
        "<script data-ks-sandbox-reporter=\"true\">\
(function(){{\
var AID={escaped_id};\
function report(m,l,c,s){{\
try{{\
window.parent.postMessage({{\
source:\"knowstar-sandbox\",\
type:\"runtime-error\",\
artifactId:AID,\
message:String(m||\"Unknown sandbox error\").slice(0,500),\
line:typeof l===\"number\"?l:undefined,\
col:typeof c===\"number\"?c:undefined,\
stack:s?String(s).slice(0,1500):undefined\
}},\"*\");\
}}catch(_){{}}\
}}\
window.addEventListener(\"error\",function(e){{\
report(e&&e.message?e.message:\"Script error\",e&&e.lineno,e&&e.colno,e&&e.error&&e.error.stack);\
}});\
window.addEventListener(\"unhandledrejection\",function(e){{\
var r=e&&e.reason;\
var m=r&&r.message?r.message:String(r||\"Unhandled promise rejection\");\
report(m,undefined,undefined,r&&r.stack);\
}});\
}})();\
</script>"
    )
}

pub(crate) fn find_html_tag_open(html: &str, target_tag: &str) -> Option<(usize, usize)> {
    let mut i = 0usize;
    while i < html.len() {
        let lt_pos = html[i..].find('<').map(|p| i + p)?;
        if html[lt_pos..].starts_with("<!--")
            && let Some(end) = find_html_comment_end(html, lt_pos)
        {
            i = end;
            continue;
        }
        let gt_pos = find_tag_end(html, lt_pos)?;
        let tag_inner = &html[lt_pos + 1..gt_pos];
        if !tag_inner.trim_start().starts_with('/') {
            let tag_name = extract_tag_name(tag_inner);
            if tag_name.eq_ignore_ascii_case(target_tag) {
                return Some((lt_pos, gt_pos));
            }
            let is_self_closing = tag_inner.trim_end().ends_with('/');
            if !is_self_closing
                && (tag_name.eq_ignore_ascii_case("script")
                    || tag_name.eq_ignore_ascii_case("style"))
                && let Some(close_lt) = find_ascii_ci(
                    html,
                    &format!("</{}", tag_name.to_ascii_lowercase()),
                    gt_pos + 1,
                )
                && let Some(close_gt) = find_tag_end(html, close_lt)
            {
                i = close_gt + 1;
                continue;
            }
        }
        i = gt_pos + 1;
    }
    None
}

pub(crate) fn reescape_ks_data_scripts(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    while i < html.len() {
        let Some(lt_pos) = html[i..].find('<').map(|p| i + p) else {
            out.push_str(&html[i..]);
            break;
        };
        out.push_str(&html[i..lt_pos]);
        if html[lt_pos..].starts_with("<!--")
            && let Some(end) = find_html_comment_end(html, lt_pos)
        {
            out.push_str(&html[lt_pos..end]);
            i = end;
            continue;
        }
        let Some(gt_pos) = find_tag_end(html, lt_pos) else {
            out.push_str(&html[lt_pos..]);
            break;
        };
        let tag_inner = &html[lt_pos + 1..gt_pos];
        let tag_name = extract_tag_name(tag_inner);
        let is_self_closing = tag_inner.trim_end().ends_with('/');
        if !tag_inner.trim_start().starts_with('/')
            && tag_name.eq_ignore_ascii_case("script")
            && !is_self_closing
        {
            let body_start = gt_pos + 1;
            let is_ks_data = extract_attr(tag_inner, "id")
                .is_some_and(|id| id.trim().eq_ignore_ascii_case("ks-data"));
            if is_ks_data {
                let mut search_from = body_start;
                let mut first_close: Option<(usize, usize)> = None;
                let mut json_close: Option<(usize, usize)> = None;
                while let Some(close_lt) = find_ascii_ci(html, "</script", search_from) {
                    let Some(close_gt) = find_tag_end(html, close_lt) else {
                        break;
                    };
                    if first_close.is_none() {
                        first_close = Some((close_lt, close_gt));
                    }
                    let candidate = html[body_start..close_lt].trim();
                    if serde_json::from_str::<serde_json::Value>(candidate).is_ok() {
                        json_close = Some((close_lt, close_gt));
                        break;
                    }
                    search_from = close_gt + 1;
                }
                if let Some((close_lt, close_gt)) = json_close.or(first_close) {
                    let raw_payload = &html[body_start..close_lt];
                    let escaped_payload = escape_json_for_script_tag(raw_payload);
                    out.push_str(&html[lt_pos..=gt_pos]);
                    out.push_str(&escaped_payload);
                    out.push_str(&html[close_lt..=close_gt]);
                    i = close_gt + 1;
                    continue;
                }
            } else if let Some(close_lt) = find_ascii_ci(html, "</script", body_start)
                && let Some(close_gt) = find_tag_end(html, close_lt)
            {
                out.push_str(&html[lt_pos..=close_gt]);
                i = close_gt + 1;
                continue;
            }
        }
        out.push_str(&html[lt_pos..=gt_pos]);
        i = gt_pos + 1;
    }
    out
}

fn inject_reporter_into_html(html: &str, reporter_script: &str) -> String {
    if let Some((_, head_gt)) = find_html_tag_open(html, "head") {
        let mut out = String::with_capacity(html.len() + reporter_script.len() + 1);
        out.push_str(&html[..=head_gt]);
        out.push('\n');
        out.push_str(reporter_script);
        out.push_str(&html[head_gt + 1..]);
        return out;
    }
    if let Some((_, html_gt)) = find_html_tag_open(html, "html") {
        let mut out = String::with_capacity(html.len() + reporter_script.len() + 16);
        out.push_str(&html[..=html_gt]);
        out.push_str("\n<head>\n");
        out.push_str(reporter_script);
        out.push_str("\n</head>");
        out.push_str(&html[html_gt + 1..]);
        return out;
    }
    if let Some((_, doc_gt)) = find_html_tag_open(html, "!doctype") {
        let mut out = String::with_capacity(html.len() + reporter_script.len() + 16);
        out.push_str(&html[..=doc_gt]);
        out.push_str("\n<head>\n");
        out.push_str(reporter_script);
        out.push_str("\n</head>");
        out.push_str(&html[doc_gt + 1..]);
        return out;
    }
    if let Some((body_lt, _)) = find_html_tag_open(html, "body") {
        let mut out = String::with_capacity(html.len() + reporter_script.len() + 16);
        out.push_str(&html[..body_lt]);
        out.push_str("<head>\n");
        out.push_str(reporter_script);
        out.push_str("\n</head>\n");
        out.push_str(&html[body_lt..]);
        return out;
    }
    format!("<head>\n{reporter_script}\n</head>\n{html}")
}

pub fn prepare_sandbox_html(raw_html: &str, artifact_id: &str, is_dark: bool) -> AppResult<String> {
    let sanitized = validate_and_sanitize_html(raw_html)?;
    let inlined = inline_sandbox_libs(&sanitized.html)?;
    let theme_str = if is_dark { "dark" } else { "light" };
    let themed = set_html_theme_attribute(&inlined, theme_str);
    let reporter = build_runtime_error_reporter(artifact_id);
    Ok(inject_reporter_into_html(&themed, &reporter))
}

fn parse_sandbox_artifact_uri(uri: &str) -> Option<(String, Option<bool>)> {
    let no_frag = uri.split('#').next().unwrap_or(uri);
    let (before_query, query_opt) = match no_frag.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (no_frag, None),
    };

    let path = if let Some((_, after_scheme)) = before_query.split_once("://") {
        if let Some(rest) = after_scheme.strip_prefix("artifact/") {
            format!("/artifact/{rest}")
        } else {
            let slash_idx = after_scheme.find('/')?;
            after_scheme[slash_idx..].to_string()
        }
    } else {
        before_query.to_string()
    };

    let raw_id = path.strip_prefix("/artifact/")?;
    let trimmed_id = raw_id.trim_end_matches('/').trim();
    if trimmed_id.is_empty() || trimmed_id.contains('/') || trimmed_id.chars().any(char::is_whitespace) {
        return None;
    }

    let theme_override = query_opt.and_then(|q| {
        q.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            if k == "theme" {
                match v {
                    "dark" => Some(true),
                    "light" => Some(false),
                    _ => None,
                }
            } else {
                None
            }
        })
    });

    Some((trimmed_id.to_string(), theme_override))
}

fn build_sandbox_response(status: u16, body: Vec<u8>) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", SANDBOX_CSP)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn detect_system_dark_fallback() -> bool {
    if let Ok(val) = std::env::var("KNOWSTAR_SYSTEM_THEME") {
        let lower = val.trim().to_ascii_lowercase();
        if lower == "dark" {
            return true;
        }
        if lower == "light" {
            return false;
        }
    }
    if let Ok(gtk) = std::env::var("GTK_THEME")
        && gtk.to_ascii_lowercase().contains("dark")
    {
        return true;
    }
    false
}

fn resolve_sandbox_is_dark(theme_override: Option<bool>, setting_theme: Theme) -> bool {
    match theme_override {
        Some(dark) => dark,
        None => match setting_theme {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => detect_system_dark_fallback(),
        },
    }
}

pub fn handle_ks_sandbox_request(state: &AppState, uri: &str) -> tauri::http::Response<Vec<u8>> {
    let Some((artifact_id, theme_override)) = parse_sandbox_artifact_uri(uri) else {
        return build_sandbox_response(
            400,
            b"<!doctype html><html><body>Invalid sandbox artifact URI</body></html>".to_vec(),
        );
    };

    let loaded = {
        let Ok(conn) = state.db.lock() else {
            return build_sandbox_response(
                500,
                b"<!doctype html><html><body>Database unavailable</body></html>".to_vec(),
            );
        };
        let setting_theme = get_settings(&conn).map(|s| s.theme).unwrap_or(Theme::System);
        let is_dark = resolve_sandbox_is_dark(theme_override, setting_theme);
        let html_opt: Option<String> = conn
            .query_row(
                "SELECT a.content_md
                 FROM artifact a
                 LEFT JOIN course c ON c.id = a.course_id
                 LEFT JOIN material m ON m.id = a.material_id
                 LEFT JOIN course mc ON mc.id = m.course_id
                 LEFT JOIN study_plan sp ON sp.id = a.plan_id
                 LEFT JOIN course sc ON sc.id = sp.course_id
                 WHERE a.id = ?1
                   AND a.deleted_at IS NULL
                   AND a.output_type = 'interactive_html'
                   AND (a.course_id IS NULL OR c.deleted_at IS NULL)
                   AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
                   AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))",
                [&artifact_id],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        html_opt.map(|h| (h, is_dark))
    };

    let Some((raw_html, is_dark)) = loaded else {
        return build_sandbox_response(
            404,
            b"<!doctype html><html><body>Interactive artifact not found</body></html>".to_vec(),
        );
    };

    match prepare_sandbox_html(&raw_html, &artifact_id, is_dark) {
        Ok(prepared) => build_sandbox_response(200, prepared.into_bytes()),
        Err(_) => build_sandbox_response(
            400,
            b"<!doctype html><html><body>Sandbox HTML rejected</body></html>".to_vec(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use rusqlite::params;
    use tempfile::tempdir;

    use super::*;
    use crate::db::{now_millis, open_memory};
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    fn make_state(conn: rusqlite::Connection, data_dir: &std::path::Path) -> Arc<AppState> {
        let http = reqwest::Client::new();
        Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir: data_dir.to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        })
    }

    #[test]
    fn escape_json_for_script_tag_prevents_script_breakout() {
        let payload = r#"{"title":"</script><script>window.__TAURI__.invoke('x')</script>","amp":"a&b"}"#;
        let escaped = escape_json_for_script_tag(payload);
        assert!(!escaped.contains("</script>"));
        assert!(!escaped.contains("<script>"));
        assert!(escaped.contains("\\u003c/script\\u003e\\u003cscript\\u003e"));
        assert!(escaped.contains("\\u0026"));

        let parsed: serde_json::Value = serde_json::from_str(&escaped).unwrap();
        assert_eq!(
            parsed["title"].as_str().unwrap(),
            "</script><script>window.__TAURI__.invoke('x')</script>"
        );
    }

    #[test]
    fn unknown_ks_lib_is_rejected_with_sandbox_invalid() {
        let err = validate_and_sanitize_html(
            "<html><head><script src=\"ks-lib://evil\"></script></head><body></body></html>",
        )
        .unwrap_err();
        assert_eq!(err.code, "sandbox_invalid");
    }

    #[test]
    fn external_script_link_iframe_and_css_import_are_sanitized() {
        let dirty = r#"<!doctype html>
<html>
<head>
  <link rel="stylesheet" href="https://evil.com/font.css" />
  <script src="https://evil.com/x.js"></script>
  <style>@import url("https://evil.com/steal.css"); body { background: url(https://evil.com/bg.png); }</style>
</head>
<body>
  <iframe src="https://evil.com/frame.html"></iframe>
  <p>Safe content</p>
</body>
</html>"#;
        let sanitized = validate_and_sanitize_html(dirty).unwrap();
        assert!(!sanitized.html.contains("https://evil.com"));
        assert!(sanitized.html.contains("Safe content"));
        assert!(sanitized.stripped_external_refs.len() >= 4);
    }

    #[test]
    fn all_five_whitelisted_ks_libs_inline_deterministically_with_zero_relative_fonts() {
        let raw = r#"<!doctype html>
<html>
<head>
  <link rel="stylesheet" href="ks-lib://katex">
  <script src="ks-lib://katex"></script>
  <script src="ks-lib://chart"></script>
  <script src="ks-lib://d3"></script>
  <script src="ks-lib://mermaid"></script>
  <script src="ks-lib://matter"></script>
</head>
<body><div id="root"></div></body>
</html>"#;
        let prepared = prepare_sandbox_html(raw, "art_1", true).unwrap();
        assert!(!prepared.contains("ks-lib://"));
        assert!(!prepared.contains("fonts/KaTeX_"));
        assert!(prepared.contains("data:font/woff2;base64,"));
        assert!(prepared.contains("data-ks-lib=\"katex\""));
        assert!(prepared.contains("data-ks-lib=\"chart\""));
        assert!(prepared.contains("data-ks-lib=\"d3\""));
        assert!(prepared.contains("data-ks-lib=\"mermaid\""));
        assert!(prepared.contains("data-ks-lib=\"matter\""));
        assert!(prepared.contains("data-theme=\"dark\""));
        assert!(prepared.contains("knowstar-sandbox"));
    }

    #[test]
    fn handle_ks_sandbox_request_returns_mandatory_csp_headers() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let course = course_create(&conn, "Sandbox Course", None).unwrap();
        let now = now_millis();
        conn.execute(
            "INSERT INTO artifact (id, course_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('art_sbx', ?1, 'interactive.flashcards', 'learn', 'interactive_html', 'Deck',
                     '<!doctype html><html><head></head><body><script src=\"https://evil.com/x.js\"></script><div id=\"app\">OK</div></body></html>',
                     'zh-CN', '{}', ?2, ?2)",
            params![course.id, now],
        )
        .unwrap();

        let state = make_state(conn, dir.path());

        let resp_win = handle_ks_sandbox_request(&state, "http://ks-sandbox.localhost/artifact/art_sbx");
        assert_eq!(resp_win.status().as_u16(), 200);
        assert_eq!(
            resp_win
                .headers()
                .get("Content-Security-Policy")
                .unwrap()
                .to_str()
                .unwrap(),
            SANDBOX_CSP
        );
        assert_eq!(
            resp_win
                .headers()
                .get("X-Content-Type-Options")
                .unwrap()
                .to_str()
                .unwrap(),
            "nosniff"
        );
        assert_eq!(
            resp_win
                .headers()
                .get("Cache-Control")
                .unwrap()
                .to_str()
                .unwrap(),
            "no-store"
        );
        let body = String::from_utf8(resp_win.body().clone()).unwrap();
        assert!(!body.contains("https://evil.com"));
        assert!(body.contains("OK"));

        let resp_mac = handle_ks_sandbox_request(&state, "ks-sandbox://localhost/artifact/art_sbx");
        assert_eq!(resp_mac.status().as_u16(), 200);

        let resp_404 = handle_ks_sandbox_request(&state, "http://ks-sandbox.localhost/artifact/missing");
        assert_eq!(resp_404.status().as_u16(), 404);
        assert_eq!(
            resp_404
                .headers()
                .get("Content-Security-Policy")
                .unwrap()
                .to_str()
                .unwrap(),
            SANDBOX_CSP
        );
    }

    #[test]
    fn slash_separated_attributes_and_svg_script_and_entity_urls_are_sanitized() {
        let dirty = r#"<!doctype html>
<html>
<head>
  <link/rel="stylesheet"/href="https://evil.com/slash.css">
  <link rel="stylesheet" href="&#104;ttps://evil.com/dec.css">
  <link rel="stylesheet" href="&#x68;ttps://evil.com/hex.css">
  <link rel="stylesheet" href="https&colon;&sol;&sol;evil.com/named.css">
  <meta/http-equiv="refresh" content="0;url=https://evil.com">
  <script/src="https://evil.com/slash.js"></script>
</head>
<body>
  <iframe/src="https://evil.com/frame"></iframe>
  <svg>
    <script href="https://evil.com/svg1.js"></script>
    <script xlink:href="&#x68;ttps://evil.com/svg2.js"></script>
    <use href="https://evil.com/icons.svg#i"></use>
    <image xlink:href="https://evil.com/pic.png" />
  </svg>
  <img src="https://evil.com/a.png" srcset="https://evil.com/b.png 2x, data:image/png;base64,AA== 1x" alt="x">
  <video poster="https://evil.com/poster.jpg"></video>
  <div style="background: url(&#104;ttps://evil.com/bg.png); color: red">Safe</div>
  <a href="https://example.com/docs">Allowed Link</a>
</body>
</html>"#;

        let sanitized = validate_and_sanitize_html(dirty).unwrap();
        assert!(!sanitized.html.contains("evil.com"), "leaked evil.com in:\n{}", sanitized.html);
        assert!(sanitized.html.contains("data:image/png;base64,AA== 1x"));
        assert!(sanitized.html.contains("Safe"));
        assert!(sanitized.html.contains("https://example.com/docs"));
        assert!(sanitized.stripped_external_refs.len() >= 11);

        // Slash-separated whitelisted ks-lib://katex still inlines properly
        let slash_lib = r#"<!doctype html><html><head><script/src="ks-lib://katex"></script></head><body>ok</body></html>"#;
        let prepared = prepare_sandbox_html(slash_lib, "art_slash", false).unwrap();
        assert!(!prepared.contains("ks-lib://"));
        assert!(prepared.contains("data-ks-lib=\"katex\""));

        // Entity-encoded unknown ks-lib://evil must be rejected with sandbox_invalid
        let entity_bad_lib = r#"<html><script src="&#107;s-lib://evil"></script></html>"#;
        let err = validate_and_sanitize_html(entity_bad_lib).unwrap_err();
        assert_eq!(err.code, "sandbox_invalid");
    }

    #[test]
    fn abruptly_closed_comments_and_unquoted_quotes_and_leading_zeros_cannot_bypass() {
        let abrupt = r#"<!doctype html><html><body><!--><script src="https://evil.com/a.js"></script><!---><script src="https://evil.com/b.js"></script><!-- --><p>ok</p></body></html>"#;
        let res_abrupt = validate_and_sanitize_html(abrupt).unwrap();
        assert!(!res_abrupt.html.contains("evil.com"));
        assert!(res_abrupt.html.contains("<p>ok</p>"));
        assert_eq!(res_abrupt.stripped_external_refs.len(), 2);

        let unquoted_quote = r#"<html><body><p title=a'b><script src="https://evil.com/c.js"></script><p title='d'>hi</p></body></html>"#;
        let res_uq = validate_and_sanitize_html(unquoted_quote).unwrap();
        assert!(!res_uq.html.contains("evil.com"));
        assert!(res_uq.html.contains("hi"));

        let leading_zero = r#"<html><body><img src="&#000000000000104;ttps://evil.com/z1.png"><img src="&#x000000000068;ttps://evil.com/z2.png"></body></html>"#;
        let res_lz = validate_and_sanitize_html(leading_zero).unwrap();
        assert!(!res_lz.html.contains("evil.com"));
        assert_eq!(res_lz.stripped_external_refs.len(), 2);
    }

    #[test]
    fn css_comments_hex_escapes_and_image_set_are_sanitized() {
        let dirty_css = r#"<!doctype html><html><head><style>
          @import /*;*/ "https://evil.com/comment-import.css";
          @import "\68\74\74\70\73\3a //evil.com/hex-import.css";
          .a { background: url("\68ttps\3a \2f \2f evil.com/hex-url.png"); }
          .a2 { background: url("\68ttps\3a\00002f\00002fevil.com/hex6.png"); }
          .b { background-image: image-set("https://evil.com/1x.png" 1x, "data:image/png;base64,AA==" 2x); }
          .c { background-image: -webkit-image-set(url("https://evil.com/w.png") 1x); }
        </style></head><body><div style="background: image-set(&quot;https://evil.com/inline.png&quot; 1x)">ok</div></body></html>"#;
        let sanitized = validate_and_sanitize_html(dirty_css).unwrap();
        assert!(!sanitized.html.contains("evil.com"), "leaked evil.com in:\n{}", sanitized.html);
        assert!(sanitized.html.contains("data:image/png;base64,AA=="));
        assert!(sanitized.stripped_external_refs.len() >= 5);
    }

    #[test]
    fn header_without_head_and_srcdoc_and_form_action_ping_and_ks_lib_parity() {
        assert!(SANDBOX_CSP.contains("base-uri 'none'"));
        assert!(SANDBOX_CSP.contains("form-action 'none'"));

        // <header> must never be mistaken for <head>
        let no_head = r#"<!doctype html><html><header>Nav</header><body><div>App</div></body></html>"#;
        let prepared = prepare_sandbox_html(no_head, "art_hdr", false).unwrap();
        assert!(!prepared.contains("<header>\n<script data-ks-sandbox-reporter"));
        assert!(prepared.contains("<head>\n<script data-ks-sandbox-reporter"));

        // iframe[srcdoc], form[action], button[formaction], a[ping]
        let attrs_dirty = r#"<html><body>
          <iframe srcdoc="<script src=&quot;https://evil.com/sd.js&quot;></script><p>Inner</p>"></iframe>
          <form action="https://evil.com/submit"><button formaction="https://evil.com/btn">Go</button></form>
          <a href="https://example.com" ping="https://evil.com/p1 https://evil.com/p2">Link</a>
        </body></html>"#;
        let res_attrs = validate_and_sanitize_html(attrs_dirty).unwrap();
        assert!(!res_attrs.html.contains("evil.com"), "leaked evil.com in:\n{}", res_attrs.html);
        assert!(res_attrs.html.contains("Inner"));
        assert!(res_attrs.html.contains("https://example.com"));
        assert!(res_attrs.stripped_external_refs.len() >= 5);

        // ks-lib://katex/extra.js must be rejected, while plain text/JSON mentioning ks-lib:// must pass
        let bad_subpath = r#"<html><head><script src="ks-lib://katex/extra.js"></script></head><body></body></html>"#;
        assert_eq!(validate_and_sanitize_html(bad_subpath).unwrap_err().code, "sandbox_invalid");

        let plain_text_mention = r#"<!doctype html><html><head></head><body><p>Docs: ks-lib://katex/extra.js</p><script id="ks-data" type="application/json">{"ref":"ks-lib://custom/foo"}</script></body></html>"#;
        assert!(validate_and_sanitize_html(plain_text_mention).is_ok());
    }

    #[test]
    fn resolve_sandbox_theme_respects_query_override_and_system_fallback() {
        assert!(resolve_sandbox_is_dark(Some(true), Theme::Light));
        assert!(!resolve_sandbox_is_dark(Some(false), Theme::Dark));
        assert!(resolve_sandbox_is_dark(None, Theme::Dark));
        assert!(!resolve_sandbox_is_dark(None, Theme::Light));
        // Theme::System returns fallback bool cleanly without panicking
        let _ = resolve_sandbox_is_dark(None, Theme::System);
    }
}
