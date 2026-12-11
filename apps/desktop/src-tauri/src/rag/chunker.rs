use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::sidecar::{DocSection, DocTree};

pub const DEFAULT_TARGET_TOKENS: usize = 500;
pub const DEFAULT_OVERLAP_TOKENS: usize = 75;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionRow {
    pub id: String,
    pub material_id: String,
    pub parent_id: Option<String>,
    pub ord: i64,
    pub level: i32,
    pub title: String,
    pub page_start: i32,
    pub page_end: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkRow {
    pub id: String,
    pub section_id: String,
    pub material_id: String,
    pub ord: i64,
    pub text: String,
    pub page_start: i32,
    pub page_end: i32,
    pub bbox_json: Option<String>,
    pub token_count: i64,
}

#[derive(Debug, Clone, Serialize)]
struct BboxEntry {
    page: i32,
    bbox: [f64; 4],
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CharCounts {
    cjk: usize,
    non_cjk: usize,
}

impl CharCounts {
    fn from_str(text: &str) -> Self {
        let mut cjk = 0usize;
        let mut non_cjk = 0usize;
        for ch in text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            if is_cjk_char(ch) {
                cjk += 1;
            } else {
                non_cjk += 1;
            }
        }
        Self { cjk, non_cjk }
    }

    fn add(self, other: Self) -> Self {
        Self {
            cjk: self.cjk + other.cjk,
            non_cjk: self.non_cjk + other.non_cjk,
        }
    }

    fn tokens(self) -> usize {
        if self.cjk == 0 && self.non_cjk == 0 {
            0
        } else {
            ((self.cjk * 5).div_ceil(4) + self.non_cjk.div_ceil(4)).max(1)
        }
    }
}

#[derive(Debug, Clone)]
struct TextSegment {
    text: String,
    page: i32,
    bbox: Option<[f64; 4]>,
    counts: CharCounts,
    is_atomic: bool,
}

impl TextSegment {
    fn new(text: String, page: i32, bbox: Option<[f64; 4]>, is_atomic: bool) -> Self {
        let counts = CharCounts::from_str(&text);
        Self {
            text,
            page,
            bbox,
            counts,
            is_atomic,
        }
    }
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

pub fn estimate_tokens(text: &str) -> usize {
    CharCounts::from_str(text).tokens()
}

pub fn chunk_doctree_default(material_id: &str, doctree: &DocTree) -> (Vec<SectionRow>, Vec<ChunkRow>) {
    chunk_doctree(material_id, doctree, DEFAULT_TARGET_TOKENS, DEFAULT_OVERLAP_TOKENS)
}

pub fn chunk_doctree(
    material_id: &str,
    doctree: &DocTree,
    target_tokens: usize,
    overlap_tokens: usize,
) -> (Vec<SectionRow>, Vec<ChunkRow>) {
    let target = target_tokens.max(1);
    let overlap = overlap_tokens.min(target / 2);

    let mut sections_out = Vec::new();
    let mut chunks_out = Vec::new();

    if doctree.sections.is_empty() {
        let title = if doctree.title.trim().is_empty() {
            "Document".to_string()
        } else {
            doctree.title.trim().to_string()
        };
        sections_out.push(SectionRow {
            id: Uuid::now_v7().to_string(),
            material_id: material_id.to_string(),
            parent_id: None,
            ord: 0,
            level: 1,
            title,
            page_start: 1,
            page_end: doctree.page_count.max(1),
        });
        return (sections_out, chunks_out);
    }

    for sec in &doctree.sections {
        flatten_and_chunk_section(
            material_id,
            None,
            sec,
            target,
            overlap,
            &mut sections_out,
            &mut chunks_out,
        );
    }

    (sections_out, chunks_out)
}

fn flatten_and_chunk_section(
    material_id: &str,
    parent_id: Option<String>,
    sec: &DocSection,
    target_tokens: usize,
    overlap_tokens: usize,
    sections_out: &mut Vec<SectionRow>,
    chunks_out: &mut Vec<ChunkRow>,
) {
    let section_id = Uuid::now_v7().to_string();
    let page_start = sec.page_start.max(1);
    let page_end = sec.page_end.max(page_start);
    let ord = sections_out.len() as i64;
    let title = if sec.title.trim().is_empty() {
        "Section".to_string()
    } else {
        sec.title.trim().to_string()
    };

    sections_out.push(SectionRow {
        id: section_id.clone(),
        material_id: material_id.to_string(),
        parent_id,
        ord,
        level: sec.level.max(1),
        title,
        page_start,
        page_end,
    });

    let mut segments = Vec::new();
    for block in &sec.blocks {
        let Some(raw) = block.text.as_deref() else {
            continue;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let page = block.page.max(page_start);
        let units = split_into_atomic_units(trimmed);
        if units.is_empty() {
            continue;
        }
        for (unit_text, is_atomic) in units {
            split_segment_if_oversized(
                TextSegment::new(unit_text, page, block.bbox, is_atomic),
                target_tokens,
                overlap_tokens,
                &mut segments,
            );
        }
    }

    pack_segments_into_chunks(
        material_id,
        &section_id,
        page_start,
        &segments,
        target_tokens,
        overlap_tokens,
        chunks_out,
    );

    for child in &sec.children {
        flatten_and_chunk_section(
            material_id,
            Some(section_id.clone()),
            child,
            target_tokens,
            overlap_tokens,
            sections_out,
            chunks_out,
        );
    }
}

fn parse_fence_open(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_fence_close(line: &str, fence_ch: char, open_len: usize) -> bool {
    let trimmed = line.trim_start();
    let count = trimmed.chars().take_while(|&c| c == fence_ch).count();
    count >= open_len && trimmed[count..].trim().is_empty()
}

fn count_unescaped_double_dollars(line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'$' && bytes[i + 1] == b'$' {
            count += 1;
            i += 2;
            continue;
        }
        i += 1;
    }
    count
}

fn is_markdown_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return false;
    }
    let mut has_dash = false;
    for ch in trimmed.chars() {
        if ch == '-' {
            has_dash = true;
        } else if !matches!(ch, '|' | ':' | ' ' | '\t') {
            return false;
        }
    }
    has_dash
}

fn is_single_atomic_block(text: &str) -> bool {
    let units = split_into_atomic_units(text);
    units.len() == 1 && units[0].1
}

fn split_into_atomic_units(text: &str) -> Vec<(String, bool)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }

    let mut units: Vec<(String, bool)> = Vec::new();
    let mut prose_buf: Vec<&str> = Vec::new();
    let flush_prose = |buf: &mut Vec<&str>, out: &mut Vec<(String, bool)>| {
        let joined = buf.join("\n").trim().to_string();
        if !joined.is_empty() {
            out.push((joined, false));
        }
        buf.clear();
    };

    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];

        if let Some((fence_ch, open_len)) = parse_fence_open(line) {
            flush_prose(&mut prose_buf, &mut units);
            let mut end = i + 1;
            while end < lines.len() {
                if is_fence_close(lines[end], fence_ch, open_len) {
                    end += 1;
                    break;
                }
                end += 1;
            }
            let block = lines[i..end].join("\n").trim().to_string();
            if !block.is_empty() {
                units.push((block, true));
            }
            i = end;
            continue;
        }

        let dollar_count = count_unescaped_double_dollars(line);
        if dollar_count % 2 == 1 {
            flush_prose(&mut prose_buf, &mut units);
            let mut end = i + 1;
            let mut parity = dollar_count % 2;
            while end < lines.len() && parity != 0 {
                parity = (parity + count_unescaped_double_dollars(lines[end])) % 2;
                end += 1;
            }
            let block = lines[i..end].join("\n").trim().to_string();
            if !block.is_empty() {
                units.push((block, true));
            }
            i = end;
            continue;
        }
        if line.trim_start().starts_with("$$") && dollar_count >= 2 {
            flush_prose(&mut prose_buf, &mut units);
            let block = line.trim().to_string();
            if !block.is_empty() {
                units.push((block, true));
            }
            i += 1;
            continue;
        }

        if line.contains('|')
            && i + 1 < lines.len()
            && is_markdown_table_separator(lines[i + 1])
        {
            flush_prose(&mut prose_buf, &mut units);
            let mut end = i + 2;
            while end < lines.len() {
                let row = lines[end].trim();
                if row.is_empty() || !row.contains('|') {
                    break;
                }
                end += 1;
            }
            let block = lines[i..end].join("\n").trim().to_string();
            if !block.is_empty() {
                units.push((block, true));
            }
            i = end;
            continue;
        }

        if line.trim().is_empty() {
            flush_prose(&mut prose_buf, &mut units);
        } else {
            prose_buf.push(line);
        }
        i += 1;
    }

    flush_prose(&mut prose_buf, &mut units);
    units
}

fn pack_wrapped_lines(
    body_lines: &[&str],
    prefix: &str,
    suffix: &str,
    target_tokens: usize,
) -> Option<Vec<String>> {
    let wrapper_sample = match (prefix.is_empty(), suffix.is_empty()) {
        (true, true) => String::new(),
        (false, true) => prefix.to_string(),
        (true, false) => suffix.to_string(),
        (false, false) => format!("{prefix}\n{suffix}"),
    };
    let wrapper_counts = CharCounts::from_str(&wrapper_sample);
    if target_tokens <= wrapper_counts.tokens() + 1 {
        return None;
    }
    let inner_budget = target_tokens - wrapper_counts.tokens();

    let mut pieces: Vec<String> = Vec::new();
    for &raw_line in body_lines {
        let line = raw_line.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        if CharCounts::from_str(line).tokens() <= inner_budget {
            pieces.push(line.to_string());
        } else {
            for sub in split_prose_to_fit(line.trim(), inner_budget) {
                let st = sub.trim();
                if !st.is_empty() {
                    pieces.push(st.to_string());
                }
            }
        }
    }
    if pieces.is_empty() {
        return None;
    }

    let wrap_chunk = |body: &str| -> String {
        match (prefix.is_empty(), suffix.is_empty()) {
            (true, true) => body.to_string(),
            (false, true) => format!("{prefix}\n{body}"),
            (true, false) => format!("{body}\n{suffix}"),
            (false, false) => format!("{prefix}\n{body}\n{suffix}"),
        }
    };

    let mut out: Vec<String> = Vec::new();
    let mut buf: Vec<String> = Vec::new();
    let mut buf_counts = CharCounts::default();

    for piece in pieces {
        let p_counts = CharCounts::from_str(&piece);
        let candidate_counts = if buf.is_empty() {
            wrapper_counts.add(p_counts)
        } else {
            wrapper_counts.add(buf_counts).add(p_counts)
        };
        if !buf.is_empty() && candidate_counts.tokens() > target_tokens {
            out.push(wrap_chunk(&buf.join("\n")));
            buf.clear();
            buf_counts = p_counts;
            buf.push(piece);
        } else {
            buf_counts = buf_counts.add(p_counts);
            buf.push(piece);
        }
    }
    if !buf.is_empty() {
        out.push(wrap_chunk(&buf.join("\n")));
    }
    Some(out)
}

fn split_oversized_atomic_block(text: &str, target_tokens: usize) -> Vec<String> {
    let trimmed = text.trim();
    let lines: Vec<&str> = trimmed.lines().collect();

    // 1. Fenced code block: ```lang ... ``` or ~~~lang ... ~~~
    if let Some(&first_line) = lines.first()
        && let Some((fence_ch, open_len)) = parse_fence_open(first_line)
    {
        let open_line = first_line.trim_end();
        let has_close = lines.len() >= 2
            && lines
                .last()
                .is_some_and(|last| is_fence_close(last, fence_ch, open_len));
        let close_owned: String;
        let (body_slice, close_line): (&[&str], &str) = if has_close {
            (&lines[1..lines.len() - 1], lines[lines.len() - 1].trim())
        } else {
            close_owned = fence_ch.to_string().repeat(open_len);
            (&lines[1..], close_owned.as_str())
        };
        if let Some(wrapped) = pack_wrapped_lines(body_slice, open_line, close_line, target_tokens)
        {
            return wrapped;
        }
    }

    // 2. Display math block: $$ ... $$
    if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
        let inner = trimmed[2..trimmed.len() - 2].trim();
        if !inner.is_empty() && count_unescaped_double_dollars(inner) == 0 {
            let inner_lines: Vec<&str> = inner.lines().collect();
            if let Some(wrapped) = pack_wrapped_lines(&inner_lines, "$$", "$$", target_tokens) {
                return wrapped;
            }
        }
    }

    // 3. Markdown table: header + separator + data rows
    if lines.len() >= 3 && lines[0].contains('|') && is_markdown_table_separator(lines[1]) {
        let table_header = format!("{}\n{}", lines[0].trim(), lines[1].trim());
        let data_rows = &lines[2..];
        if let Some(wrapped) = pack_wrapped_lines(data_rows, &table_header, "", target_tokens) {
            return wrapped;
        }
    }

    if let Some(line_parts) = split_by_separator(trimmed, "\n", false)
        && line_parts.len() > 1
    {
        pack_or_recurse(line_parts, "\n", target_tokens)
    } else {
        split_prose_to_fit(trimmed, target_tokens)
    }
}

fn split_segment_if_oversized(
    seg: TextSegment,
    target_tokens: usize,
    overlap_tokens: usize,
    out: &mut Vec<TextSegment>,
) {
    if seg.counts.tokens() <= target_tokens {
        out.push(seg);
        return;
    }

    let segment_budget = target_tokens.saturating_sub(overlap_tokens).max(1);
    let pieces = if seg.is_atomic {
        split_oversized_atomic_block(&seg.text, segment_budget)
    } else {
        split_text_to_fit(&seg.text, segment_budget)
    };
    for piece in pieces {
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            out.push(TextSegment::new(
                trimmed.to_string(),
                seg.page,
                seg.bbox,
                is_single_atomic_block(trimmed),
            ));
        }
    }
}

fn split_prose_to_fit(text: &str, target_tokens: usize) -> Vec<String> {
    if estimate_tokens(text) <= target_tokens {
        return vec![text.to_string()];
    }

    // Try paragraphs, then lines, then sentences, then whitespace, then hard char chunks.
    if let Some(parts) = split_by_separator(text, "\n\n", false)
        && parts.len() > 1
    {
        return pack_or_recurse(parts, "\n\n", target_tokens);
    }
    if let Some(parts) = split_by_separator(text, "\n", false)
        && parts.len() > 1
    {
        return pack_or_recurse(parts, "\n", target_tokens);
    }
    let sentences = split_sentences(text);
    if sentences.len() > 1 {
        return pack_or_recurse(sentences, " ", target_tokens);
    }
    if let Some(words) = split_by_separator(text, " ", false)
        && words.len() > 1
    {
        return pack_or_recurse(words, " ", target_tokens);
    }

    hard_split_chars(text, target_tokens)
}

fn split_text_to_fit(text: &str, target_tokens: usize) -> Vec<String> {
    if estimate_tokens(text) <= target_tokens {
        return vec![text.to_string()];
    }

    let units = split_into_atomic_units(text);
    if units.len() > 1 {
        let mut out: Vec<String> = Vec::new();
        let mut buf: Vec<String> = Vec::new();
        let mut buf_counts = CharCounts::default();

        for (unit_text, is_atomic) in units {
            let unit_counts = CharCounts::from_str(&unit_text);
            if unit_counts.tokens() > target_tokens {
                if !buf.is_empty() {
                    out.push(buf.join("\n\n"));
                    buf.clear();
                    buf_counts = CharCounts::default();
                }
                if is_atomic {
                    out.extend(split_oversized_atomic_block(&unit_text, target_tokens));
                } else {
                    out.extend(split_prose_to_fit(&unit_text, target_tokens));
                }
                continue;
            }

            if !buf.is_empty() && buf_counts.add(unit_counts).tokens() > target_tokens {
                out.push(buf.join("\n\n"));
                buf.clear();
                buf_counts = CharCounts::default();
            }
            buf.push(unit_text);
            buf_counts = buf_counts.add(unit_counts);
        }

        if !buf.is_empty() {
            out.push(buf.join("\n\n"));
        }
        if !out.is_empty() {
            return out;
        }
    }

    split_prose_to_fit(text, target_tokens)
}

fn split_by_separator(text: &str, sep: &str, keep_sep: bool) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for piece in text.split(sep) {
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            if keep_sep {
                parts.push(format!("{trimmed}{sep}"));
            } else {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        let is_cjk_end = matches!(ch, '。' | '！' | '？' | '；');
        let is_ascii_end = matches!(ch, '.' | '!' | '?' | ';')
            && chars
                .peek()
                .is_none_or(|(_, next_ch)| next_ch.is_whitespace());
        if is_cjk_end || is_ascii_end {
            let end = idx + ch.len_utf8();
            let slice = text[start..end].trim();
            if !slice.is_empty() {
                result.push(slice.to_string());
            }
            start = end;
        }
    }

    if start < text.len() {
        let tail = text[start..].trim();
        if !tail.is_empty() {
            result.push(tail.to_string());
        }
    }
    result
}

fn pack_or_recurse(parts: Vec<String>, joiner: &str, target_tokens: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf: Vec<String> = Vec::new();
    let mut buf_counts = CharCounts::default();

    for part in parts {
        let part_counts = CharCounts::from_str(&part);
        if part_counts.tokens() > target_tokens {
            if !buf.is_empty() {
                out.push(buf.join(joiner));
                buf.clear();
                buf_counts = CharCounts::default();
            }
            out.extend(split_prose_to_fit(&part, target_tokens));
            continue;
        }

        if buf.is_empty() || buf_counts.add(part_counts).tokens() <= target_tokens {
            buf.push(part);
            buf_counts = buf_counts.add(part_counts);
        } else {
            out.push(buf.join(joiner));
            buf.clear();
            buf.push(part);
            buf_counts = part_counts;
        }
    }

    if !buf.is_empty() {
        out.push(buf.join(joiner));
    }
    out
}

fn hard_split_chars(text: &str, target_tokens: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut last_end = 0usize;
    let mut cur = CharCounts::default();

    for (idx, ch) in text.char_indices() {
        let end = idx + ch.len_utf8();
        let ch_counts = if ch.is_whitespace() {
            CharCounts::default()
        } else if is_cjk_char(ch) {
            CharCounts { cjk: 1, non_cjk: 0 }
        } else {
            CharCounts { cjk: 0, non_cjk: 1 }
        };
        let next_counts = cur.add(ch_counts);
        if next_counts.tokens() > target_tokens && last_end > start {
            out.push(text[start..last_end].to_string());
            start = last_end;
            cur = ch_counts;
        } else {
            cur = next_counts;
        }
        last_end = end;
    }

    if start < text.len() {
        out.push(text[start..].to_string());
    }
    out
}

fn pack_segments_into_chunks(
    material_id: &str,
    section_id: &str,
    section_page_start: i32,
    segments: &[TextSegment],
    target_tokens: usize,
    overlap_tokens: usize,
    chunks_out: &mut Vec<ChunkRow>,
) {
    if segments.is_empty() {
        return;
    }

    let mut queue: VecDeque<TextSegment> = segments.iter().cloned().collect();
    let mut carry: Vec<TextSegment> = Vec::new();

    while !queue.is_empty() {
        let mut current = std::mem::take(&mut carry);
        let mut cur_counts = current
            .iter()
            .fold(CharCounts::default(), |acc, s| acc.add(s.counts));
        let mut consumed_any = false;

        while let Some(next_seg) = queue.front() {
            if !current.is_empty() && cur_counts.add(next_seg.counts).tokens() > target_tokens {
                if !consumed_any {
                    let carry_tokens = cur_counts.tokens();
                    let remaining_budget = target_tokens.saturating_sub(carry_tokens);

                    if remaining_budget > 0 && !next_seg.is_atomic {
                        let pieces: Vec<String> = split_text_to_fit(&next_seg.text, remaining_budget)
                            .into_iter()
                            .map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty())
                            .collect();
                        if pieces.len() > 1
                            && cur_counts.add(CharCounts::from_str(&pieces[0])).tokens() <= target_tokens
                        {
                            let orig = queue.pop_front().unwrap();
                            for piece in pieces.into_iter().rev() {
                                let atomic = is_single_atomic_block(&piece);
                                queue.push_front(TextSegment::new(
                                    piece,
                                    orig.page,
                                    orig.bbox,
                                    atomic,
                                ));
                            }
                            continue;
                        }
                    }

                    // Fallback when even a minimal split piece cannot share a chunk with carry
                    current.clear();
                    cur_counts = CharCounts::default();
                    continue;
                }
                break;
            }

            let seg = queue.pop_front().unwrap();
            cur_counts = cur_counts.add(seg.counts);
            current.push(seg);
            consumed_any = true;
        }

        if current.is_empty() {
            break;
        }

        let chunk_text = current
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let chunk_tokens = cur_counts.tokens();
        let page_start = current
            .iter()
            .map(|s| s.page)
            .min()
            .unwrap_or(section_page_start);
        let page_end = current
            .iter()
            .map(|s| s.page)
            .max()
            .unwrap_or(page_start);
        let bboxes: Vec<BboxEntry> = current
            .iter()
            .filter_map(|s| {
                s.bbox.map(|bbox| BboxEntry {
                    page: s.page,
                    bbox,
                })
            })
            .collect();
        let bbox_json = if bboxes.is_empty() {
            None
        } else {
            serde_json::to_string(&bboxes).ok()
        };

        let ord = chunks_out.len() as i64;
        chunks_out.push(ChunkRow {
            id: Uuid::now_v7().to_string(),
            section_id: section_id.to_string(),
            material_id: material_id.to_string(),
            ord,
            text: chunk_text,
            page_start,
            page_end,
            bbox_json,
            token_count: chunk_tokens as i64,
        });

        if !queue.is_empty() && overlap_tokens > 0 {
            let max_carry = (target_tokens / 2).min(overlap_tokens);
            carry = build_overlap_segments(&current, max_carry);
        }
    }
}

fn build_overlap_segments(segments: &[TextSegment], max_tokens: usize) -> Vec<TextSegment> {
    if max_tokens == 0 || segments.is_empty() {
        return Vec::new();
    }

    let mut chosen = Vec::new();
    let mut acc_counts = CharCounts::default();

    for seg in segments.iter().rev() {
        if acc_counts.add(seg.counts).tokens() <= max_tokens {
            acc_counts = acc_counts.add(seg.counts);
            chosen.push(seg.clone());
        } else {
            if !seg.is_atomic {
                let remaining = max_tokens.saturating_sub(acc_counts.tokens());
                if remaining > 0 {
                    let tail = trailing_text_slice(&seg.text, remaining);
                    if !tail.is_empty() {
                        chosen.push(TextSegment::new(tail, seg.page, seg.bbox, false));
                    }
                }
            }
            break;
        }
    }

    chosen.reverse();
    chosen
}

fn trailing_text_slice(text: &str, max_tokens: usize) -> String {
    let mut start_byte = text.len();
    let mut cur = CharCounts::default();
    for (idx, ch) in text.char_indices().rev() {
        let ch_counts = if ch.is_whitespace() {
            CharCounts::default()
        } else if is_cjk_char(ch) {
            CharCounts { cjk: 1, non_cjk: 0 }
        } else {
            CharCounts { cjk: 0, non_cjk: 1 }
        };
        let next = cur.add(ch_counts);
        if next.tokens() > max_tokens {
            break;
        }
        cur = next;
        start_byte = idx;
    }
    let slice = text[start_byte..].trim();
    // Advance to the next whitespace boundary only when splitting an ASCII alphanumeric word
    // AND the remaining tail preserves >= 50% of both slice and target overlap tokens.
    let splits_ascii_word = start_byte > 0
        && text[..start_byte]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && text[start_byte..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
    if splits_ascii_word && let Some(ws) = slice.find(char::is_whitespace) {
        let after_ws = slice[ws..].trim();
        let slice_tokens = estimate_tokens(slice);
        let after_tokens = estimate_tokens(after_ws);
        if !after_ws.is_empty()
            && after_tokens * 2 >= slice_tokens.max(1)
            && after_tokens >= (max_tokens / 2).max(1)
        {
            return after_ws.to_string();
        }
    }
    slice.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::DocBlock;

    #[test]
    fn estimate_tokens_is_cjk_aware() {
        assert_eq!(estimate_tokens("   "), 0);
        let en = estimate_tokens("Linear algebra eigenvalues and eigenvectors");
        assert!((8..=15).contains(&en), "en tokens={en}");

        let zh = estimate_tokens("线性代数特征值与特征向量分解定理");
        assert!((15..=25).contains(&zh), "zh tokens={zh}");
    }

    #[test]
    fn chunking_stays_within_section_boundaries_and_preserves_pages_and_overlap() {
        let para_a = "Sentence one about linear algebra and matrix transformations. ".repeat(35);
        let para_b = "第二章关于概率论与贝叶斯定理的详细推导过程。".repeat(25);

        let doctree = DocTree {
            title: "Course Notes".to_string(),
            kind: "pdf".to_string(),
            lang: Some("zh".to_string()),
            page_count: 8,
            warnings: vec![],
            sections: vec![
                DocSection {
                    title: "Chapter 1: Matrices".to_string(),
                    level: 1,
                    page_start: 1,
                    page_end: 4,
                    children: vec![],
                    blocks: vec![
                        DocBlock {
                            block_type: "text".to_string(),
                            text: Some(para_a),
                            page: 2,
                            bbox: Some([1.0, 2.0, 3.0, 4.0]),
                            source: Some("native".to_string()),
                            image_path: None,
                            slide_image_path: None,
                        },
                        DocBlock {
                            block_type: "text".to_string(),
                            text: Some("Conclusion of chapter 1 on eigenvalues.".to_string()),
                            page: 4,
                            bbox: None,
                            source: Some("native".to_string()),
                            image_path: None,
                            slide_image_path: None,
                        },
                    ],
                },
                DocSection {
                    title: "Chapter 2: Probability".to_string(),
                    level: 1,
                    page_start: 5,
                    page_end: 8,
                    children: vec![],
                    blocks: vec![DocBlock {
                        block_type: "text".to_string(),
                        text: Some(para_b),
                        page: 6,
                        bbox: None,
                        source: Some("native".to_string()),
                        image_path: None,
                        slide_image_path: None,
                    }],
                },
            ],
        };

        let (sections, chunks) = chunk_doctree("mat-1", &doctree, 200, 30);
        assert_eq!(sections.len(), 2);
        assert!(chunks.len() >= 3);

        let sec1_id = &sections[0].id;
        let sec2_id = &sections[1].id;

        let sec1_chunks: Vec<_> = chunks.iter().filter(|c| &c.section_id == sec1_id).collect();
        let sec2_chunks: Vec<_> = chunks.iter().filter(|c| &c.section_id == sec2_id).collect();
        assert!(sec1_chunks.len() >= 2);
        assert!(!sec2_chunks.is_empty());

        for c in &sec1_chunks {
            assert!(c.page_start >= 2 && c.page_end <= 4);
            assert!(!c.text.contains("贝叶斯"));
        }
        for c in &sec2_chunks {
            assert_eq!(c.page_start, 6);
            assert!(!c.text.contains("eigenvalues"));
        }
        assert!(sec1_chunks[0].bbox_json.is_some());
    }

    #[test]
    fn utf8_multibyte_hard_split_never_panics() {
        let long_cjk = "矩阵".repeat(400);
        let doctree = DocTree {
            title: "CJK".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(long_cjk),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };

        let (_secs, chunks) = chunk_doctree("m-cjk", &doctree, 150, 20);
        assert!(chunks.len() >= 4);
        for c in chunks {
            assert!(c.token_count > 0);
            assert!(c.text.is_char_boundary(c.text.len()));
        }
    }

    fn shared_boundary_overlap(prev: &str, next: &str) -> String {
        let mut best = String::new();
        for (idx, _) in prev.char_indices() {
            let suffix = &prev[idx..];
            if next.starts_with(suffix) {
                best = suffix.to_string();
                break;
            }
        }
        best
    }

    #[test]
    fn hard_split_unicode_cjk_emoji_preserves_overlap_and_terminates() {
        let emojis = ['🧪', '📐', '🔬'];
        let mut giant = String::new();
        for i in 0..900u32 {
            let ch = char::from_u32(0x4E00 + i).unwrap();
            giant.push(ch);
            giant.push(emojis[(i as usize) % emojis.len()]);
        }

        let doctree = DocTree {
            title: "Giant".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(giant),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };

        let (_secs, chunks) = chunk_doctree("m-uniq", &doctree, 500, 75);
        assert!(chunks.len() >= 4, "chunks={}", chunks.len());
        for c in &chunks {
            assert!(c.token_count > 0 && c.token_count <= 500, "tok={}", c.token_count);
        }
        for pair in chunks.windows(2) {
            let ov = shared_boundary_overlap(&pair[0].text, &pair[1].text);
            let ov_tokens = estimate_tokens(&ov);
            assert!(ov_tokens >= 40, "expected >= 40 overlap tokens, got {ov_tokens}");
        }
    }

    #[test]
    fn consecutive_near_target_paragraphs_preserve_overlap() {
        let p1: String = (0..360u32).map(|i| char::from_u32(0x4E00 + i).unwrap()).collect();
        let p2: String = (360..720u32).map(|i| char::from_u32(0x4E00 + i).unwrap()).collect();
        assert!(estimate_tokens(&p1) > 425 && estimate_tokens(&p1) <= 500);
        assert!(estimate_tokens(&p2) > 425 && estimate_tokens(&p2) <= 500);

        let doctree = DocTree {
            title: "NearTarget".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(format!("{p1}\n\n{p2}")),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };

        let (_secs, chunks) = chunk_doctree("m-near", &doctree, 500, 75);
        assert!(chunks.len() >= 2);
        for c in &chunks {
            assert!(c.token_count > 0 && c.token_count <= 500, "tok={}", c.token_count);
        }
        for pair in chunks.windows(2) {
            let ov = shared_boundary_overlap(&pair[0].text, &pair[1].text);
            let ov_tokens = estimate_tokens(&ov);
            assert!(ov_tokens >= 40, "expected >= 40 overlap tokens, got {ov_tokens}");
        }

        // Also verify two separate near-target DocBlocks (exercising dynamic split in pack_segments_into_chunks)
        let two_blocks_tree = DocTree {
            title: "NearTargetBlocks".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![
                    DocBlock {
                        block_type: "text".to_string(),
                        text: Some(p1),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                    DocBlock {
                        block_type: "text".to_string(),
                        text: Some(p2),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                ],
            }],
        };
        let (_secs2, chunks2) = chunk_doctree("m-near-blocks", &two_blocks_tree, 500, 75);
        assert!(chunks2.len() >= 2);
        for c in &chunks2 {
            assert!(c.token_count > 0 && c.token_count <= 500, "tok={}", c.token_count);
        }
        for pair in chunks2.windows(2) {
            let ov = shared_boundary_overlap(&pair[0].text, &pair[1].text);
            let ov_tokens = estimate_tokens(&ov);
            assert!(ov_tokens >= 40, "expected >= 40 overlap tokens, got {ov_tokens}");
        }
    }

    #[test]
    fn tiny_target_tokens_with_multibyte_cjk_makes_strict_forward_progress() {
        let input = "矩阵特征值🚀";
        let doctree = DocTree {
            title: "Tiny".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(input.to_string()),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };

        for (target, overlap) in [(1, 0), (2, 1)] {
            let (_secs, chunks) = chunk_doctree("m-tiny", &doctree, target, overlap);
            assert!(!chunks.is_empty());
            let mut combined = String::new();
            for c in &chunks {
                assert!(!c.text.is_empty());
                combined.push_str(&c.text);
            }
            for ch in input.chars() {
                assert!(combined.contains(ch), "missing char {ch} for target={target}");
            }
        }
    }

    #[test]
    fn trailing_text_slice_preserves_overlap_on_cjk_and_long_prefix_short_suffix() {
        // CJK prefix followed by trailing short ASCII word (" x")
        let cjk_seg: String = (0..180u32)
            .map(|i| char::from_u32(0x4E00 + i).unwrap())
            .collect::<String>()
            + " x";
        let ov_cjk = trailing_text_slice(&cjk_seg, 40);
        let ov_cjk_tokens = estimate_tokens(&ov_cjk);
        assert!(
            ov_cjk_tokens >= 20,
            "CJK + trailing ' x' overlap collapsed: ov={ov_cjk:?}, tokens={ov_cjk_tokens}"
        );

        let doctree_cjk = DocTree {
            title: "CJK Trailing ASCII".to_string(),
            kind: "txt".to_string(),
            lang: Some("zh".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![
                    DocBlock {
                        block_type: "text".to_string(),
                        text: Some(cjk_seg),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                    DocBlock {
                        block_type: "text".to_string(),
                        text: Some("第二段补充内容用于触发下一块。".repeat(8)),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    },
                ],
            }],
        };
        let (_secs, chunks_cjk) = chunk_doctree("m-cjk-x", &doctree_cjk, 100, 40);
        assert!(chunks_cjk.len() >= 2);
        let actual_ov = shared_boundary_overlap(&chunks_cjk[0].text, &chunks_cjk[1].text);
        assert!(
            estimate_tokens(&actual_ov) >= 20,
            "expected >= 20 overlap tokens, got {} ({actual_ov:?})",
            estimate_tokens(&actual_ov)
        );

        // Long ASCII prefix token followed by short suffix (" y")
        let long_ascii_prefix = "a".repeat(220) + " y";
        let ov_long = trailing_text_slice(&long_ascii_prefix, 40);
        let ov_long_tokens = estimate_tokens(&ov_long);
        assert!(
            ov_long_tokens >= 20,
            "Long prefix + short suffix overlap collapsed: ov={ov_long:?}, tokens={ov_long_tokens}"
        );
    }

    #[test]
    fn preserves_display_math_code_fences_and_tables_as_atomic_blocks() {
        let math_block = "$$\n\\begin{aligned}\nA x &= \\lambda x \\\\\n\\det(A - \\lambda I) &= 0\n\\end{aligned}\n$$";
        let code_block = "```rust\nfn eigenvalue_step(x: f64) -> f64 {\n    x * 0.5 + 1.0\n}\n```";
        let table_block = "| Symbol | Meaning | Unit |\n| --- | --- | --- |\n| E | Energy | J |\n| p | Momentum | kg*m/s |";
        let prose_pad = "Introductory explanation of linear operators and spectral decomposition. ".repeat(6);
        let full_text = format!("{prose_pad}\n\n{math_block}\n\n{code_block}\n\n{table_block}\n\n{prose_pad}");

        let doctree = DocTree {
            title: "AtomicBlocks".to_string(),
            kind: "md".to_string(),
            lang: Some("en".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(full_text),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };

        let (_secs, chunks) = chunk_doctree("m-atomic", &doctree, 140, 35);
        assert!(chunks.len() >= 3);
        for c in &chunks {
            assert!(c.token_count > 0 && c.token_count <= 140, "tok={}", c.token_count);
        }
        assert!(
            chunks.iter().any(|c| c.text.contains(math_block)),
            "Expected display math block to remain atomic in one chunk"
        );
        assert!(
            chunks.iter().any(|c| c.text.contains(code_block)),
            "Expected fenced code block to remain atomic in one chunk"
        );
        assert!(
            chunks.iter().any(|c| c.text.contains(table_block)),
            "Expected Markdown table to remain atomic in one chunk"
        );

        // Verify overlap never splits inside $$...$$
        for c in &chunks {
            let dd_count = count_unescaped_double_dollars(&c.text);
            assert_eq!(dd_count % 2, 0, "Unbalanced $$ in chunk: {:?}", c.text);
        }
    }

    #[test]
    fn oversized_atomic_block_falls_back_within_target_tokens() {
        let huge_math = format!(
            "$$\n{}\n$$",
            (0..30)
                .map(|i| format!("x_{i} + y_{i} = z_{i} \\\\"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let doctree = DocTree {
            title: "HugeMath".to_string(),
            kind: "md".to_string(),
            lang: Some("en".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks: vec![DocBlock {
                    block_type: "text".to_string(),
                    text: Some(huge_math),
                    page: 1,
                    bbox: None,
                    source: None,
                    image_path: None,
                    slide_image_path: None,
                }],
            }],
        };
        let (_secs, chunks) = chunk_doctree("m-huge-math", &doctree, 80, 15);
        assert!(chunks.len() >= 2);
        for c in &chunks {
            assert!(c.token_count > 0 && c.token_count <= 80, "tok={}", c.token_count);
            assert!(
                c.text.trim_start().starts_with("$$") && c.text.trim_end().ends_with("$$"),
                "Expected balanced $$ delimiters on split math chunk: {:?}",
                c.text
            );
            assert_eq!(count_unescaped_double_dollars(&c.text) % 2, 0);
        }
    }

    #[test]
    fn oversized_code_fence_and_markdown_table_preserve_fences_and_headers() {
        let huge_code = format!(
            "```python\n{}\n```",
            (0..28)
                .map(|i| format!("    result_{i} = compute_step({i}, alpha=0.5)"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let huge_table = format!(
            "| Index | Variable | Formula |\n| --- | --- | --- |\n{}",
            (0..24)
                .map(|i| format!("| {i} | x_{i} | a_{i} + b_{i} = c_{i} |"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let doctree = DocTree {
            title: "HugeCodeAndTable".to_string(),
            kind: "md".to_string(),
            lang: Some("en".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![
                DocSection {
                    title: "CodeSec".to_string(),
                    level: 1,
                    page_start: 1,
                    page_end: 1,
                    children: vec![],
                    blocks: vec![DocBlock {
                        block_type: "text".to_string(),
                        text: Some(huge_code),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    }],
                },
                DocSection {
                    title: "TableSec".to_string(),
                    level: 1,
                    page_start: 1,
                    page_end: 1,
                    children: vec![],
                    blocks: vec![DocBlock {
                        block_type: "text".to_string(),
                        text: Some(huge_table),
                        page: 1,
                        bbox: None,
                        source: None,
                        image_path: None,
                        slide_image_path: None,
                    }],
                },
            ],
        };

        let (secs, chunks) = chunk_doctree("m-huge-ct", &doctree, 90, 15);
        let code_chunks: Vec<_> = chunks.iter().filter(|c| c.section_id == secs[0].id).collect();
        let table_chunks: Vec<_> = chunks.iter().filter(|c| c.section_id == secs[1].id).collect();
        assert!(code_chunks.len() >= 2);
        assert!(table_chunks.len() >= 2);

        for c in code_chunks {
            assert!(c.token_count > 0 && c.token_count <= 90, "tok={}", c.token_count);
            assert!(c.text.starts_with("```python\n"), "missing fence open: {:?}", c.text);
            assert!(c.text.ends_with("\n```"), "missing fence close: {:?}", c.text);
            assert!(c.text.contains("    result_"), "indentation lost: {:?}", c.text);
        }
        for c in table_chunks {
            assert!(c.token_count > 0 && c.token_count <= 90, "tok={}", c.token_count);
            let lines: Vec<&str> = c.text.lines().collect();
            assert!(lines.len() >= 3, "table chunk too short: {:?}", c.text);
            assert_eq!(lines[0], "| Index | Variable | Formula |");
            assert_eq!(lines[1], "| --- | --- | --- |");
        }
    }

    #[test]
    fn linear_time_packing_5000_segments_stress() {
        let blocks: Vec<DocBlock> = (0..5000)
            .map(|i| DocBlock {
                block_type: "text".to_string(),
                text: Some(format!("Segment {i} brief note.")),
                page: 1,
                bbox: None,
                source: None,
                image_path: None,
                slide_image_path: None,
            })
            .collect();
        let doctree = DocTree {
            title: "Stress".to_string(),
            kind: "txt".to_string(),
            lang: Some("en".to_string()),
            page_count: 1,
            warnings: vec![],
            sections: vec![DocSection {
                title: "S1".to_string(),
                level: 1,
                page_start: 1,
                page_end: 1,
                children: vec![],
                blocks,
            }],
        };

        let start = std::time::Instant::now();
        let (_secs, chunks) = chunk_doctree("m-stress", &doctree, 200, 30);
        assert!(!chunks.is_empty());
        assert!(start.elapsed().as_secs_f64() < 2.0, "took {:?}", start.elapsed());
    }
}
