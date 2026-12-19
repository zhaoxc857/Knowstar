use std::ops::Range;
use std::path::Path;

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::error::AppResult;

use super::{
    FlatSectionItem, ParseProgressFn, RawParsedDocument, build_nested_sections, decode_text_bytes,
    fallback_title_for, make_text_block, rows_to_markdown_table,
};

const CHARS_PER_VIRTUAL_PAGE: usize = 2000;

fn page_for_char_offset(chars_seen: usize) -> i32 {
    ((chars_seen / CHARS_PER_VIRTUAL_PAGE) + 1).max(1) as i32
}

fn heading_level_num(lvl: HeadingLevel) -> i32 {
    match lvl {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Strips optional YAML frontmatter (`---\n...\n---`), returning `(extracted_title, body_slice)`.
fn strip_yaml_frontmatter(content: &str) -> (Option<String>, &str) {
    let Some(after_open) = content.strip_prefix("---\n") else {
        return (None, content);
    };

    let mut offset = 0usize;
    let mut end_slice: Option<(usize, usize)> = None;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');
        if trimmed == "---" || trimmed == "..." {
            end_slice = Some((offset, offset + line.len()));
            break;
        }
        offset += line.len();
    }

    let Some((yaml_len, body_rel_start)) = end_slice else {
        return (None, content);
    };

    let yaml_block = &after_open[..yaml_len];
    let body = &after_open[body_rel_start..];

    let mut extracted_title = None;
    if let Ok(serde_json::Value::Object(map)) =
        serde_yaml_ng::from_str::<serde_json::Value>(yaml_block)
        && let Some(t) = map.get("title").and_then(|v| v.as_str())
    {
        let t_trimmed = t.trim();
        if !t_trimmed.is_empty() {
            extracted_title = Some(t_trimmed.to_string());
        }
    }

    (extracted_title, body)
}

pub(crate) fn parse_md(
    path: &Path,
    title_hint: Option<&str>,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let fallback_title = fallback_title_for(path, title_hint);
    let raw = std::fs::read(path)?;
    let decoded = decode_text_bytes(&raw);
    on_progress("parse", 0, 1);

    let (frontmatter_title, body) = strip_yaml_frontmatter(&decoded);
    let initial_title = frontmatter_title
        .clone()
        .unwrap_or_else(|| fallback_title.clone());

    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let iter = Parser::new_ext(body, opts).into_offset_iter();

    let mut flat_items: Vec<FlatSectionItem> = Vec::new();
    let mut cur_level = 1i32;
    let mut cur_title = initial_title.clone();
    let mut cur_page_start = 1i32;
    let mut cur_blocks = Vec::new();
    let mut has_active_section = false;
    let mut chars_seen = 0usize;

    // Top-level state machines ensuring nested lists/blockquotes emit exactly 1 block at depth == 1.
    let mut in_heading: Option<(i32, String)> = None;
    let mut in_table = false;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_cell = false;

    let mut container_depth = 0usize;
    let mut top_container_range: Option<Range<usize>> = None;

    for (ev, range) in iter {
        if let Some((lvl, ref mut h_txt)) = in_heading {
            match ev {
                Event::End(TagEnd::Heading(_)) => {
                    let heading_clean = h_txt.trim().to_string();
                    in_heading = None;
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
                    cur_title = if heading_clean.is_empty() {
                        fallback_title.clone()
                    } else {
                        heading_clean
                    };
                    cur_page_start = page_for_char_offset(chars_seen);
                    has_active_section = true;
                    chars_seen += cur_title.chars().count();
                }
                Event::Text(t) | Event::Code(t) => h_txt.push_str(&t),
                Event::SoftBreak | Event::HardBreak => h_txt.push(' '),
                _ => {}
            }
            continue;
        }

        if in_table {
            match ev {
                Event::Start(Tag::TableHead | Tag::TableRow) => {
                    cur_row.clear();
                }
                Event::Start(Tag::TableCell) => {
                    cur_cell.clear();
                    in_cell = true;
                }
                Event::End(TagEnd::TableCell) => {
                    in_cell = false;
                    cur_row.push(cur_cell.trim().to_string());
                    cur_cell.clear();
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                    if !cur_row.is_empty() {
                        table_rows.push(std::mem::take(&mut cur_row));
                    }
                }
                Event::End(TagEnd::Table) => {
                    in_table = false;
                    let md_tbl = rows_to_markdown_table(&table_rows);
                    table_rows.clear();
                    if !md_tbl.is_empty() {
                        let pg = page_for_char_offset(chars_seen);
                        chars_seen += md_tbl.chars().count();
                        cur_blocks.push(make_text_block("table", pg, md_tbl));
                        has_active_section = true;
                    }
                }
                Event::Text(t) if in_cell => cur_cell.push_str(&t),
                Event::Code(c) if in_cell => {
                    cur_cell.push('`');
                    cur_cell.push_str(&c);
                    cur_cell.push('`');
                }
                Event::SoftBreak | Event::HardBreak if in_cell => cur_cell.push(' '),
                _ => {}
            }
            continue;
        }

        if container_depth > 0 {
            match ev {
                Event::Start(_) => container_depth += 1,
                Event::End(_) => {
                    container_depth -= 1;
                    if container_depth == 0
                        && let Some(r) = top_container_range.take()
                        && let Some(slice) = body.get(r.start..r.end)
                    {
                        let trimmed = slice.trim();
                        if !trimmed.is_empty() {
                            let pg = page_for_char_offset(chars_seen);
                            chars_seen += trimmed.chars().count();
                            cur_blocks.push(make_text_block("text", pg, trimmed.to_string()));
                            has_active_section = true;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }

        // Top-level (`container_depth == 0`)
        match ev {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = Some((heading_level_num(level), String::new()));
            }
            Event::Start(Tag::Table(_)) => {
                in_table = true;
                table_rows.clear();
                cur_row.clear();
                cur_cell.clear();
                in_cell = false;
            }
            Event::Start(
                Tag::Paragraph
                | Tag::BlockQuote(_)
                | Tag::List(_)
                | Tag::CodeBlock(_)
                | Tag::DefinitionList
                | Tag::FootnoteDefinition(_),
            ) => {
                container_depth = 1;
                top_container_range = Some(range);
            }
            _ => {}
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

    let sections = build_nested_sections(flat_items, &initial_title);
    let doc_title = frontmatter_title.unwrap_or_else(|| {
        sections
            .first()
            .map(|s| s.title.clone())
            .unwrap_or(fallback_title)
    });

    on_progress("parse", 1, 1);
    Ok(RawParsedDocument {
        title: doc_title,
        kind: "md".to_string(),
        page_count: end_pg.max(1),
        sections,
        slides: Vec::new(),
        warnings: Vec::new(),
    })
}
