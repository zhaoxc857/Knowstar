use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::scanner::{
    Scanner, count_repeating, find_closing_math, find_closing_ticks, is_fence_close,
    next_escaped_advance, parse_fence_open, strip_blockquote_prefix,
};
use super::{CollectedAsset, PreprocessTarget};

impl<'a> Scanner<'a> {
    pub(super) fn rewrite_html_imgs_in_fragment(&mut self, fragment: &str) -> String {
        if !fragment.to_ascii_lowercase().contains("<img") {
            return fragment.to_string();
        }
        let mut out = String::with_capacity(fragment.len() + 32);
        let bytes = fragment.as_bytes();
        let mut idx = 0usize;
        while idx < bytes.len() {
            if fragment[idx..].starts_with("<!--")
                && let Some(end_rel) = fragment[idx + 4..].find("-->")
            {
                let end = idx + 4 + end_rel + 3;
                out.push_str(&fragment[idx..end]);
                idx = end;
                continue;
            }
            if bytes[idx] == b'<'
                && let Some(img) = parse_html_img_tag(&fragment[idx..])
            {
                let rewritten = self.handle_html_img(&img);
                if !rewritten.is_empty() {
                    out.push_str("\n\n");
                    out.push_str(&rewritten);
                    out.push_str("\n\n");
                }
                idx += img.consumed;
                continue;
            }
            let ch = fragment[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }
        out
    }

    pub(super) fn handle_html_img(&mut self, img: &ParsedHtmlImg) -> String {
        let clean_alt: String = img
            .alt
            .chars()
            .filter(|&c| c != '\r' && c != '\n')
            .collect();
        let Some(raw_src) = img.src.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            self.add_warning("asset_skipped");
            return fallback_image_text(&clean_alt);
        };
        let lower = raw_src.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("//")
            || lower.starts_with("ftp://")
            || lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || raw_src.starts_with('#')
        {
            self.add_warning("asset_skipped");
            return fallback_image_text(&clean_alt);
        }
        let title_owned = img
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|t| format!("\"{}\"", t.replace('"', "\\\"").replace(['\r', '\n'], " ")));
        if lower.starts_with("data:") {
            let Ok(normalized_uri) = crate::export::image_util::process_typst_data_uri(raw_src) else {
                self.add_warning("asset_skipped");
                return fallback_image_text(&clean_alt);
            };
            let dest_with_title = match title_owned {
                Some(ref t) => format!("{normalized_uri} {t}"),
                None => normalized_uri,
            };
            return self.handle_image(&clean_alt, &dest_with_title);
        }
        let dest_with_title = match title_owned {
            Some(ref t) => {
                if raw_src.chars().any(char::is_whitespace) {
                    format!("<{raw_src}> {t}")
                } else {
                    format!("{raw_src} {t}")
                }
            }
            None => {
                if raw_src.chars().any(char::is_whitespace) {
                    format!("<{raw_src}>")
                } else {
                    raw_src.to_string()
                }
            }
        };
        self.handle_image(&clean_alt, &dest_with_title)
    }

    pub(super) fn handle_image(&mut self, alt: &str, raw_dest: &str) -> String {
        let dest_trimmed = raw_dest.trim();
        let (path_token, title_suffix) = split_image_dest_and_title(dest_trimmed);
        let lower = path_token.to_ascii_lowercase();

        if path_token.is_empty() {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || path_token.starts_with('#')
        {
            return match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    format!("![{alt}]({dest_trimmed})")
                }
                PreprocessTarget::PandocDocx | PreprocessTarget::PandocTypst => {
                    self.add_warning("asset_skipped");
                    fallback_image_text(alt)
                }
            };
        }

        if lower.starts_with("data:") {
            return match self.target {
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => {
                    if lower.starts_with("data:image/svg")
                        && crate::export::image_util::process_typst_data_uri(path_token).is_err()
                    {
                        self.add_warning("asset_skipped");
                        fallback_image_text(alt)
                    } else {
                        format!("![{alt}]({dest_trimmed})")
                    }
                }
                PreprocessTarget::PandocDocx => {
                    match crate::export::image_util::process_typst_data_uri(path_token) {
                        Ok(rewritten_uri) => {
                            if let Some(title) = title_suffix {
                                format!("![{alt}]({rewritten_uri} {title})")
                            } else {
                                format!("![{alt}]({rewritten_uri})")
                            }
                        }
                        Err(_) => {
                            self.add_warning("asset_skipped");
                            fallback_image_text(alt)
                        }
                    }
                }
                PreprocessTarget::PandocTypst => {
                    match crate::export::image_util::process_typst_data_uri(path_token) {
                        Ok(rewritten_uri) => {
                            if let Some(b64_svg) =
                                rewritten_uri.strip_prefix("data:image/svg+xml;base64,")
                                && let Ok(svg_bytes) = STANDARD.decode(b64_svg)
                            {
                                let next_idx = self.assets.len() + 1;
                                let rel = format!("assets/{next_idx}_inline.svg");
                                self.assets.push(CollectedAsset {
                                    original_ref: "data:image/svg+xml".to_string(),
                                    source_path: PathBuf::from(&rel),
                                    archive_rel_path: rel.clone(),
                                    transcoded_bytes: Some(svg_bytes),
                                });
                                return if let Some(title) = title_suffix {
                                    format!("![{alt}]({rel} {title})")
                                } else {
                                    format!("![{alt}]({rel})")
                                };
                            }
                            if let Some(title) = title_suffix {
                                format!("![{alt}]({rewritten_uri} {title})")
                            } else {
                                format!("![{alt}]({rewritten_uri})")
                            }
                        }
                        Err(_) => {
                            self.add_warning("asset_skipped");
                            fallback_image_text(alt)
                        }
                    }
                }
            };
        }

        let candidate_path = resolve_local_image_candidate(
            path_token,
            self.has_asset_root,
            self.allowed_asset_root.as_deref(),
        );
        let Some(src_path) = candidate_path else {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        };

        let Ok(canonical_src) = std::fs::canonicalize(&src_path) else {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        };

        if self.has_asset_root {
            let allowed = self
                .allowed_asset_root
                .as_ref()
                .is_some_and(|root| canonical_src.starts_with(root));
            if !allowed {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            }
        }

        if !canonical_src.is_file() {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        let ext_hint = canonical_src
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase());
        if !matches!(
            ext_hint.as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "svg")
        ) {
            self.add_warning("asset_skipped");
            return fallback_image_text(alt);
        }

        let rel_path = if let Some(existing) = self.assets_by_canonical.get(&canonical_src) {
            existing.clone()
        } else {
            let Ok(raw_bytes) = crate::export::image_util::read_bounded_local_image(&canonical_src) else {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            };
            let Ok(prepared) =
                crate::export::image_util::prepare_typst_local_image(&raw_bytes, ext_hint.as_deref())
            else {
                self.add_warning("asset_skipped");
                return fallback_image_text(alt);
            };

            let next_idx = self.assets.len() + 1;
            let base_file_name = canonical_src
                .file_name()
                .and_then(|n| n.to_str())
                .map(sanitize_asset_filename)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("image_{next_idx}.png"));

            let (file_name, transcoded_bytes) = match self.target {
                PreprocessTarget::PandocTypst | PreprocessTarget::PandocDocx => {
                    let adjusted_name = if ext_hint.as_deref() == Some(prepared.ext) {
                        base_file_name
                    } else {
                        Path::new(&base_file_name)
                            .with_extension(prepared.ext)
                            .to_string_lossy()
                            .into_owned()
                    };
                    (adjusted_name, prepared.transcoded_png)
                }
                PreprocessTarget::Markdown
                | PreprocessTarget::MarkdownZip
                | PreprocessTarget::ObsidianMarkdown => (base_file_name, None),
            };

            let rel = format!("assets/{next_idx}_{file_name}");
            self.assets_by_canonical
                .insert(canonical_src.clone(), rel.clone());
            self.assets.push(CollectedAsset {
                original_ref: path_token.to_string(),
                source_path: canonical_src.clone(),
                archive_rel_path: rel.clone(),
                transcoded_bytes,
            });
            rel
        };

        let rewritten_dest = match self.target {
            PreprocessTarget::MarkdownZip
            | PreprocessTarget::ObsidianMarkdown
            | PreprocessTarget::PandocDocx
            | PreprocessTarget::PandocTypst => rel_path,
            PreprocessTarget::Markdown => {
                let stripped = strip_windows_verbatim_prefix(&canonical_src);
                if stripped.chars().any(char::is_whitespace) {
                    format!("<{stripped}>")
                } else {
                    stripped
                }
            }
        };

        if let Some(title) = title_suffix {
            format!("![{alt}]({rewritten_dest} {title})")
        } else {
            format!("![{alt}]({rewritten_dest})")
        }
    }
}

pub(crate) fn materialize_data_uri_images_for_pandoc(
    markdown: &str,
    start_asset_idx: usize,
) -> (String, Vec<CollectedAsset>, bool) {
    if !markdown.to_ascii_lowercase().contains("data:") {
        return (markdown.to_string(), Vec::new(), false);
    }
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut out_lines = Vec::with_capacity(lines.len());
    let mut extra_assets = Vec::new();
    let mut next_idx = start_asset_idx;
    let mut any_skipped = false;
    let mut i = 0usize;
    let mut prev_blank = true;

    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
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
            prev_blank = false;
            continue;
        }
        if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
            out_lines.push(line.to_string());
            i += 1;
            while i < lines.len()
                && (lines[i].trim().is_empty()
                    || lines[i].starts_with("    ")
                    || lines[i].starts_with('\t'))
            {
                out_lines.push(lines[i].to_string());
                i += 1;
            }
            prev_blank = false;
            continue;
        }

        let bytes = line.as_bytes();
        let mut idx = 0usize;
        let mut out = String::with_capacity(line.len());
        while idx < bytes.len() {
            if bytes[idx] == b'`' {
                let ticks = count_repeating(bytes, idx, b'`');
                if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                    out.push_str(&line[idx..close_pos + ticks]);
                    idx = close_pos + ticks;
                    continue;
                }
                out.push_str(&line[idx..idx + ticks]);
                idx += ticks;
                continue;
            }
            if bytes[idx] == b'$' {
                let dlen = count_repeating(bytes, idx, b'$');
                if dlen <= 2
                    && let Some(close_pos) = find_closing_math(line, idx + dlen, dlen)
                {
                    out.push_str(&line[idx..close_pos + dlen]);
                    idx = close_pos + dlen;
                    continue;
                }
                out.push_str(&line[idx..idx + dlen]);
                idx += dlen;
                continue;
            }
            if line[idx..].starts_with("![")
                && let Some((alt, raw_dest, consumed)) = parse_md_image(&line[idx..])
            {
                let (path_token, title_suffix) = split_image_dest_and_title(raw_dest.trim());
                if path_token
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
                {
                    if let Ok(normalized_uri) = crate::export::image_util::process_typst_data_uri(path_token)
                        && let Some((mime, b64)) = normalized_uri
                            .strip_prefix("data:")
                            .and_then(|s| s.split_once(";base64,"))
                        && let Ok(decoded) = STANDARD.decode(b64)
                    {
                        let ext = match mime {
                            "image/png" => "png",
                            "image/jpeg" | "image/jpg" => "jpg",
                            "image/gif" => "gif",
                            "image/webp" => "webp",
                            "image/svg+xml" => "svg",
                            _ => "png",
                        };
                        next_idx += 1;
                        let rel = format!("assets/{next_idx}_inline.{ext}");
                        extra_assets.push(CollectedAsset {
                            original_ref: "data:image".to_string(),
                            source_path: PathBuf::from(&rel),
                            archive_rel_path: rel.clone(),
                            transcoded_bytes: Some(decoded),
                        });
                        if let Some(t) = title_suffix {
                            out.push_str(&format!("![{alt}]({rel} {t})"));
                        } else {
                            out.push_str(&format!("![{alt}]({rel})"));
                        }
                    } else {
                        any_skipped = true;
                        out.push_str(&fallback_image_text(&alt));
                    }
                    idx += consumed;
                    continue;
                }
            }
            let ch = line[idx..].chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }
        out_lines.push(out);
        prev_blank = line.trim().is_empty();
        i += 1;
    }

    (out_lines.join("\n"), extra_assets, any_skipped)
}

pub(crate) struct ParsedHtmlImg {
    pub src: Option<String>,
    pub alt: String,
    pub title: Option<String>,
    pub consumed: usize,
}

fn unescape_html_attr_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi_rel) = raw[i + 1..].find(';')
            && semi_rel <= 32
        {
            let entity = &raw[i + 1..i + 1 + semi_rel];
            let decoded = match entity {
                "amp" | "AMP" => Some('&'),
                "lt" | "LT" => Some('<'),
                "gt" | "GT" => Some('>'),
                "quot" | "QUOT" => Some('"'),
                "apos" | "APOS" => Some('\''),
                "nbsp" | "NBSP" => Some(' '),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    let hex = entity[2..].trim_start_matches('0');
                    let hex = if hex.is_empty() { "0" } else { hex };
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .filter(|&cp| cp != 0)
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    let dec = entity[1..].trim_start_matches('0');
                    let dec = if dec.is_empty() { "0" } else { dec };
                    dec.parse::<u32>()
                        .ok()
                        .filter(|&cp| cp != 0)
                        .and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += 1 + semi_rel + 1;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(crate) fn has_unclosed_html_img(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'`' {
            let ticks = count_repeating(bytes, idx, b'`');
            if let Some(close_pos) = find_closing_ticks(bytes, idx + ticks, ticks) {
                idx = close_pos + ticks;
                continue;
            }
            idx += ticks;
            continue;
        }
        if bytes[idx] == b'<'
            && s.get(idx + 1..idx + 4)
                .is_some_and(|tag| tag.eq_ignore_ascii_case("img"))
            && s[idx + 4..]
                .chars()
                .next()
                .is_none_or(|c| c.is_ascii_whitespace() || c == '/')
        {
            if let Some(img) = parse_html_img_tag(&s[idx..]) {
                idx += img.consumed;
                continue;
            }
            return true;
        }
        idx += s[idx..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub(crate) fn parse_html_img_tag(slice: &str) -> Option<ParsedHtmlImg> {
    if slice.len() < 5 || slice.as_bytes()[0] != b'<' {
        return None;
    }
    if !slice.get(1..4)?.eq_ignore_ascii_case("img") {
        return None;
    }
    let next_ch = slice[4..].chars().next()?;
    if !(next_ch.is_ascii_whitespace() || next_ch == '/' || next_ch == '>') {
        return None;
    }

    let bytes = slice.as_bytes();
    let mut k = 4usize;
    let mut quote: Option<u8> = None;
    let mut close_gt: Option<usize> = None;
    while k < bytes.len() {
        let b = bytes[k];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            close_gt = Some(k);
            break;
        }
        k += slice[k..].chars().next().map_or(1, char::len_utf8);
    }
    let gt = close_gt?;
    let attr_str = &slice[4..gt];
    let attr_bytes = attr_str.as_bytes();
    let mut p = 0usize;
    let mut src: Option<String> = None;
    let mut alt: Option<String> = None;
    let mut title: Option<String> = None;

    while p < attr_bytes.len() {
        while p < attr_bytes.len() && (attr_bytes[p].is_ascii_whitespace() || attr_bytes[p] == b'/')
        {
            p += 1;
        }
        if p >= attr_bytes.len() {
            break;
        }
        let name_start = p;
        while p < attr_bytes.len()
            && !attr_bytes[p].is_ascii_whitespace()
            && !matches!(attr_bytes[p], b'=' | b'/' | b'"' | b'\'')
        {
            p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
        }
        if p == name_start {
            p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let name = &attr_str[name_start..p];
        while p < attr_bytes.len() && attr_bytes[p].is_ascii_whitespace() {
            p += 1;
        }
        let val = if p < attr_bytes.len() && attr_bytes[p] == b'=' {
            p += 1;
            while p < attr_bytes.len() && attr_bytes[p].is_ascii_whitespace() {
                p += 1;
            }
            if p < attr_bytes.len() && (attr_bytes[p] == b'"' || attr_bytes[p] == b'\'') {
                let q = attr_bytes[p];
                p += 1;
                let v_start = p;
                while p < attr_bytes.len() && attr_bytes[p] != q {
                    p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
                }
                let raw_v = &attr_str[v_start..p];
                if p < attr_bytes.len() {
                    p += 1;
                }
                unescape_html_attr_entities(raw_v)
            } else {
                let v_start = p;
                while p < attr_bytes.len() && !attr_bytes[p].is_ascii_whitespace() {
                    p += attr_str[p..].chars().next().map_or(1, char::len_utf8);
                }
                let mut raw_v = &attr_str[v_start..p];
                if p == attr_bytes.len() && raw_v.ends_with('/') {
                    raw_v = &raw_v[..raw_v.len() - 1];
                }
                unescape_html_attr_entities(raw_v)
            }
        } else {
            String::new()
        };

        if name.eq_ignore_ascii_case("src") && src.is_none() {
            src = Some(val);
        } else if name.eq_ignore_ascii_case("alt") && alt.is_none() {
            alt = Some(val);
        } else if name.eq_ignore_ascii_case("title") && title.is_none() {
            title = Some(val);
        }
    }

    Some(ParsedHtmlImg {
        src,
        alt: alt.unwrap_or_default(),
        title,
        consumed: gt + 1,
    })
}

pub(super) fn parse_md_image(slice: &str) -> Option<(String, String, usize)> {
    let bytes = slice.as_bytes();
    if bytes.len() < 5 || !slice.starts_with("![") {
        return None;
    }
    let mut i = 2;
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
    if depth != 0 || i + 1 >= bytes.len() || bytes[i + 1] != b'(' {
        return None;
    }
    let alt = slice[2..i].to_string();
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
                return Some((alt, dest, j + 1));
            }
        }
        j += slice[j..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    None
}

fn normalize_ref_label(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn parse_ref_def_line(line: &str) -> Option<(String, String)> {
    let mut trimmed = line;
    let leading_spaces = trimmed.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    trimmed = &trimmed[leading_spaces..];
    while let Some(rest) = strip_blockquote_prefix(trimmed) {
        trimmed = rest.trim_start();
    }
    if !trimmed.starts_with('[') {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut i = 1usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += next_escaped_advance(trimmed, i);
            continue;
        }
        if bytes[i] == b'[' {
            return None;
        }
        if bytes[i] == b']' {
            break;
        }
        i += trimmed[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    if i >= bytes.len() || bytes[i] != b']' || bytes.get(i + 1) != Some(&b':') {
        return None;
    }
    let label = normalize_ref_label(&trimmed[1..i]);
    if label.is_empty() {
        return None;
    }
    let dest_part = trimmed[i + 2..].trim();
    Some((label, dest_part.to_string()))
}

pub(super) fn collect_markdown_ref_defs(lines: &[&str]) -> HashMap<String, String> {
    let mut defs = HashMap::new();
    let mut i = 0usize;
    let mut prev_blank = true;
    while i < lines.len() {
        let line = lines[i];
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len, _)) = parse_fence_open(trimmed_start) {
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
        if let Some(after_open) = trimmed_start.strip_prefix("$$") {
            let open_end = line.len() - after_open.len();
            if find_closing_math(line, open_end, 2).is_none() {
                i += 1;
                while i < lines.len() {
                    if find_closing_math(lines[i], 0, 2).is_some() {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                prev_blank = false;
                continue;
            }
        }
        if prev_blank && (line.starts_with("    ") || line.starts_with('\t')) {
            i += 1;
            while i < lines.len()
                && (lines[i].trim().is_empty()
                    || lines[i].starts_with("    ")
                    || lines[i].starts_with('\t'))
            {
                i += 1;
            }
            prev_blank = false;
            continue;
        }

        if let Some((label, mut dest)) = parse_ref_def_line(line) {
            if dest.is_empty()
                && i + 1 < lines.len()
                && !lines[i + 1].trim().is_empty()
            {
                dest = lines[i + 1].trim().to_string();
            }
            if !dest.is_empty() {
                defs.entry(label).or_insert(dest);
            }
        }

        prev_blank = line.trim().is_empty();
        i += 1;
    }
    defs
}

pub(super) fn parse_md_ref_image(
    slice: &str,
    ref_defs: &HashMap<String, String>,
) -> Option<(String, String, usize)> {
    let bytes = slice.as_bytes();
    if bytes.len() < 3 || !slice.starts_with("![") {
        return None;
    }
    let mut i = 2usize;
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
    if depth != 0 || i >= bytes.len() {
        return None;
    }
    let alt = &slice[2..i];
    match bytes.get(i + 1) {
        Some(b'(') => None,
        Some(b'[') => {
            let mut k = i + 2;
            while k < bytes.len() {
                if bytes[k] == b'\\' && k + 1 < bytes.len() {
                    k += next_escaped_advance(slice, k);
                    continue;
                }
                if bytes[k] == b'[' {
                    return None;
                }
                if bytes[k] == b']' {
                    break;
                }
                k += slice[k..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
            if k >= bytes.len() || bytes[k] != b']' {
                return None;
            }
            let raw_label = &slice[i + 2..k];
            let effective = if raw_label.trim().is_empty() {
                alt
            } else {
                raw_label
            };
            let key = normalize_ref_label(effective);
            let dest = ref_defs.get(&key)?.clone();
            Some((alt.to_string(), dest, k + 1))
        }
        _ => {
            let key = normalize_ref_label(alt);
            let dest = ref_defs.get(&key)?.clone();
            Some((alt.to_string(), dest, i + 1))
        }
    }
}

fn split_image_dest_and_title(dest: &str) -> (&str, Option<&str>) {
    let trimmed = dest.trim();
    if let Some(after_lt) = trimmed.strip_prefix('<')
        && let Some(end_gt) = after_lt.find('>')
    {
        let path = &after_lt[..end_gt];
        let rest = after_lt[end_gt + 1..].trim();
        return (path, if rest.is_empty() { None } else { Some(rest) });
    }
    for (idx, ch) in trimmed.char_indices() {
        if ch.is_whitespace() {
            let path = &trimmed[..idx];
            let rest = trimmed[idx..].trim();
            return (path, if rest.is_empty() { None } else { Some(rest) });
        }
    }
    (trimmed, None)
}

fn fallback_image_text(alt: &str) -> String {
    if alt.is_empty() {
        String::new()
    } else {
        format!("[{alt}]")
    }
}

fn is_strictly_relative_path(path: &Path) -> bool {
    if path.is_absolute() || path.has_root() {
        return false;
    }
    matches!(
        path.components().next(),
        Some(
            std::path::Component::Normal(_)
                | std::path::Component::CurDir
                | std::path::Component::ParentDir
        )
    )
}

pub(crate) fn resolve_local_image_candidate(
    token: &str,
    has_asset_root: bool,
    allowed_asset_root: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = token.trim().trim_matches(|c| c == '<' || c == '>');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("file://"))
    {
        let rest = &trimmed[7..];
        let cleaned = if let Some(win) = rest.strip_prefix('/')
            && win.as_bytes().get(1) == Some(&b':')
        {
            win
        } else {
            rest
        };
        let p = PathBuf::from(cleaned);
        if p.is_absolute() {
            return Some(p);
        }
        if has_asset_root {
            if !is_strictly_relative_path(&p) {
                return None;
            }
            return allowed_asset_root.map(|root| root.join(&p));
        }
        return Some(p);
    }
    if trimmed.contains("://") {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        return Some(p);
    }
    if has_asset_root {
        if !is_strictly_relative_path(&p) {
            return None;
        }
        let root = allowed_asset_root?;
        let joined = root.join(&p);
        if joined.exists() {
            return Some(joined);
        }
        return None;
    }
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

fn sanitize_asset_filename(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(crate) fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(unc_rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc_rest}");
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s.into_owned()
}
