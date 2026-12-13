use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::materials::Material;
use crate::materials::import::import_material;
use crate::research::download::{DownloadPolicy, build_pinned_client, validate_and_resolve_url};
use crate::state::AppState;

const MAX_CLIP_BYTES: usize = 2 * 1024 * 1024;
const MAX_CLIP_REDIRECT_HOPS: usize = 3;
const CLIP_FETCH_TIMEOUT_SECS: u64 = 25;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickClipInput {
    pub title: Option<String>,
    pub markdown: Option<String>,
    pub url: Option<String>,
    pub course_id: Option<String>,
}

fn is_windows_reserved_device_stem(stem: &str) -> bool {
    let base = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches([' ', '.']);
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(rest) = upper.strip_prefix(prefix)
            && matches!(
                rest,
                "1" | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{00b9}"
                    | "\u{00b2}"
                    | "\u{00b3}"
            )
        {
            return true;
        }
    }
    false
}

fn sanitize_filename_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(80));
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c == '-' || c.is_whitespace());
    if trimmed.is_empty() {
        return "quick-clip".to_string();
    }
    let capped: String = trimmed.chars().take(80).collect();
    let clean = capped
        .trim_matches(|c: char| c == '.' || c == '-' || c.is_whitespace())
        .to_string();
    if clean.is_empty() {
        return "quick-clip".to_string();
    }
    if is_windows_reserved_device_stem(&clean) {
        format!("clip-{clean}")
    } else {
        clean
    }
}

fn first_markdown_heading(md: &str) -> Option<String> {
    for line in md.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let heading = rest.trim().trim_end_matches('#').trim();
            if !heading.is_empty() {
                return Some(heading.to_string());
            }
        }
    }
    None
}

fn decode_entities(input: &str) -> Cow<'_, str> {
    let bytes = input.as_bytes();
    let Some(first_amp) = bytes.iter().position(|&b| b == b'&') else {
        return Cow::Borrowed(input);
    };

    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..first_amp]);
    let mut i = first_amp;

    while i < bytes.len() {
        if bytes[i] == b'&' {
            let max_end = (i + 34).min(bytes.len());
            if let Some(semi_off) = bytes[i + 1..max_end].iter().position(|&b| b == b';') {
                let semi_pos = i + 1 + semi_off;
                let entity = &input[i + 1..semi_pos];
                let decoded: Option<Cow<'static, str>> =
                    if entity.starts_with("#x") || entity.starts_with("#X") {
                        u32::from_str_radix(&entity[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| Cow::Owned(c.to_string()))
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| Cow::Owned(c.to_string()))
                    } else if entity.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        let mut low_buf = [0u8; 16];
                        let elen = entity.len();
                        if elen <= low_buf.len() {
                            for (dst, &src) in low_buf[..elen].iter_mut().zip(entity.as_bytes()) {
                                *dst = src.to_ascii_lowercase();
                            }
                            match &low_buf[..elen] {
                                b"amp" => Some(Cow::Borrowed("&")),
                                b"lt" => Some(Cow::Borrowed("<")),
                                b"gt" => Some(Cow::Borrowed(">")),
                                b"quot" => Some(Cow::Borrowed("\"")),
                                b"apos" => Some(Cow::Borrowed("'")),
                                b"nbsp" => Some(Cow::Borrowed(" ")),
                                b"mdash" => Some(Cow::Borrowed("—")),
                                b"ndash" => Some(Cow::Borrowed("–")),
                                b"colon" => Some(Cow::Borrowed(":")),
                                b"tab" => Some(Cow::Borrowed("\t")),
                                b"newline" => Some(Cow::Borrowed("\n")),
                                b"sol" => Some(Cow::Borrowed("/")),
                                b"lpar" => Some(Cow::Borrowed("(")),
                                b"rpar" => Some(Cow::Borrowed(")")),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                if let Some(rep) = decoded {
                    out.push_str(&rep);
                    i = semi_pos + 1;
                    if let Some(next_amp_rel) = bytes[i..].iter().position(|&b| b == b'&') {
                        let next_amp = i + next_amp_rel;
                        out.push_str(&input[i..next_amp]);
                        i = next_amp;
                        continue;
                    } else {
                        out.push_str(&input[i..]);
                        break;
                    }
                }
            }
            out.push('&');
            i += 1;
            if let Some(next_amp_rel) = bytes[i..].iter().position(|&b| b == b'&') {
                let next_amp = i + next_amp_rel;
                out.push_str(&input[i..next_amp]);
                i = next_amp;
            } else {
                out.push_str(&input[i..]);
                break;
            }
        } else {
            out.push_str(&input[i..]);
            break;
        }
    }
    Cow::Owned(out)
}

#[inline]
fn is_html_tag_boundary(b: u8) -> bool {
    matches!(b, b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

fn extract_tag_inner_html(html: &str, tag: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let tag_bytes = tag.as_bytes();
    let n = bytes.len();
    let tlen = tag_bytes.len();
    let mut search_from = 0usize;

    while let Some(rel_lt) = html[search_from..].find('<') {
        let open_pos = search_from + rel_lt;
        if open_pos + 1 + tlen >= n
            || !bytes[open_pos + 1..open_pos + 1 + tlen].eq_ignore_ascii_case(tag_bytes)
            || !is_html_tag_boundary(bytes[open_pos + 1 + tlen])
        {
            search_from = open_pos + 1;
            continue;
        }
        let after_name = open_pos + 1 + tlen;
        let open_end = html[after_name..].find('>').map(|rel| after_name + rel)?;

        let mut back = open_end;
        while back > after_name && bytes[back - 1].is_ascii_whitespace() {
            back -= 1;
        }
        if back > after_name && bytes[back - 1] == b'/' {
            search_from = open_end + 1;
            continue;
        }

        let mut close_cursor = open_end + 1;
        while let Some(close_rel_lt) = html[close_cursor..].find('<') {
            let close_lt = close_cursor + close_rel_lt;
            if bytes.get(close_lt + 1) == Some(&b'/')
                && close_lt + 2 + tlen < n
                && bytes[close_lt + 2..close_lt + 2 + tlen].eq_ignore_ascii_case(tag_bytes)
            {
                let mut k = close_lt + 2 + tlen;
                while k < n && bytes[k].is_ascii_whitespace() {
                    k += 1;
                }
                if k < n && bytes[k] == b'>' {
                    return Some(html[open_end + 1..close_lt].to_string());
                }
                close_cursor = k.max(close_lt + 1);
                continue;
            }
            close_cursor = close_lt + 1;
        }
        return None;
    }
    None
}

#[inline]
fn find_matching_strip_tag<'a>(
    bytes: &[u8],
    lt_pos: usize,
    tags: &'a [&'a str],
) -> Option<&'a [u8]> {
    let rest = bytes.get(lt_pos + 1..)?;
    let first = *rest.first()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let first_low = first.to_ascii_lowercase();
    for &tag in tags {
        let tb = tag.as_bytes();
        if tb.first().map(|b| b.to_ascii_lowercase()) == Some(first_low)
            && rest.len() > tb.len()
            && rest[..tb.len()].eq_ignore_ascii_case(tb)
            && is_html_tag_boundary(rest[tb.len()])
        {
            return Some(tb);
        }
    }
    None
}

fn strip_html_blocks(html: &str, tags: &[&str]) -> String {
    let bytes = html.as_bytes();
    let n = bytes.len();
    let mut out = String::with_capacity(n);
    let mut last_copy = 0usize;
    let mut i = 0usize;

    while let Some(rel_lt) = html[i..].find('<') {
        let lt_pos = i + rel_lt;

        if bytes[lt_pos..].starts_with(b"<!--") {
            out.push_str(&html[last_copy..lt_pos]);
            out.push(' ');
            let after_open = lt_pos + 4;
            if let Some(rel_end) = html[after_open..].find("-->") {
                i = after_open + rel_end + 3;
            } else {
                i = n;
            }
            last_copy = i;
            continue;
        }

        if let Some(tb) = find_matching_strip_tag(bytes, lt_pos, tags) {
            out.push_str(&html[last_copy..lt_pos]);
            out.push(' ');
            let after_name = lt_pos + 1 + tb.len();
            let Some(rel_gt) = html[after_name..].find('>') else {
                last_copy = n;
                break;
            };
            let open_gt = after_name + rel_gt;

            let mut back = open_gt;
            while back > after_name && bytes[back - 1].is_ascii_whitespace() {
                back -= 1;
            }
            if back > after_name && bytes[back - 1] == b'/' {
                i = open_gt + 1;
                last_copy = i;
                continue;
            }

            let mut close_cursor = open_gt + 1;
            let mut found_close_end = None;
            while let Some(close_rel_lt) = html[close_cursor..].find('<') {
                let close_lt = close_cursor + close_rel_lt;
                if bytes.get(close_lt + 1) == Some(&b'/')
                    && close_lt + 2 + tb.len() < n
                    && bytes[close_lt + 2..close_lt + 2 + tb.len()].eq_ignore_ascii_case(tb)
                {
                    let mut k = close_lt + 2 + tb.len();
                    while k < n && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if k < n && bytes[k] == b'>' {
                        found_close_end = Some(k + 1);
                        break;
                    }
                    close_cursor = k.max(close_lt + 1);
                    continue;
                }
                close_cursor = close_lt + 1;
            }

            i = found_close_end.unwrap_or(n);
            last_copy = i;
            continue;
        }

        i = lt_pos + 1;
    }

    if last_copy < n {
        out.push_str(&html[last_copy..]);
    }
    out
}

fn extract_raw_attr_value<'a>(tag_body: &'a str, target_attr: &str) -> Option<&'a str> {
    let bytes = tag_body.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    // Skip leading tag name (`a`)
    while i < n && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
        i += 1;
    }
    while i < n {
        while i < n && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= n {
            break;
        }
        let name_start = i;
        while i < n
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'"'
            && bytes[i] != b'\''
        {
            i += 1;
        }
        let attr_name = &tag_body[name_start..i];
        while i < n && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < n && bytes[i] == b'=' {
            i += 1;
            while i < n && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= n {
                return if attr_name.eq_ignore_ascii_case(target_attr) {
                    Some("")
                } else {
                    None
                };
            }
            let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < n && bytes[i] != quote {
                    i += 1;
                }
                let v = &tag_body[val_start..i];
                if i < n {
                    i += 1;
                }
                v
            } else {
                let val_start = i;
                while i < n && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                &tag_body[val_start..i]
            };
            if attr_name.eq_ignore_ascii_case(target_attr) {
                return Some(val);
            }
        } else if i == name_start {
            i += 1;
        }
    }
    None
}

fn escape_markdown_link_dest(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '"' => out.push_str("%22"),
            '\'' => out.push_str("%27"),
            '\\' => out.push_str("%5C"),
            c if c.is_ascii_whitespace() => out.push_str("%20"),
            c => out.push(c),
        }
    }
    out
}

fn push_markdown_text(out: &mut String, decoded_text: &str, in_link_label: bool) {
    if !in_link_label {
        out.push_str(decoded_text);
        return;
    }
    for ch in decoded_text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            '\r' | '\n' => out.push(' '),
            c => out.push(c),
        }
    }
}

fn extract_href_attr(tag_body: &str, base_url: Option<&reqwest::Url>) -> Option<String> {
    let raw_val = extract_raw_attr_value(tag_body, "href")?;
    let decoded = decode_entities(raw_val);
    let cleaned: String = decoded.chars().filter(|c| !c.is_ascii_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }

    let validated = if trimmed.starts_with('#') {
        trimmed.to_string()
    } else if trimmed.starts_with("//") {
        let base = base_url.filter(|b| matches!(b.scheme(), "http" | "https"))?;
        let joined = base.join(trimmed).ok()?;
        if !matches!(joined.scheme(), "http" | "https") {
            return None;
        }
        joined.to_string()
    } else {
        let colon_pos = trimmed.find(':');
        let delim_pos = trimmed.find(['/', '?', '#']);
        let has_scheme = match (colon_pos, delim_pos) {
            (Some(c), Some(d)) => c < d,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if has_scheme {
            let cpos = colon_pos?;
            let scheme = trimmed[..cpos].to_ascii_lowercase();
            match scheme.as_str() {
                "http" | "https" => {
                    let after_colon = &trimmed[cpos + 1..];
                    let host_and_rest = after_colon.strip_prefix("//")?.trim();
                    if host_and_rest.is_empty() {
                        return None;
                    }
                    trimmed.to_string()
                }
                "mailto" => {
                    let recipient = trimmed[cpos + 1..].trim();
                    if recipient.is_empty() || recipient.starts_with("//") {
                        return None;
                    }
                    trimmed.to_string()
                }
                _ => return None,
            }
        } else if let Some(base) = base_url.filter(|b| matches!(b.scheme(), "http" | "https")) {
            let joined = base.join(trimmed).ok()?;
            if !matches!(joined.scheme(), "http" | "https") {
                return None;
            }
            joined.to_string()
        } else {
            trimmed.to_string()
        }
    };

    Some(escape_markdown_link_dest(&validated))
}

#[cfg(test)]
fn html_to_clean_markdown(html: &str) -> (Option<String>, String) {
    html_to_clean_markdown_with_base(html, None)
}

pub(crate) fn html_to_clean_markdown_with_base(
    html: &str,
    base_url: Option<&reqwest::Url>,
) -> (Option<String>, String) {
    let title = extract_tag_inner_html(html, "title")
        .map(|t| decode_entities(&t).into_owned())
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty());

    let primary: Cow<'_, str> = extract_tag_inner_html(html, "article")
        .or_else(|| extract_tag_inner_html(html, "main"))
        .or_else(|| extract_tag_inner_html(html, "body"))
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(html));

    let stripped = strip_html_blocks(
        &primary,
        &[
            "script", "style", "noscript", "svg", "nav", "footer", "header", "aside", "iframe",
            "object", "embed",
        ],
    );

    let normalized: Cow<'_, str> = if stripped.as_bytes().contains(&b'\r') {
        Cow::Owned(stripped.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(&stripped)
    };
    let mut out = String::with_capacity(normalized.len());
    let mut rest = normalized.as_ref();
    let mut active_href: Option<String> = None;
    let mut in_pre = false;

    while let Some(lt) = rest.find('<') {
        if lt > 0 {
            let decoded_seg = decode_entities(&rest[..lt]);
            push_markdown_text(&mut out, &decoded_seg, active_href.is_some());
        }
        let after_lt = &rest[lt + 1..];
        let Some(gt) = after_lt.find('>') else {
            push_markdown_text(&mut out, "<", active_href.is_some());
            rest = after_lt;
            break;
        };
        let tag_raw = after_lt[..gt].trim();
        let closing = tag_raw.starts_with('/');
        let tag_body = tag_raw.trim_start_matches('/').trim_end_matches('/').trim();
        let raw_tag_name = tag_body
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let mut tag_buf = [0u8; 16];
        let tag_name_low: &[u8] = if raw_tag_name.len() <= tag_buf.len()
            && raw_tag_name.is_ascii()
        {
            for (dst, &src) in tag_buf[..raw_tag_name.len()]
                .iter_mut()
                .zip(raw_tag_name.as_bytes())
            {
                *dst = src.to_ascii_lowercase();
            }
            &tag_buf[..raw_tag_name.len()]
        } else {
            b""
        };

        match (closing, tag_name_low) {
            (_, b"br") => {
                if active_href.is_some() {
                    out.push(' ');
                } else {
                    out.push('\n');
                }
            }
            (false, b"pre") => {
                in_pre = true;
                out.push_str("\n\n```\n");
            }
            (true, b"pre") => {
                in_pre = false;
                out.push_str("\n```\n\n");
            }
            (false, b"code") | (true, b"code") if !in_pre => out.push('`'),
            (false, b"h1") => out.push_str("\n\n# "),
            (false, b"h2") => out.push_str("\n\n## "),
            (false, b"h3") => out.push_str("\n\n### "),
            (false, b"h4") => out.push_str("\n\n#### "),
            (false, b"h5") => out.push_str("\n\n##### "),
            (false, b"h6") => out.push_str("\n\n###### "),
            (
                true,
                b"h1" | b"h2" | b"h3" | b"h4" | b"h5" | b"h6" | b"p" | b"div" | b"section"
                | b"article" | b"blockquote" | b"tr",
            ) => {
                out.push_str("\n\n");
            }
            (false, b"li") => out.push_str("\n- "),
            (false, b"blockquote") => out.push_str("\n\n> "),
            (false, b"strong" | b"b") | (true, b"strong" | b"b") => out.push_str("**"),
            (false, b"em" | b"i") | (true, b"em" | b"i") => out.push('*'),
            (false, b"a") => {
                if let Some(prev_href) = active_href.take() {
                    out.push_str(&format!("]({prev_href})"));
                }
                active_href = extract_href_attr(tag_body, base_url);
                if active_href.is_some() {
                    out.push('[');
                }
            }
            (true, b"a") => {
                if let Some(href) = active_href.take() {
                    out.push_str(&format!("]({href})"));
                }
            }
            _ => {}
        }
        rest = &after_lt[gt + 1..];
    }
    if !rest.is_empty() {
        let decoded_tail = decode_entities(rest);
        push_markdown_text(&mut out, &decoded_tail, active_href.is_some());
    }
    if let Some(dangling_href) = active_href.take() {
        out.push_str(&format!("]({dangling_href})"));
    }

    let mut final_md = String::with_capacity(out.len());
    let mut has_any_line = false;
    let mut blank_run = 0usize;
    let mut in_fence = false;
    for line in out.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.trim_start().starts_with("```") {
            in_fence = !in_fence;
            blank_run = 0;
            if has_any_line {
                final_md.push('\n');
            }
            final_md.push_str(trimmed_end.trim());
            has_any_line = true;
            continue;
        }
        if in_fence {
            if has_any_line {
                final_md.push('\n');
            }
            final_md.push_str(trimmed_end);
            has_any_line = true;
            continue;
        }
        let cleaned = trimmed_end.trim();
        if cleaned.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && has_any_line {
                final_md.push('\n');
            }
        } else {
            blank_run = 0;
            if has_any_line {
                final_md.push('\n');
            }
            final_md.push_str(cleaned);
            has_any_line = true;
        }
    }

    (title, final_md.trim().to_string())
}

async fn fetch_url_for_clip(
    raw_url: &str,
    policy: DownloadPolicy,
) -> AppResult<(reqwest::Url, String, String)> {
    tokio::time::timeout(Duration::from_secs(CLIP_FETCH_TIMEOUT_SECS), async {
        let mut current_url = raw_url.trim().to_string();
        for hop in 0..=MAX_CLIP_REDIRECT_HOPS {
            let (url, host, addrs) = validate_and_resolve_url(&current_url, policy).await?;
            let client = build_pinned_client(&host, &addrs)?;
            let resp = client
                .get(url.clone())
                .header(reqwest::header::USER_AGENT, "KnowStar/0.3")
                .header(
                    reqwest::header::ACCEPT,
                    "text/markdown, text/html;q=0.9, text/plain;q=0.8, */*;q=0.5",
                )
                .send()
                .await
                .map_err(|e| {
                    AppError::network(format!("Failed fetching URL for quick clip: {e}"))
                })?;

            if resp.status().is_redirection() {
                if hop >= MAX_CLIP_REDIRECT_HOPS {
                    return Err(AppError::network("Too many redirects while clipping URL"));
                }
                let loc = resp
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|v| v.to_str().ok())
                    .ok_or_else(|| {
                        AppError::network("Redirect response missing Location header")
                    })?;
                let next = url
                    .join(loc)
                    .map_err(|e| AppError::ssrf_blocked(format!("Invalid redirect URL: {e}")))?;
                current_url = next.to_string();
                continue;
            }

            if !resp.status().is_success() {
                return Err(AppError::http(format!(
                    "Failed clipping URL: HTTP {}",
                    resp.status().as_u16()
                )));
            }

            if let Some(len) = resp.content_length()
                && len as usize > MAX_CLIP_BYTES
            {
                return Err(AppError::download_too_large());
            }

            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("text/html")
                .to_ascii_lowercase();

            let mut stream = resp.bytes_stream();
            let mut buf = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk
                    .map_err(|e| AppError::network(format!("Failed reading clipped body: {e}")))?;
                if buf.len().saturating_add(chunk.len()) > MAX_CLIP_BYTES {
                    return Err(AppError::download_too_large());
                }
                buf.extend_from_slice(&chunk);
            }

            if buf.contains(&0) {
                return Err(AppError::invalid_input(
                    "Clipped URL returned binary content (NUL bytes detected)",
                ));
            }

            let text = String::from_utf8_lossy(&buf).into_owned();
            return Ok((url, content_type, text));
        }

        Err(AppError::network(
            "Exceeded redirect limit while clipping URL",
        ))
    })
    .await
    .map_err(|_| AppError::network("Timed out fetching URL for quick clip (25s limit)"))?
}

pub async fn material_quick_clip(
    state: &Arc<AppState>,
    input: QuickClipInput,
) -> AppResult<Material> {
    material_quick_clip_with_policy(state, input, DownloadPolicy::strict()).await
}

pub async fn material_quick_clip_with_policy(
    state: &Arc<AppState>,
    input: QuickClipInput,
    policy: DownloadPolicy,
) -> AppResult<Material> {
    let explicit_title = input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let url_opt = input
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let md_opt = input
        .markdown
        .as_deref()
        .map(|s| s.replace("\r\n", "\n").replace('\r', "\n"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let (title, final_md) = if let Some(raw_url) = url_opt {
        let (final_url, content_type, raw_body) = fetch_url_for_clip(&raw_url, policy).await?;
        let trimmed_head = raw_body.trim_start();
        let looks_like_html = trimmed_head
            .get(..15)
            .is_some_and(|p| p.to_ascii_lowercase().starts_with("<!doctype html"))
            || trimmed_head
                .get(..5)
                .is_some_and(|p| p.to_ascii_lowercase().starts_with("<html"));
        let is_plain_or_md = !looks_like_html
            && (content_type.starts_with("text/markdown")
                || content_type.starts_with("text/plain")
                || content_type.starts_with("text/x-markdown"));

        if is_plain_or_md {
            let body = raw_body.replace("\r\n", "\n").replace('\r', "\n");
            let trimmed = body.trim();
            if trimmed.is_empty() {
                return Err(AppError::invalid_input("Clipped page returned empty text"));
            }
            let derived = explicit_title
                .or_else(|| first_markdown_heading(trimmed))
                .or_else(|| {
                    final_url
                        .path_segments()
                        .and_then(|mut s| s.rfind(|seg| !seg.is_empty()))
                        .map(ToOwned::to_owned)
                })
                .unwrap_or_else(|| "Web Clip".to_string());
            let doc = if trimmed.starts_with("# ") {
                format!("{trimmed}\n\n> Source: {final_url}\n")
            } else {
                format!("# {derived}\n\n> Source: {final_url}\n\n{trimmed}\n")
            };
            (derived, doc)
        } else {
            let (html_title, body_md) = html_to_clean_markdown_with_base(&raw_body, Some(&final_url));
            if body_md.trim().is_empty() {
                return Err(AppError::invalid_input(
                    "Could not extract readable text from webpage",
                ));
            }
            let derived = explicit_title
                .or(html_title)
                .or_else(|| first_markdown_heading(&body_md))
                .unwrap_or_else(|| {
                    final_url
                        .host_str()
                        .unwrap_or("Web Clip")
                        .to_string()
                });
            let doc = format!("# {derived}\n\n> Source: {final_url}\n\n{body_md}\n");
            (derived, doc)
        }
    } else if let Some(md) = md_opt {
        let derived = explicit_title
            .or_else(|| first_markdown_heading(&md))
            .unwrap_or_else(|| {
                format!(
                    "Quick Clip {}",
                    chrono::Utc::now().format("%Y%m%d-%H%M%S")
                )
            });
        let doc = if md.starts_with("# ") {
            format!("{md}\n")
        } else {
            format!("# {derived}\n\n{md}\n")
        };
        (derived, doc)
    } else {
        return Err(AppError::invalid_input(
            "Either markdown content or a webpage URL must be provided",
        ));
    };

    let tmp_dir = tempfile::tempdir()
        .map_err(|e| AppError::unknown(format!("Failed creating quick clip temp dir: {e}")))?;
    let stem = sanitize_filename_stem(&title);
    let md_path = tmp_dir.path().join(format!("{stem}.md"));
    std::fs::write(&md_path, final_md.as_bytes())?;

    let material = import_material(
        state,
        md_path.to_string_lossy().into_owned(),
        input.course_id,
        Some(false),
        |_| {},
    )
    .await?;

    Ok(material)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use futures_util::future::BoxFuture;
    use tempfile::tempdir;
    use tokio::sync::mpsc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::materials::{ParseStatus, course_create, material_get};
    use crate::secrets::MemoryStore;
    use crate::sidecar::{
        DocBlock, DocSection, DocTree, EmbedParams, EmbedResponse, ExportAnkiParams,
        ExportAnkiResponse, OcrParams, OcrResponse, ParseParams, SidecarClient, SidecarInfo,
        SidecarProgress,
    };

    use super::*;

    const EMBEDDING_DIM: usize = 1024;

    struct StubEmbedSidecar;

    impl SidecarClient for StubEmbedSidecar {
        fn ping(&self) -> BoxFuture<'_, AppResult<SidecarInfo>> {
            Box::pin(async {
                Ok(SidecarInfo {
                    version: "0.1.0".to_string(),
                    python: "3.12.0".to_string(),
                    ..Default::default()
                })
            })
        }

        fn parse(
            &self,
            params: ParseParams,
            _progress_tx: Option<mpsc::UnboundedSender<SidecarProgress>>,
        ) -> BoxFuture<'_, AppResult<DocTree>> {
            Box::pin(async move {
                let text = std::fs::read_to_string(&params.path)?;
                let title = first_markdown_heading(&text).unwrap_or_else(|| "Clipped".to_string());
                Ok(DocTree {
                    title: title.clone(),
                    kind: "md".to_string(),
                    lang: Some("en".to_string()),
                    page_count: 1,
                    warnings: vec![],
                    sections: vec![DocSection {
                        title,
                        level: 1,
                        page_start: 1,
                        page_end: 1,
                        children: vec![],
                        blocks: vec![DocBlock {
                            block_type: "text".to_string(),
                            text: Some(text),
                            page: 1,
                            bbox: None,
                            source: Some("native".to_string()),
                            image_path: None,
                            slide_image_path: None,
                        }],
                    }],
                })
            })
        }

        fn ocr(&self, _params: OcrParams) -> BoxFuture<'_, AppResult<OcrResponse>> {
            Box::pin(async { Ok(OcrResponse { results: vec![] }) })
        }

        fn embed(&self, params: EmbedParams) -> BoxFuture<'_, AppResult<EmbedResponse>> {
            Box::pin(async move {
                let embeddings = params
                    .texts
                    .iter()
                    .map(|_| {
                        let mut v = vec![0.0_f32; EMBEDDING_DIM];
                        v[0] = 1.0;
                        v
                    })
                    .collect();
                Ok(EmbedResponse {
                    embeddings,
                    dim: EMBEDDING_DIM,
                })
            })
        }

        fn export_anki(
            &self,
            _params: ExportAnkiParams,
        ) -> BoxFuture<'_, AppResult<ExportAnkiResponse>> {
            Box::pin(async { unreachable!() })
        }
    }

    fn test_state() -> (tempfile::TempDir, Arc<AppState>, String) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let course = course_create(&conn, "Clipped Notes", None).unwrap();
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(StubEmbedSidecar),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        });
        (dir, state, course.id)
    }

    #[tokio::test]
    async fn quick_clip_markdown_ingests_material_with_derived_title() {
        let (_dir, state, course_id) = test_state();
        let mat = material_quick_clip(
            &state,
            QuickClipInput {
                title: None,
                markdown: Some("# Eigenvalue Tricks\n\nSymmetric matrices have real eigenvalues.".to_string()),
                url: None,
                course_id: Some(course_id.clone()),
            },
        )
        .await
        .unwrap();

        assert_eq!(mat.course_id, course_id);
        assert_eq!(mat.parse_status, ParseStatus::Ready);
        assert_eq!(mat.title, "Eigenvalue Tricks");
        let conn = state.db.lock().unwrap();
        let detail = material_get(&conn, &mat.id).unwrap();
        assert!(detail
            .text_content
            .as_deref()
            .unwrap_or("")
            .contains("Symmetric matrices have real eigenvalues."));
    }

    #[tokio::test]
    async fn quick_clip_url_converts_html_article_and_enforces_ssrf_under_strict_policy() {
        let (_dir, state, course_id) = test_state();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/article"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(
                    r#"<!doctype html><html><head><title>Transformer Notes</title><style>body{color:red}</style></head>
                        <body>
                          <nav>Skip Navigation</nav>
                          <article>
                            <h2>Self-Attention</h2>
                            <p>Scaled dot-product uses <strong>softmax</strong> &amp; <a href="https://arxiv.org/abs/1706.03762">paper</a>.</p>
                            <script>alert('xss')</script>
                          </article>
                          <footer>Copyright footer</footer>
                        </body></html>"#,
                    "text/html; charset=utf-8",
                ),
            )
            .mount(&server)
            .await;

        let url = format!("{}/article", server.uri());
        // Strict policy blocks loopback HTTP SSRF
        let blocked = material_quick_clip(
            &state,
            QuickClipInput {
                title: None,
                markdown: None,
                url: Some(url.clone()),
                course_id: Some(course_id.clone()),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(blocked.code, "ssrf_blocked");

        // Test policy fetches & converts HTML article cleanly
        let mat = material_quick_clip_with_policy(
            &state,
            QuickClipInput {
                title: None,
                markdown: None,
                url: Some(url.clone()),
                course_id: Some(course_id),
            },
            DownloadPolicy::test_allow_http_loopback(),
        )
        .await
        .unwrap();

        assert_eq!(mat.parse_status, ParseStatus::Ready);
        assert_eq!(mat.title, "Transformer Notes");
        let conn = state.db.lock().unwrap();
        let detail = material_get(&conn, &mat.id).unwrap();
        let text = detail.text_content.unwrap_or_default();
        assert!(text.contains("## Self-Attention"));
        assert!(text.contains("**softmax** & [paper](https://arxiv.org/abs/1706.03762)"));
        assert!(text.contains(&format!("> Source: {url}")));
        assert!(!text.contains("Skip Navigation"));
        assert!(!text.contains("alert('xss')"));
        assert!(!text.contains("Copyright footer"));
    }

    #[test]
    fn r4_01_2mib_20000_tags_completes_under_250ms_in_linear_time() {
        let mut html = String::with_capacity(2 * 1024 * 1024 + 4096);
        html.push_str("<!doctype html><html><head><title>Perf Bench</title></head><body><article>");
        // 10,000 <script> blocks + 10,000 <!--c--> comments = 20,000 stripped blocks, padded to ~2 MiB
        let filler = "Linear algebra spectral decomposition notes. "; // 45 bytes
        for i in 0..10_000 {
            html.push_str("<SCRIPT type=\"text/javascript\">evil_payload();</SCRIPT>");
            html.push_str("<!-- hidden comment block -->");
            html.push_str(filler);
            if i % 10 == 0 {
                html.push_str("<p>Paragraphsection text with UTF-8 矩阵特征值分解。</p>");
            }
        }
        while html.len() < 2 * 1024 * 1024 {
            html.push_str("<p>Padding paragraph text to reach full 2 MiB HTML payload.</p>");
        }
        html.push_str("</article></body></html>");
        assert!(html.len() >= 2 * 1024 * 1024);

        let start = std::time::Instant::now();
        let (title, md) = html_to_clean_markdown(&html);
        let elapsed = start.elapsed();

        assert_eq!(title.as_deref(), Some("Perf Bench"));
        assert!(!md.contains("evil_payload"));
        assert!(!md.contains("hidden comment block"));
        assert!(md.contains("矩阵特征值分解"));
        assert!(
            elapsed < Duration::from_millis(250),
            "expected < 250ms on 2 MiB 20,000-tag HTML, took {elapsed:?}"
        );
    }

    #[test]
    fn r4_02_03_blocks_entity_encoded_schemes_ignores_data_href_escapes_link_breakout_and_guards_reserved_stems() {
        let adversarial_html = r##"
        <article>
          <p><a href="&#106;avascript:alert(1)">EntityJS</a></p>
          <p><a href="jav&#x09;ascript:1">TabJS</a></p>
          <p><a href="&#0000000106;avascript:alert(2)">ZeroPaddedJS</a></p>
          <p><a href="vbscript:1">VB</a></p>
          <p><a href="file:///C:/win.ini">LocalFile</a></p>
          <p><a href="data:text/html,<script>alert(1)</script>">DataUri</a></p>
          <p><a data-href="https://wrong.example">NoHrefAttr</a></p>
          <p><a data-href="https://wrong.example" href="https://right.example/doc">RightAttr</a></p>
          <p><a href="https://ok.example/a)[Evil](javascript:1)">x]y</a></p>
          <p><a href="mailto:prof@university.edu">EmailProf</a></p>
          <p><a href="#theorem-2">JumpRef</a></p>
        </article>
        "##;

        let (_, md) = html_to_clean_markdown(adversarial_html);

        // Dangerous schemes degraded to plain text (no markdown links to javascript/vbscript/file/data)
        assert!(md.contains("EntityJS") && !md.contains("[EntityJS]"));
        assert!(md.contains("TabJS") && !md.contains("[TabJS]"));
        assert!(md.contains("ZeroPaddedJS") && !md.contains("[ZeroPaddedJS]"));
        assert!(md.contains("VB") && !md.contains("vbscript:"));
        assert!(md.contains("LocalFile") && !md.contains("file:"));
        assert!(md.contains("DataUri") && !md.contains("data:text/html"));

        // `data-href` ignored; real `href` matched on attribute boundary
        assert!(!md.contains("wrong.example"));
        assert!(md.contains("NoHrefAttr") && !md.contains("[NoHrefAttr]"));
        assert!(md.contains("[RightAttr](https://right.example/doc)"));

        // Anchor text brackets & URL parens/brackets escaped so `[Evil](...)` cannot break out
        assert!(
            md.contains(r"[x\]y](https://ok.example/a%29%5BEvil%5D%28javascript:1%29)"),
            "unexpected escaped link output:\n{md}"
        );
        assert!(!md.contains("](javascript:"));

        // Allowed schemes preserved
        assert!(md.contains("[EmailProf](mailto:prof@university.edu)"));
        assert!(md.contains("[JumpRef](#theorem-2)"));

        // Windows reserved device stems prefixed with `clip-`
        for reserved in ["CON", "con", "AUX", "LPT1", "COM9", "COM\u{00b9}", "NUL.txt"] {
            let sanitized = sanitize_filename_stem(reserved);
            assert!(
                sanitized.starts_with("clip-"),
                "expected clip- prefix for {reserved}, got {sanitized}"
            );
        }
        assert_eq!(sanitize_filename_stem("Eigenvalue Notes"), "Eigenvalue Notes");
    }

    #[tokio::test]
    async fn r4_04_fetch_url_for_clip_rejects_binary_nul_payloads() {
        let (_dir, state, course_id) = test_state();
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/binary"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(b"<html><body>\0binary\0payload</body></html>".to_vec(), "text/html"),
            )
            .mount(&server)
            .await;

        let err = material_quick_clip_with_policy(
            &state,
            QuickClipInput {
                title: None,
                markdown: None,
                url: Some(format!("{}/binary", server.uri())),
                course_id: Some(course_id),
            },
            DownloadPolicy::test_allow_http_loopback(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }
}
