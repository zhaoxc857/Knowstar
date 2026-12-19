use std::path::Path;

use crate::error::AppResult;

use super::{
    FlatSectionItem, ParseProgressFn, RawParsedDocument, build_nested_sections, decode_text_bytes,
    fallback_title_for, make_text_block,
};

const CHARS_PER_VIRTUAL_PAGE: usize = 2000;

fn page_for_char_offset(chars_seen: usize) -> i32 {
    ((chars_seen / CHARS_PER_VIRTUAL_PAGE) + 1).max(1) as i32
}

fn is_cjk_numeral_or_digit(ch: char) -> bool {
    ch.is_ascii_digit()
        || matches!(
            ch,
            '零' | '〇' | '一' | '二' | '两' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千' | '万'
        )
}

fn match_txt_heading_pattern(line: &str) -> Option<(i32, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 1. ATX `#..###### Title`
    if trimmed.starts_with('#') {
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) {
            let rest = &trimmed[hashes..];
            if rest.starts_with([' ', '\t']) {
                let heading = rest.trim();
                if !heading.is_empty() {
                    return Some((hashes as i32, heading.to_string()));
                }
            }
        }
    }

    // 2. Chinese `第[一二三...0-9]+[章节回部篇]...`
    if let Some(after_di) = trimmed.strip_prefix('第') {
        let mut num_bytes = 0usize;
        let mut num_chars = 0usize;
        for ch in after_di.chars() {
            if is_cjk_numeral_or_digit(ch) {
                num_bytes += ch.len_utf8();
                num_chars += 1;
            } else {
                break;
            }
        }
        if num_chars >= 1
            && let Some(unit) = after_di[num_bytes..].chars().next()
            && matches!(unit, '章' | '节' | '回' | '部' | '篇')
        {
            let level = if unit == '节' { 2 } else { 1 };
            return Some((level, trimmed.to_string()));
        }
    }

    // 3. `Chapter \d+.*` (case-insensitive)
    if let Some(prefix) = trimmed.get(..7)
        && prefix.eq_ignore_ascii_case("chapter")
        && trimmed[7..].starts_with([' ', '\t'])
    {
        let after_ws = trimmed[7..].trim_start();
        if after_ws.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some((1, trimmed.to_string()));
        }
    }

    // 4. Numbered section `\d+(?:\.\d+)*\.?\s+\S.*`
    let bytes = trimmed.as_bytes();
    if bytes[0].is_ascii_digit() {
        let mut i = 0usize;
        let mut dot_segments = 0usize;
        loop {
            let seg_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == seg_start {
                return None;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                if i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit() {
                    dot_segments += 1;
                    i += 1;
                    continue;
                }
                i += 1;
                break;
            }
            break;
        }
        if i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            let after_num = trimmed[i..].trim_start();
            if !after_num.is_empty() {
                let level = ((dot_segments + 1) as i32).clamp(1, 6);
                return Some((level, trimmed.to_string()));
            }
        }
    }

    None
}

fn split_blank_line_paragraphs(content: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut cur_lines: Vec<&str> = Vec::new();
    for line in content.lines() {
        if line.trim().is_empty() {
            if !cur_lines.is_empty() {
                let joined = cur_lines.join("\n").trim().to_string();
                if !joined.is_empty() {
                    paragraphs.push(joined);
                }
                cur_lines.clear();
            }
        } else {
            cur_lines.push(line);
        }
    }
    if !cur_lines.is_empty() {
        let joined = cur_lines.join("\n").trim().to_string();
        if !joined.is_empty() {
            paragraphs.push(joined);
        }
    }
    paragraphs
}

pub(crate) fn parse_txt(
    path: &Path,
    title_hint: Option<&str>,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let fallback_title = fallback_title_for(path, title_hint);
    let raw = std::fs::read(path)?;
    let content = decode_text_bytes(&raw);
    on_progress("parse", 0, 1);

    let paragraphs = split_blank_line_paragraphs(&content);
    let mut flat_items: Vec<FlatSectionItem> = Vec::new();
    let mut cur_level = 1i32;
    let mut cur_title = fallback_title.clone();
    let mut cur_page_start = 1i32;
    let mut cur_blocks = Vec::new();
    let mut has_active_section = false;
    let mut chars_seen = 0usize;

    for para in paragraphs {
        let mut lines_iter = para.lines();
        let first_line = lines_iter.next().unwrap_or("").trim();
        let rest_lines: String = lines_iter.collect::<Vec<_>>().join("\n").trim().to_string();
        let first_char_len = first_line.chars().count();
        let is_single_line = rest_lines.is_empty();

        let is_heading_candidate = (is_single_line && first_char_len < 120)
            || (first_char_len <= 80
                && !first_line.ends_with(['.', '。', '!', '！', '?', '？', ';', '；']));
        let detected_heading = if is_heading_candidate {
            match_txt_heading_pattern(first_line)
        } else {
            None
        };

        if let Some((lvl, heading_title)) = detected_heading {
            if !cur_blocks.is_empty() || has_active_section {
                flat_items.push(FlatSectionItem {
                    level: cur_level,
                    title: cur_title.clone(),
                    page_start: cur_page_start,
                    page_end: page_for_char_offset(chars_seen),
                    blocks: std::mem::take(&mut cur_blocks),
                    images: Vec::new(),
                });
            }
            cur_level = lvl;
            cur_title = if heading_title.is_empty() {
                fallback_title.clone()
            } else {
                heading_title
            };
            cur_page_start = page_for_char_offset(chars_seen);
            has_active_section = true;
            chars_seen += first_char_len;

            if !rest_lines.is_empty() {
                let pg = page_for_char_offset(chars_seen);
                chars_seen += rest_lines.chars().count();
                cur_blocks.push(make_text_block("text", pg, rest_lines));
            }
        } else {
            let pg = page_for_char_offset(chars_seen);
            chars_seen += para.chars().count();
            cur_blocks.push(make_text_block("text", pg, para));
            has_active_section = true;
        }
    }

    let end_pg = page_for_char_offset(chars_seen);
    if !cur_blocks.is_empty() || has_active_section || flat_items.is_empty() {
        flat_items.push(FlatSectionItem {
            level: cur_level,
            title: cur_title,
            page_start: cur_page_start,
            page_end: end_pg,
            blocks: cur_blocks,
            images: Vec::new(),
        });
    }

    let sections = build_nested_sections(flat_items, &fallback_title);
    let doc_title = if title_hint.map(str::trim).is_some_and(|t| !t.is_empty())
        && sections.len() == 1
        && sections[0].title == fallback_title
    {
        fallback_title
    } else {
        sections
            .first()
            .map(|s| s.title.clone())
            .unwrap_or(fallback_title)
    };

    on_progress("parse", 1, 1);
    Ok(RawParsedDocument {
        title: doc_title,
        kind: "txt".to_string(),
        page_count: end_pg.max(1),
        sections,
        slides: Vec::new(),
        warnings: Vec::new(),
    })
}
