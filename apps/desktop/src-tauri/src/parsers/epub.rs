use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use quick_xml::Reader as XmlReader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::error::{AppError, AppResult};

use super::{
    ExtractedImageMeta, ImageExtractor, ParseProgressFn, RawParsedDocument, RichSection,
    decode_text_bytes, decode_xml_general_ref, fallback_title_for, make_image_block,
    make_leaf_section, make_text_block, read_zip_entry_bytes, resolve_zip_rel_path,
    rows_to_markdown_table,
};

const MAX_EPUB_TEXT_BYTES: usize = 32 * 1024 * 1024;
const MAX_EPUB_MEDIA_BYTES: usize = 32 * 1024 * 1024;

fn attr_local_val(e: &BytesStart<'_>, wanted_local: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        let key_q = attr.key.local_name();
        if key_q.as_ref().eq_ignore_ascii_case(wanted_local)
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            return Some(val.into_owned());
        }
    }
    None
}

fn find_opf_path(archive: &mut ZipArchive<File>) -> Option<String> {
    if let Some(container_bytes) =
        read_zip_entry_bytes(archive, "META-INF/container.xml", MAX_EPUB_TEXT_BYTES)
    {
        let xml = decode_text_bytes(&container_bytes);
        let mut reader = XmlReader::from_str(&xml);
        reader.config_mut().check_end_names = false;
        loop {
            match reader.read_event() {
                Ok(Event::Start(e) | Event::Empty(e)) => {
                    let q = e.local_name();
                    if q.as_ref().eq_ignore_ascii_case("rootfile")
                        && let Some(fp) = attr_local_val(&e, "full-path")
                    {
                        let cleaned = fp.trim().trim_start_matches('/').to_string();
                        if !cleaned.is_empty() {
                            return Some(cleaned);
                        }
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }

    for idx in 0..archive.len() {
        if let Ok(entry) = archive.by_index(idx)
            && let Ok(name_cow) = entry.name()
        {
            let name = name_cow.into_owned();
            if name.to_ascii_lowercase().ends_with(".opf") {
                return Some(name);
            }
        }
    }
    None
}

#[derive(Debug, Clone)]
struct ManifestEntry {
    zip_path: String,
    media_type: String,
    is_nav: bool,
}

fn is_xhtml_manifest_item(entry: &ManifestEntry) -> bool {
    let mt = entry.media_type.to_ascii_lowercase();
    let lower_path = entry.zip_path.to_ascii_lowercase();
    mt.contains("xhtml")
        || mt == "text/html"
        || mt == "text/x-oeb1-document"
        || lower_path.ends_with(".xhtml")
        || lower_path.ends_with(".html")
        || lower_path.ends_with(".htm")
}

fn parse_opf_package(
    opf_xml: &str,
    opf_dir: &str,
) -> (Option<String>, Vec<ManifestEntry>) {
    let mut reader = XmlReader::from_str(opf_xml);
    reader.config_mut().check_end_names = false;

    let mut dc_title: Option<String> = None;
    let mut in_dc_title = false;
    let mut title_buf = String::new();

    let mut manifest: HashMap<String, ManifestEntry> = HashMap::new();
    let mut manifest_order: Vec<String> = Vec::new();
    let mut spine_idrefs: Vec<String> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if local.eq_ignore_ascii_case("title") && dc_title.is_none() {
                    in_dc_title = true;
                    title_buf.clear();
                } else if local.eq_ignore_ascii_case("item") {
                    if let (Some(id), Some(href)) =
                        (attr_local_val(&e, "id"), attr_local_val(&e, "href"))
                        && let Some(zip_path) = resolve_zip_rel_path(opf_dir, &href)
                    {
                        let media_type = attr_local_val(&e, "media-type").unwrap_or_default();
                        let props = attr_local_val(&e, "properties").unwrap_or_default();
                        let is_nav = props
                            .split_whitespace()
                            .any(|p| p.eq_ignore_ascii_case("nav"));
                        manifest_order.push(id.clone());
                        manifest.insert(
                            id,
                            ManifestEntry {
                                zip_path,
                                media_type,
                                is_nav,
                            },
                        );
                    }
                } else if local.eq_ignore_ascii_case("itemref")
                    && let Some(idref) = attr_local_val(&e, "idref")
                {
                    spine_idrefs.push(idref);
                }
            }
            Ok(Event::Empty(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if local.eq_ignore_ascii_case("item") {
                    if let (Some(id), Some(href)) =
                        (attr_local_val(&e, "id"), attr_local_val(&e, "href"))
                        && let Some(zip_path) = resolve_zip_rel_path(opf_dir, &href)
                    {
                        let media_type = attr_local_val(&e, "media-type").unwrap_or_default();
                        let props = attr_local_val(&e, "properties").unwrap_or_default();
                        let is_nav = props
                            .split_whitespace()
                            .any(|p| p.eq_ignore_ascii_case("nav"));
                        manifest_order.push(id.clone());
                        manifest.insert(
                            id,
                            ManifestEntry {
                                zip_path,
                                media_type,
                                is_nav,
                            },
                        );
                    }
                } else if local.eq_ignore_ascii_case("itemref")
                    && let Some(idref) = attr_local_val(&e, "idref")
                {
                    spine_idrefs.push(idref);
                }
            }
            Ok(Event::Text(e)) if in_dc_title => {
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                title_buf.push_str(&txt);
            }
            Ok(Event::GeneralRef(e)) if in_dc_title => {
                title_buf.push_str(&decode_xml_general_ref(&e));
            }
            Ok(Event::End(e)) => {
                let q = e.local_name();
                if q.as_ref().eq_ignore_ascii_case("title") && in_dc_title {
                    in_dc_title = false;
                    let trimmed = title_buf.trim();
                    if !trimmed.is_empty() {
                        dc_title = Some(trimmed.to_string());
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let mut ordered_chapters: Vec<ManifestEntry> = Vec::new();
    for idref in &spine_idrefs {
        if let Some(entry) = manifest.get(idref)
            && is_xhtml_manifest_item(entry)
            && !entry.is_nav
        {
            ordered_chapters.push(entry.clone());
        }
    }

    // If spine was empty (and not deliberately empty-book with only nav/ncx), only fallback when spine had no entries
    // AND manifest contains real non-nav content XHTML chapters.
    if ordered_chapters.is_empty() && spine_idrefs.is_empty() {
        for id in &manifest_order {
            if let Some(entry) = manifest.get(id)
                && is_xhtml_manifest_item(entry)
                && !entry.is_nav
                && !entry.zip_path.to_ascii_lowercase().ends_with("nav.xhtml")
            {
                ordered_chapters.push(entry.clone());
            }
        }
    }

    (dc_title, ordered_chapters)
}

fn collapse_inline_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_epub_block_tag(lower_tag: &str) -> bool {
    matches!(
        lower_tag,
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "li" | "blockquote" | "pre"
    )
}

struct ParsedXhtmlChapter {
    heading: Option<String>,
    blocks: Vec<crate::sidecar::DocBlock>,
    image_hrefs: Vec<String>,
}

fn parse_xhtml_chapter(xhtml: &str, page_idx: i32) -> ParsedXhtmlChapter {
    let mut reader = XmlReader::from_str(xhtml);
    reader.config_mut().check_end_names = false;

    let mut skip_depth = 0usize; // <head>, <script>, <style>, <noscript>
    let mut first_heading: Option<String> = None;
    let mut in_h1_to_h3: Option<(String, String)> = None;

    let mut blocks: Vec<crate::sidecar::DocBlock> = Vec::new();
    let mut text_chunks: Vec<String> = Vec::new();
    let mut fallback_body_buf = String::new();
    let mut image_hrefs: Vec<String> = Vec::new();

    // Outermost block tracking (guarantees zero duplicate text for nested `<li><p>...` or `<blockquote><p>...`).
    let mut active_block: Option<(String, usize, String)> = None;

    // Table tracking
    let mut table_depth = 0usize;
    let mut table_rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut cur_cell = String::new();
    let mut in_cell = false;

    let push_with_space_boundary = |buf: &mut String| {
        if !buf.is_empty() && !buf.ends_with(char::is_whitespace) {
            buf.push(' ');
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let lower = q.as_ref().to_ascii_lowercase();

                if skip_depth > 0 {
                    if !matches!(lower.as_str(), "meta" | "link" | "base") {
                        skip_depth += 1;
                    }
                    continue;
                }
                if matches!(lower.as_str(), "head" | "script" | "style" | "noscript") {
                    skip_depth = 1;
                    continue;
                }

                if matches!(lower.as_str(), "img" | "image")
                    && let Some(src) = attr_local_val(&e, "src").or_else(|| attr_local_val(&e, "href"))
                    && !src.trim().is_empty()
                {
                    image_hrefs.push(src);
                    continue;
                }
                if matches!(lower.as_str(), "br" | "hr") {
                    if table_depth > 0 && in_cell {
                        push_with_space_boundary(&mut cur_cell);
                    } else if let Some((_, _, ref mut buf)) = active_block {
                        push_with_space_boundary(buf);
                    }
                    push_with_space_boundary(&mut fallback_body_buf);
                    continue;
                }

                if first_heading.is_none()
                    && in_h1_to_h3.is_none()
                    && matches!(lower.as_str(), "h1" | "h2" | "h3")
                {
                    in_h1_to_h3 = Some((lower.clone(), String::new()));
                }

                if lower == "table" {
                    if table_depth == 0 {
                        if let Some((_, _, buf)) = active_block.take() {
                            let cleaned = collapse_inline_ws(&buf);
                            if !cleaned.is_empty() {
                                text_chunks.push(cleaned);
                            }
                        }
                        if !text_chunks.is_empty() {
                            blocks.push(make_text_block(
                                "text",
                                page_idx,
                                text_chunks.join("\n\n"),
                            ));
                            text_chunks.clear();
                        }
                        table_rows.clear();
                        cur_row.clear();
                        cur_cell.clear();
                        in_cell = false;
                    }
                    table_depth += 1;
                    continue;
                }

                if table_depth > 0 {
                    if table_depth == 1 {
                        match lower.as_str() {
                            "tr" => cur_row.clear(),
                            "td" | "th" => {
                                in_cell = true;
                                cur_cell.clear();
                            }
                            _ if in_cell && is_epub_block_tag(&lower) => {
                                push_with_space_boundary(&mut cur_cell);
                            }
                            _ => {}
                        }
                    }
                    continue;
                }

                if is_epub_block_tag(&lower) {
                    if let Some((ref tag_name, ref mut same_depth, ref mut buf)) = active_block {
                        if tag_name == &lower {
                            *same_depth += 1;
                        }
                        push_with_space_boundary(buf);
                    } else {
                        active_block = Some((lower, 1, String::new()));
                    }
                    push_with_space_boundary(&mut fallback_body_buf);
                }
            }
            Ok(Event::Empty(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let q = e.local_name();
                let lower = q.as_ref().to_ascii_lowercase();
                if matches!(lower.as_str(), "img" | "image")
                    && let Some(src) = attr_local_val(&e, "src").or_else(|| attr_local_val(&e, "href"))
                    && !src.trim().is_empty()
                {
                    image_hrefs.push(src);
                } else if matches!(lower.as_str(), "br" | "hr") {
                    if table_depth > 0 && in_cell {
                        push_with_space_boundary(&mut cur_cell);
                    } else if let Some((_, _, ref mut buf)) = active_block {
                        push_with_space_boundary(buf);
                    }
                    push_with_space_boundary(&mut fallback_body_buf);
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                if let Some((_, ref mut hbuf)) = in_h1_to_h3 {
                    hbuf.push_str(&txt);
                }
                if table_depth > 0 {
                    if in_cell {
                        cur_cell.push_str(&txt);
                    }
                } else if let Some((_, _, ref mut buf)) = active_block {
                    buf.push_str(&txt);
                } else {
                    fallback_body_buf.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let resolved = decode_xml_general_ref(&e);
                if let Some((_, ref mut hbuf)) = in_h1_to_h3 {
                    hbuf.push_str(&resolved);
                }
                if table_depth > 0 {
                    if in_cell {
                        cur_cell.push_str(&resolved);
                    }
                } else if let Some((_, _, ref mut buf)) = active_block {
                    buf.push_str(&resolved);
                } else {
                    fallback_body_buf.push_str(&resolved);
                }
            }
            Ok(Event::CData(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let txt = e.as_ref();
                if table_depth > 0 {
                    if in_cell {
                        cur_cell.push_str(txt);
                    }
                } else if let Some((_, _, ref mut buf)) = active_block {
                    buf.push_str(txt);
                } else {
                    fallback_body_buf.push_str(txt);
                }
            }
            Ok(Event::End(e)) => {
                let q = e.local_name();
                let lower = q.as_ref().to_ascii_lowercase();

                if skip_depth > 0 {
                    if matches!(lower.as_str(), "head" | "script" | "style" | "noscript") {
                        skip_depth = 0;
                    } else {
                        skip_depth = skip_depth.saturating_sub(1);
                    }
                    continue;
                }

                if let Some((ref htag, ref hbuf)) = in_h1_to_h3
                    && htag == &lower
                {
                    let cleaned = collapse_inline_ws(hbuf);
                    if !cleaned.is_empty() {
                        first_heading = Some(cleaned);
                    }
                    in_h1_to_h3 = None;
                }

                if table_depth > 0 {
                    match lower.as_str() {
                        "td" | "th" if table_depth == 1 => {
                            in_cell = false;
                            cur_row.push(collapse_inline_ws(&cur_cell));
                            cur_cell.clear();
                        }
                        "tr" if table_depth == 1 => {
                            if !cur_row.is_empty() {
                                table_rows.push(std::mem::take(&mut cur_row));
                            }
                        }
                        "table" => {
                            table_depth -= 1;
                            if table_depth == 0 {
                                let md_tbl = rows_to_markdown_table(&table_rows);
                                table_rows.clear();
                                if !md_tbl.is_empty() {
                                    blocks.push(make_text_block("table", page_idx, md_tbl));
                                }
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if let Some((ref tag_name, ref mut same_depth, ref mut buf)) = active_block {
                    if tag_name == &lower {
                        *same_depth -= 1;
                        if *same_depth == 0 {
                            let finished = if tag_name == "pre" {
                                buf.trim().to_string()
                            } else {
                                collapse_inline_ws(buf)
                            };
                            active_block = None;
                            if !finished.is_empty() {
                                text_chunks.push(finished);
                            }
                        }
                    } else if is_epub_block_tag(&lower) {
                        push_with_space_boundary(buf);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if let Some((tag_name, _, buf)) = active_block.take() {
        let finished = if tag_name == "pre" {
            buf.trim().to_string()
        } else {
            collapse_inline_ws(&buf)
        };
        if !finished.is_empty() {
            text_chunks.push(finished);
        }
    }
    if !text_chunks.is_empty() {
        blocks.push(make_text_block(
            "text",
            page_idx,
            text_chunks.join("\n\n"),
        ));
    }
    if blocks.is_empty() {
        let fallback_clean = collapse_inline_ws(&fallback_body_buf);
        if !fallback_clean.is_empty() {
            blocks.push(make_text_block("text", page_idx, fallback_clean));
        }
    }

    ParsedXhtmlChapter {
        heading: first_heading,
        blocks,
        image_hrefs,
    }
}

pub(crate) fn parse_epub(
    path: &Path,
    images_out_dir: Option<&Path>,
    title_hint: Option<&str>,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let fallback_title = fallback_title_for(path, title_hint);
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| {
        AppError::parse_failed(format!(
            "Failed to open EPUB archive '{}': {e}",
            path.display()
        ))
    })?;

    let opf_path = find_opf_path(&mut archive).ok_or_else(|| {
        AppError::parse_failed(format!(
            "Invalid EPUB '{}': missing META-INF/container.xml and .opf package",
            path.display()
        ))
    })?;

    let opf_bytes = read_zip_entry_bytes(&mut archive, &opf_path, MAX_EPUB_TEXT_BYTES).ok_or_else(
        || {
            AppError::parse_failed(format!(
                "Invalid EPUB '{}': missing package file '{opf_path}'",
                path.display()
            ))
        },
    )?;
    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let (dc_title, chapters) = parse_opf_package(&decode_text_bytes(&opf_bytes), opf_dir);
    let doc_title = dc_title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| fallback_title.clone());

    let total = chapters.len().max(1) as u64;
    on_progress("parse", 0, total);

    let mut image_extractor = ImageExtractor::new(images_out_dir.map(PathBuf::from), "epub");
    let mut sections: Vec<RichSection> = Vec::new();

    for (idx, chapter) in chapters.iter().enumerate() {
        let page_idx = (idx + 1) as i32;
        if let Some(xhtml_bytes) =
            read_zip_entry_bytes(&mut archive, &chapter.zip_path, MAX_EPUB_TEXT_BYTES)
        {
            let xhtml_str = decode_text_bytes(&xhtml_bytes);
            let mut parsed = parse_xhtml_chapter(&xhtml_str, page_idx);
            let mut sec_images: Vec<ExtractedImageMeta> = Vec::new();

            if images_out_dir.is_some() && !parsed.image_hrefs.is_empty() {
                let chap_dir = chapter
                    .zip_path
                    .rsplit_once('/')
                    .map(|(d, _)| d)
                    .unwrap_or("");
                for href in &parsed.image_hrefs {
                    if let Some(img_zip_path) = resolve_zip_rel_path(chap_dir, href)
                        && let Some(raw_img) =
                            read_zip_entry_bytes(&mut archive, &img_zip_path, MAX_EPUB_MEDIA_BYTES)
                        && let Some((Some(meta), _)) =
                            image_extractor.save_image(&raw_img, page_idx)
                    {
                        parsed
                            .blocks
                            .push(make_image_block(page_idx, Some(meta.path.clone()), None));
                        sec_images.push(meta);
                    }
                }
            }

            if !parsed.blocks.is_empty() {
                let sec_title = parsed
                    .heading
                    .filter(|h| !h.trim().is_empty())
                    .unwrap_or_else(|| format!("Chapter {page_idx}"));
                sections.push(make_leaf_section(
                    sec_title,
                    1,
                    page_idx,
                    page_idx,
                    parsed.blocks,
                    sec_images,
                ));
            }
        }
        on_progress("parse", page_idx as u64, total);
    }

    if chapters.is_empty() {
        on_progress("parse", 1, 1);
    }

    if sections.is_empty() {
        sections.push(make_leaf_section(
            doc_title.clone(),
            1,
            1,
            1,
            Vec::new(),
            Vec::new(),
        ));
    }

    let page_count = sections.len().max(1) as i32;
    Ok(RawParsedDocument {
        title: doc_title,
        kind: "epub".to_string(),
        page_count,
        sections,
        slides: Vec::new(),
        warnings: Vec::new(),
    })
}
