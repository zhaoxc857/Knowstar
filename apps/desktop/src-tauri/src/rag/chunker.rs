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

#[derive(Debug, Clone)]
struct TextSegment {
    text: String,
    page: i32,
    bbox: Option<[f64; 4]>,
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
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0;
    }

    let mut cjk_chars = 0usize;
    let mut non_cjk_chars = 0usize;

    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if is_cjk_char(ch) {
            cjk_chars += 1;
        } else {
            non_cjk_chars += 1;
        }
    }

    let est = (cjk_chars * 5).div_ceil(4) + non_cjk_chars.div_ceil(4);
    est.max(1)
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
        split_segment_if_oversized(
            TextSegment {
                text: trimmed.to_string(),
                page,
                bbox: block.bbox,
            },
            target_tokens,
            overlap_tokens,
            &mut segments,
        );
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

fn split_segment_if_oversized(
    seg: TextSegment,
    target_tokens: usize,
    overlap_tokens: usize,
    out: &mut Vec<TextSegment>,
) {
    if estimate_tokens(&seg.text) <= target_tokens {
        out.push(seg);
        return;
    }

    let segment_budget = target_tokens.saturating_sub(overlap_tokens).max(1);
    let pieces = split_text_to_fit(&seg.text, segment_budget);
    for piece in pieces {
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            out.push(TextSegment {
                text: trimmed.to_string(),
                page: seg.page,
                bbox: seg.bbox,
            });
        }
    }
}

fn split_text_to_fit(text: &str, target_tokens: usize) -> Vec<String> {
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
    let mut buf = String::new();

    for part in parts {
        if estimate_tokens(&part) > target_tokens {
            if !buf.is_empty() {
                out.push(std::mem::take(&mut buf));
            }
            out.extend(split_text_to_fit(&part, target_tokens));
            continue;
        }

        let candidate = if buf.is_empty() {
            part.clone()
        } else {
            format!("{buf}{joiner}{part}")
        };
        if estimate_tokens(&candidate) <= target_tokens {
            buf = candidate;
        } else {
            if !buf.is_empty() {
                out.push(buf);
            }
            buf = part;
        }
    }

    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

fn hard_split_chars(text: &str, target_tokens: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut last_end = 0usize;

    for (idx, ch) in text.char_indices() {
        let end = idx + ch.len_utf8();
        let slice = &text[start..end];
        if estimate_tokens(slice) > target_tokens && last_end > start {
            out.push(text[start..last_end].to_string());
            start = last_end;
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
        let mut consumed_any = false;

        while let Some(next_seg) = queue.front() {
            let next_text = if current.is_empty() {
                next_seg.text.clone()
            } else {
                let mut combined = current
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                combined.push_str("\n\n");
                combined.push_str(&next_seg.text);
                combined
            };

            if !current.is_empty() && estimate_tokens(&next_text) > target_tokens {
                if !consumed_any {
                    let carry_text = current
                        .iter()
                        .map(|s| s.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let carry_tokens = estimate_tokens(&carry_text);
                    let remaining_budget = target_tokens.saturating_sub(carry_tokens);

                    if remaining_budget > 0 {
                        let pieces: Vec<String> = split_text_to_fit(&next_seg.text, remaining_budget)
                            .into_iter()
                            .map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty())
                            .collect();
                        if pieces.len() > 1
                            && estimate_tokens(&format!("{carry_text}\n\n{}", pieces[0]))
                                <= target_tokens
                        {
                            let orig = queue.pop_front().unwrap();
                            for piece in pieces.into_iter().rev() {
                                queue.push_front(TextSegment {
                                    text: piece,
                                    page: orig.page,
                                    bbox: orig.bbox,
                                });
                            }
                            continue;
                        }
                    }

                    // Fallback when even a minimal split piece cannot share a chunk with carry
                    current.clear();
                    continue;
                }
                break;
            }

            let seg = queue.pop_front().unwrap();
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
        let chunk_tokens = estimate_tokens(&chunk_text);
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
    let mut acc_tokens = 0usize;

    for seg in segments.iter().rev() {
        let seg_tokens = estimate_tokens(&seg.text);
        if acc_tokens + seg_tokens <= max_tokens {
            chosen.push(seg.clone());
            acc_tokens += seg_tokens;
        } else {
            let remaining = max_tokens.saturating_sub(acc_tokens);
            if remaining > 0 {
                let tail = trailing_text_slice(&seg.text, remaining);
                if !tail.is_empty() {
                    chosen.push(TextSegment {
                        text: tail,
                        page: seg.page,
                        bbox: seg.bbox,
                    });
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
    for (idx, _) in text.char_indices().rev() {
        let candidate = text[idx..].trim();
        if estimate_tokens(candidate) > max_tokens {
            break;
        }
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
}
