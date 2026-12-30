//! Byte ranges are derived from the stored Markdown. Clients receive opaque
//! IDs and exact text, never a cursor position to apply to a newer revision.
use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use pulldown_cmark::{Event, Options, Parser, Tag};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{AppError, AppResult, QuickNote, conflict, digest, invalid};

const MAX_BLOCK_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 256 * 1024;
const MAX_BLOCKS: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Patch {
    id: String,
    before: String,
    after: String,
}

#[derive(Serialize)]
pub(super) struct Block<'a> {
    id: String,
    before: &'a str,
    #[serde(skip)]
    start: usize,
}

// In addition to the editor's Markdown syntax, maintain TeX delimiters
// commonly pasted from course notes and the editor's compact link aliases.
static PROTECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?is)\\\[.*?\\\]|\\\(.*?\\\)|\$\$.*?\$\$|\$(?:\\.|[^\\$\r\n])+\$",
        r"|ks-note-ref:[a-z0-9-]*|〔[^〔〕\n]{1,100}·[0-9]+〕",
    ))
    .unwrap()
});
static ENVIRONMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(begin|end)\{([a-zA-Z0-9*]+)\}").unwrap());
static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?im)^\s{0,3}\[[^\]\r\n]+\]:|(?:javascript|vbscript|data|file|https?|shell|tauri|asset)\s*:",
        r"|\\(?:href|url|includegraphics|html[a-z]+)\b",
    )).unwrap()
});

// A cases/matrix environment may be nested inside an align block. A simple
// match up to the first end marker would leave the rest of that formula editable.
fn environments(text: &str) -> Option<Vec<Range<usize>>> {
    let mut stack = Vec::new();
    let mut ranges = Vec::new();
    for cap in ENVIRONMENT.captures_iter(text) {
        let marker = cap.get(0)?;
        let name = cap.get(2)?.as_str();
        if &cap[1] == "begin" {
            stack.push((name, marker.start()));
        } else {
            let (opening, start) = stack.pop()?;
            if opening != name {
                return None;
            }
            if stack.is_empty() {
                ranges.push(start..marker.end());
            }
        }
    }
    stack.is_empty().then_some(ranges)
}

fn protected(text: &str) -> Vec<Range<usize>> {
    let mut ranges = PROTECTED
        .find_iter(text)
        .map(|m| m.range())
        .collect::<Vec<_>>();
    match environments(text) {
        Some(tex) => ranges.extend(tex),
        None => ranges.push(0..text.len()),
    }
    for (event, range) in Parser::new_ext(text, Options::ENABLE_MATH).into_offset_iter() {
        if matches!(
            event,
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_) | Tag::HtmlBlock)
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::Code(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_)
        ) {
            ranges.push(range);
        }
    }
    ranges.sort_unstable_by_key(|r| (r.start, r.end));
    ranges
}

fn tokens(text: &str) -> Vec<&str> {
    protected(text).into_iter().map(|r| &text[r]).collect()
}

fn check_text(text: &str) -> AppResult<()> {
    if text.len() > MAX_BLOCK_BYTES
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
        || UNSAFE.is_match(text)
        || environments(text).is_none()
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn validate_new(text: &str) -> AppResult<()> {
    check_text(text)?;
    if text.to_ascii_lowercase().contains("ks-note-ref:")
        || text.contains('〔')
        || Parser::new_ext(text, Options::ENABLE_MATH).any(|event| {
            matches!(
                event,
                Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::HtmlBlock)
                    | Event::Html(_)
                    | Event::InlineHtml(_)
            )
        })
    {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn list(note: &QuickNote) -> AppResult<Vec<Block<'_>>> {
    let body = &note.body_markdown;
    if body.len() > MAX_BODY_BYTES {
        return Err(AppError::invalid_input(
            "This note exceeds the workspace editor limit",
        ));
    }
    // Never offer a fragment of a multi-line formula, code block or image.
    let ranges = protected(body);
    let mut result = Vec::new();
    let mut offset = 0;
    let mut index = 0;
    for line in body.split_inclusive('\n') {
        let before = line.trim_end_matches(['\n', '\r']);
        let start = offset;
        let end = start + before.len();
        offset += line.len();
        while index < ranges.len() && ranges[index].end <= start {
            index += 1;
        }
        if before.trim().is_empty()
            || before.len() > MAX_BLOCK_BYTES
            || ranges[index..]
                .iter()
                .take_while(|r| r.start < end)
                .any(|r| r.start < start || r.end > end || (r.start == start && r.end == end))
        {
            continue;
        }
        let id = digest(&(&note.meta.id, note.meta.revision, start, end, before))?;
        result.push(Block { id, before, start });
        if result.len() == MAX_BLOCKS {
            break;
        }
    }
    Ok(result)
}

pub(super) fn rewrite(note: &QuickNote, patches: Vec<Patch>) -> AppResult<(Value, String)> {
    if patches.is_empty() || patches.len() > 32 {
        return Err(invalid());
    }
    let mut edits = HashMap::new();
    for patch in patches {
        check_text(&patch.after)?;
        if patch.before == patch.after || edits.insert(patch.id.clone(), patch).is_some() {
            return Err(invalid());
        }
    }
    let mut changes = Vec::new();
    let mut body = String::with_capacity(note.body_markdown.len());
    let mut cursor = 0;
    for block in list(note)? {
        let Some(edit) = edits.remove(&block.id) else {
            continue;
        };
        if block.before != edit.before {
            return Err(conflict());
        }
        if tokens(block.before) != tokens(&edit.after) {
            return Err(AppError::invalid_input(
                "Preserve source links, images, formulas and code",
            ));
        }
        body.push_str(&note.body_markdown[cursor..block.start]);
        body.push_str(&edit.after);
        cursor = block.start + block.before.len();
        changes.push(json!({"id":block.id,"type":"note","before":block.before,"after":edit.after}));
    }
    if !edits.is_empty() {
        return Err(conflict());
    }
    body.push_str(&note.body_markdown[cursor..]);
    // Reparse as one document too. A fence, link definition or delimiter
    // inserted in one block must not change how another block is interpreted.
    if body.len() > MAX_BODY_BYTES || tokens(&note.body_markdown) != tokens(&body) {
        return Err(invalid());
    }
    Ok((Value::Array(changes), body))
}
