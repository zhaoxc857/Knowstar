use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::Path;

use pulldown_cmark::{Event, Parser, Tag};
use rusqlite::Connection;
use tempfile::NamedTempFile;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{QuickNote, QuickNoteRef, QuickNoteRefKind, assets};
use crate::error::{AppError, AppResult};

pub(super) struct Export {
    note_id: String,
    revision: i64,
    markdown: String,
    images: BTreeSet<String>,
}

fn literal(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            result.push('\\');
        }
        result.push(if c.is_control() { ' ' } else { c });
    }
    result
}

fn caption(item: &QuickNoteRef) -> String {
    if item.kind == QuickNoteRefKind::Tutor {
        return "AI".to_string();
    }
    let title = literal(item.source_title_snapshot.as_deref().unwrap_or_default());
    let start = item.page_start.unwrap_or_default();
    match item.page_end {
        Some(end) if end > start => format!("{title} · {start}–{end}"),
        _ => format!("{title} · {start}"),
    }
}

/// Use Markdown source spans so prose, code, equations and task lists stay intact.
/// Only references stored on this note may contribute an asset to the archive.
pub(super) fn prepare(note: &QuickNote) -> Export {
    let refs: HashMap<_, _> = note.refs.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut images = BTreeSet::new();
    let mut markdown = format!("# {}\n\n", literal(&note.meta.title));
    let body = &note.body_markdown;
    let mut pos = 0;
    for (event, range) in Parser::new(body).into_offset_iter() {
        if range.start < pos {
            continue;
        }
        let replacement = match event {
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                if let Some(item) = dest_url
                    .strip_prefix("ks-note-ref:")
                    .and_then(|id| refs.get(id))
                {
                    let label = caption(item);
                    if item.kind == QuickNoteRefKind::Image {
                        images.insert(item.id.clone());
                        format!("![{label}](assets/{}.png)", item.id)
                    } else {
                        format!("「{label}」")
                    }
                } else {
                    // No external images, command links or user-provided file paths.
                    Parser::new(&body[range.clone()])
                        .filter_map(|e| match e {
                            Event::Text(text) | Event::Code(text) => Some(literal(&text)),
                            _ => None,
                        })
                        .collect::<String>()
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => html
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
            _ => continue,
        };
        markdown.push_str(&body[pos..range.start]);
        markdown.push_str(&replacement);
        pos = range.end;
    }
    markdown.push_str(&body[pos..]);
    Export {
        note_id: note.meta.id.clone(),
        revision: note.meta.revision,
        markdown,
        images,
    }
}

impl Export {
    pub(super) fn extension(&self) -> &'static str {
        if self.images.is_empty() { "md" } else { "zip" }
    }
    pub(super) fn write(&self, db: &Connection, root: &Path, path: &Path) -> AppResult<()> {
        let invalid =
            || AppError::invalid_input("Choose a matching output file outside the workspace");
        let parent = path.parent().ok_or_else(invalid)?.canonicalize()?;
        if !path.is_absolute()
            || parent.starts_with(root.canonicalize()?)
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(self.extension()))
            || fs::symlink_metadata(path).is_ok_and(|m| !m.is_file())
        {
            return Err(invalid());
        }
        let tx = db.unchecked_transaction()?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM learning_quick_note WHERE id=?1 AND revision=?2)",
            rusqlite::params![self.note_id, self.revision],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(AppError::new(
                "conflict",
                "Note changed while choosing the export destination",
            ));
        }
        // Never truncate an existing file if an asset is missing or the disk fills up.
        let mut file = NamedTempFile::new_in(&parent)?;
        if self.images.is_empty() {
            file.write_all(self.markdown.as_bytes())?;
        } else {
            let mut zip = ZipWriter::new(file.as_file_mut());
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            let zip_error = |e: zip::result::ZipError| AppError::export_failed(e.to_string());
            zip.start_file("note.md", options).map_err(zip_error)?;
            zip.write_all(self.markdown.as_bytes())?;
            for id in &self.images {
                let bytes = assets::read(&tx, root, &self.note_id, id)?;
                zip.start_file(format!("assets/{id}.png"), options)
                    .map_err(zip_error)?;
                zip.write_all(&bytes)?;
            }
            zip.finish().map_err(zip_error)?;
        }
        tx.commit()?;
        file.as_file().sync_all()?;
        file.persist(path)
            .map_err(|err| AppError::export_failed(err.to_string()))?;
        Ok(())
    }
}
