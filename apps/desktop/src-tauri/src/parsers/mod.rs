//! Neutral pure-Rust non-PDF document parsers (`txt`, `md`, `docx`, `pptx`, `epub`, legacy `doc`/`ppt`)
//! and EXIF-aware Vision image preparation (`prepare_vision_image`).

pub mod docx;
pub mod epub;
pub mod image_prep;
pub mod legacy;
pub mod md;
pub mod pptx;
pub(crate) mod source_manifest;
pub mod txt;

use std::collections::HashSet;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, ImageReader};
use quick_xml::Reader as XmlReader;
use quick_xml::events::{BytesRef, Event};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::error::{AppError, AppResult};
use crate::sidecar::{DocBlock, DocSection, DocTree, ParseParams};

pub use image_prep::{PreparedVisionImage, clear_vision_image_cache, prepare_vision_image};
#[allow(dead_code)]
pub use legacy::find_soffice;

pub(crate) type ParseProgressFn<'a> = &'a mut dyn FnMut(&str, u64, u64);

const MAX_EXTRACTED_IMAGE_RAW_BYTES: usize = 32 * 1024 * 1024;
const MAX_EXTRACTED_IMAGE_PIXELS: u64 = 36_000_000;
const MIN_EXTRACTED_IMAGE_DIM: u32 = 32;
const MAX_EXTRACTED_IMAGE_DIM: u32 = 2048;

#[derive(Debug, Clone)]
pub struct NonPdfParseOptions {
    pub path: PathBuf,
    pub kind: Option<String>,
    pub render_slides: bool,
    pub slides_out_dir: Option<PathBuf>,
    pub images_out_dir: Option<PathBuf>,
    pub title_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedImageMeta {
    pub path: String,
    pub page: i32,
    pub bbox: Option<[f64; 4]>,
    pub caption: Option<String>,
    pub ext: String,
    pub index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlideMeta {
    pub page: i32,
    pub image_path: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichSection {
    pub title: String,
    pub level: i32,
    pub page_start: i32,
    pub page_end: i32,
    pub blocks: Vec<DocBlock>,
    pub images: Vec<ExtractedImageMeta>,
    pub children: Vec<RichSection>,
}

impl RichSection {
    fn to_doc_section(&self) -> DocSection {
        DocSection {
            title: self.title.clone(),
            level: self.level,
            page_start: self.page_start,
            page_end: self.page_end,
            blocks: self.blocks.clone(),
            children: self.children.iter().map(Self::to_doc_section).collect(),
        }
    }
}

pub(crate) struct FlatSectionItem {
    pub level: i32,
    pub title: String,
    pub page_start: i32,
    pub page_end: i32,
    pub blocks: Vec<DocBlock>,
    pub images: Vec<ExtractedImageMeta>,
}

pub(crate) struct RawParsedDocument {
    pub title: String,
    pub kind: String,
    pub page_count: i32,
    pub sections: Vec<RichSection>,
    pub slides: Vec<SlideMeta>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct NonPdfParseOutput {
    pub doctree: DocTree,
    pub doctree_json: serde_json::Value,
    pub warnings: Vec<String>,
}

/// Detects primary document language (`"zh"` | `"en"` | `"mixed"`).
pub fn detect_lang(text: &str) -> String {
    let mut cjk = 0usize;
    let mut latin = 0usize;
    for ch in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
            cjk += 1;
        } else if ch.is_ascii_alphabetic() {
            latin += 1;
        }
    }
    let total = cjk + latin;
    if total == 0 {
        return "en".to_string();
    }
    let cjk_ratio = cjk as f64 / total as f64;
    let latin_ratio = latin as f64 / total as f64;
    if cjk_ratio >= 0.25 && latin_ratio >= 0.25 {
        "mixed".to_string()
    } else if (cjk >= 10 && cjk_ratio >= 0.15) || cjk > latin {
        "zh".to_string()
    } else {
        "en".to_string()
    }
}

pub(crate) fn fallback_title_for(path: &Path, title_hint: Option<&str>) -> String {
    if let Some(hint) = title_hint.map(str::trim).filter(|s| !s.is_empty()) {
        return hint.to_string();
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled")
        .to_string()
}

pub(crate) fn make_text_block(block_type: &str, page: i32, text: String) -> DocBlock {
    DocBlock {
        block_type: block_type.to_string(),
        text: Some(text),
        page: page.max(1),
        bbox: None,
        source: Some("native".to_string()),
        image_path: None,
        slide_image_path: None,
    }
}

pub(crate) fn make_image_block(
    page: i32,
    image_path: Option<String>,
    slide_image_path: Option<String>,
) -> DocBlock {
    DocBlock {
        block_type: "image".to_string(),
        text: None,
        page: page.max(1),
        bbox: None,
        source: Some("native".to_string()),
        image_path,
        slide_image_path,
    }
}

pub(crate) fn make_leaf_section(
    title: String,
    level: i32,
    page_start: i32,
    page_end: i32,
    blocks: Vec<DocBlock>,
    images: Vec<ExtractedImageMeta>,
) -> RichSection {
    let ps = page_start.max(1);
    let pe = page_end.max(ps);
    RichSection {
        title,
        level: level.max(1),
        page_start: ps,
        page_end: pe,
        blocks,
        images,
        children: Vec::new(),
    }
}

fn finalize_section_pages(sec: &mut RichSection) {
    let mut min_p = sec.page_start.max(1);
    let mut max_p = sec.page_end.max(min_p);
    for blk in &sec.blocks {
        if blk.page >= 1 {
            min_p = min_p.min(blk.page);
            max_p = max_p.max(blk.page);
        }
    }
    for img in &sec.images {
        if img.page >= 1 {
            min_p = min_p.min(img.page);
            max_p = max_p.max(img.page);
        }
    }
    for child in &mut sec.children {
        finalize_section_pages(child);
        min_p = min_p.min(child.page_start);
        max_p = max_p.max(child.page_end);
    }
    sec.page_start = min_p;
    sec.page_end = max_p.max(min_p);
}

pub(crate) fn build_nested_sections(
    flat_items: Vec<FlatSectionItem>,
    fallback_title: &str,
) -> Vec<RichSection> {
    if flat_items.is_empty() {
        return vec![make_leaf_section(
            fallback_title.to_string(),
            1,
            1,
            1,
            Vec::new(),
            Vec::new(),
        )];
    }

    let mut stack: Vec<RichSection> = Vec::new();
    let mut roots: Vec<RichSection> = Vec::new();

    let collapse_top_into_parent = |stack: &mut Vec<RichSection>, roots: &mut Vec<RichSection>| {
        if let Some(mut finished) = stack.pop() {
            finalize_section_pages(&mut finished);
            if let Some(parent) = stack.last_mut() {
                parent.page_end = parent.page_end.max(finished.page_end);
                parent.children.push(finished);
            } else {
                roots.push(finished);
            }
        }
    };

    for item in flat_items {
        let lvl = item.level.max(1);
        while stack.last().is_some_and(|top| top.level >= lvl) {
            collapse_top_into_parent(&mut stack, &mut roots);
        }
        let ps = item.page_start.max(1);
        let pe = item.page_end.max(ps);
        stack.push(RichSection {
            title: item.title,
            level: lvl,
            page_start: ps,
            page_end: pe,
            blocks: item.blocks,
            images: item.images,
            children: Vec::new(),
        });
    }

    while !stack.is_empty() {
        collapse_top_into_parent(&mut stack, &mut roots);
    }

    for root in &mut roots {
        finalize_section_pages(root);
    }
    roots
}

pub(crate) fn rows_to_markdown_table(rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if col_count == 0 {
        return String::new();
    }
    let sanitize_cell = |cell: &str| -> String {
        cell.replace('|', "\\|")
            .replace(['\r', '\n'], " ")
            .trim()
            .to_string()
    };

    let format_row = |row: &[String]| -> String {
        let mut cells = Vec::with_capacity(col_count);
        for c_idx in 0..col_count {
            let val = row.get(c_idx).map_or(String::new(), |s| sanitize_cell(s));
            cells.push(val);
        }
        format!("| {} |", cells.join(" | "))
    };

    let mut lines = Vec::with_capacity(rows.len() + 1);
    lines.push(format_row(&rows[0]));
    lines.push(format!("| {} |", vec!["---"; col_count].join(" | ")));
    for row in &rows[1..] {
        lines.push(format_row(row));
    }
    lines.join("\n")
}

fn is_disallowed_text_control_char(ch: char) -> bool {
    let cp = ch as u32;
    ch == '\u{FFFD}'
        || cp <= 0x08
        || cp == 0x0B
        || cp == 0x0C
        || (0x0E..=0x1F).contains(&cp)
        || (0x7F..=0x9F).contains(&cp)
        || (0x200B..=0x200F).contains(&cp)
        || (0x202A..=0x202E).contains(&cp)
        || (0x2060..=0x206F).contains(&cp)
}

/// Decodes arbitrary text file bytes cleanly:
/// UTF-16LE/BE BOM -> UTF-8 (stripping `\u{feff}`) -> strict GB18030 -> ISO-8859-1 fallback,
/// stripping NUL/control characters and normalizing `\r\n`/`\r` to `\n`.
pub(crate) fn decode_text_bytes(raw: &[u8]) -> String {
    let decoded_raw: String = if raw.starts_with(&[0xFF, 0xFE]) {
        let (cow, had_err) = encoding_rs::UTF_16LE.decode_without_bom_handling(&raw[2..]);
        if !had_err {
            cow.into_owned()
        } else {
            String::from_utf8_lossy(raw).into_owned()
        }
    } else if raw.starts_with(&[0xFE, 0xFF]) {
        let (cow, had_err) = encoding_rs::UTF_16BE.decode_without_bom_handling(&raw[2..]);
        if !had_err {
            cow.into_owned()
        } else {
            String::from_utf8_lossy(raw).into_owned()
        }
    } else if let Ok(utf8) = std::str::from_utf8(raw) {
        utf8.strip_prefix('\u{FEFF}').unwrap_or(utf8).to_string()
    } else if let Some(gb) =
        encoding_rs::GB18030.decode_without_bom_handling_and_without_replacement(raw)
    {
        gb.into_owned()
    } else {
        raw.iter().map(|&b| b as char).collect()
    };

    let stripped_bom = decoded_raw
        .strip_prefix('\u{FEFF}')
        .unwrap_or(&decoded_raw);
    let mut cleaned = String::with_capacity(stripped_bom.len());
    let mut chars = stripped_bom.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            cleaned.push('\n');
        } else if !is_disallowed_text_control_char(ch) {
            cleaned.push(ch);
        }
    }
    cleaned
}

pub(crate) fn decode_xml_general_ref(e: &BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = e.resolve_char_ref() {
        return ch.to_string();
    }
    match e.as_ref() {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => " ".to_string(),
        "mdash" => "—".to_string(),
        "ndash" => "–".to_string(),
        "hellip" => "…".to_string(),
        "ldquo" => "“".to_string(),
        "rdquo" => "”".to_string(),
        "lsquo" => "‘".to_string(),
        "rsquo" => "’".to_string(),
        "copy" => "©".to_string(),
        "reg" => "®".to_string(),
        "trade" => "™".to_string(),
        "bull" => "•".to_string(),
        "middot" => "·".to_string(),
        "times" => "×".to_string(),
        "divide" => "÷".to_string(),
        "minus" => "−".to_string(),
        "plusmn" => "±".to_string(),
        "le" => "≤".to_string(),
        "ge" => "≥".to_string(),
        "ne" => "≠".to_string(),
        "approx" => "≈".to_string(),
        "infin" => "∞".to_string(),
        "rarr" => "→".to_string(),
        "larr" => "←".to_string(),
        _ => String::new(),
    }
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

pub(crate) fn resolve_zip_rel_path(base_dir: &str, target: &str) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    let without_frag = trimmed.split(['#', '?']).next().unwrap_or("").trim();
    if without_frag.is_empty() {
        return None;
    }
    let lower = without_frag.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
    {
        return None;
    }

    let decoded = percent_decode_path(&without_frag.replace('\\', "/"));
    let mut stack: Vec<&str> = Vec::new();
    if !decoded.starts_with('/') && !base_dir.is_empty() {
        for seg in base_dir.split('/') {
            if !seg.is_empty() && seg != "." {
                stack.push(seg);
            }
        }
    }
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop()?;
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}

pub(crate) fn read_zip_entry_bytes<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entry_path: &str,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let normalized = entry_path.trim_start_matches('/');
    let mut found_idx = None;
    if archive.by_name(normalized).is_ok() {
        found_idx = Some(normalized.to_string());
    }
    if let Some(exact) = found_idx {
        let entry = archive.by_name(&exact).ok()?;
        if entry.size() > max_bytes as u64 {
            return None;
        }
        let mut buf = Vec::with_capacity((entry.size() as usize).min(max_bytes));
        entry.take((max_bytes as u64) + 1).read_to_end(&mut buf).ok()?;
        if buf.len() > max_bytes {
            return None;
        }
        return Some(buf);
    }

    let mut ci_index = None;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i)
            && entry
                .name()
                .ok()
                .is_some_and(|n| n.eq_ignore_ascii_case(normalized))
        {
            ci_index = Some(i);
            break;
        }
    }
    let idx = ci_index?;
    let entry = archive.by_index(idx).ok()?;
    if entry.size() > max_bytes as u64 {
        return None;
    }
    let mut buf = Vec::with_capacity((entry.size() as usize).min(max_bytes));
    entry.take((max_bytes as u64) + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > max_bytes {
        return None;
    }
    Some(buf)
}

pub(crate) fn parse_opc_core_title<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Option<String> {
    let bytes = read_zip_entry_bytes(archive, "docProps/core.xml", 2 * 1024 * 1024)?;
    let xml = decode_text_bytes(&bytes);
    let mut reader = XmlReader::from_str(&xml);
    reader.config_mut().check_end_names = false;

    let mut in_title = false;
    let mut buf = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                if e.local_name().as_ref().eq_ignore_ascii_case("title") {
                    in_title = true;
                    buf.clear();
                }
            }
            Ok(Event::Text(e)) if in_title => {
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                buf.push_str(&txt);
            }
            Ok(Event::GeneralRef(e)) if in_title => {
                buf.push_str(&decode_xml_general_ref(&e));
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref().eq_ignore_ascii_case("title") && in_title {
                    let trimmed = buf.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                    return None;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    None
}

fn is_near_zero_variance_small_icon(img: &DynamicImage) -> bool {
    let gray = img.to_luma8();
    let pixels = gray.as_raw();
    if pixels.is_empty() {
        return true;
    }
    let n = pixels.len() as f64;
    let mean = pixels.iter().map(|&v| f64::from(v)).sum::<f64>() / n;
    let var = pixels
        .iter()
        .map(|&v| {
            let d = f64::from(v) - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    var.sqrt() < 1.5
}

/// Validates and transcodes/downscales an extracted embedded image:
/// - Rejects empty or `> 32 MiB` raw payloads, SVG/script/EXE payloads, and `> 36 MP` decompression bombs
/// - Filters decorative micro-icons `< 32x32` and flat solid-color spacers `< 128x128`
/// - Downscales larger images via `.thumbnail(2048, 2048)` and writes safe raster formats (`png`/`jpg`/`webp`/`gif`/`bmp`)
pub fn sanitize_extracted_image_bytes(
    raw_bytes: &[u8],
    allow_low_variance_small: bool,
) -> Option<(Vec<u8>, &'static str, DynamicImage)> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_EXTRACTED_IMAGE_RAW_BYTES {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(raw_bytes))
        .with_guessed_format()
        .ok()?;
    let guessed_fmt = reader.format()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if u64::from(w).saturating_mul(u64::from(h)) > MAX_EXTRACTED_IMAGE_PIXELS {
        return None;
    }
    if w < MIN_EXTRACTED_IMAGE_DIM || h < MIN_EXTRACTED_IMAGE_DIM {
        return None;
    }

    let decoded = image::load_from_memory(raw_bytes).ok()?;
    if !allow_low_variance_small
        && w < 128
        && h < 128
        && is_near_zero_variance_small_icon(&decoded)
    {
        return None;
    }

    let needs_resize = w > MAX_EXTRACTED_IMAGE_DIM || h > MAX_EXTRACTED_IMAGE_DIM;
    if !needs_resize && raw_bytes.len() <= 512_000 {
        let safe_ext = match guessed_fmt {
            ImageFormat::Png => Some("png"),
            ImageFormat::Jpeg => Some("jpg"),
            ImageFormat::WebP => Some("webp"),
            ImageFormat::Gif => Some("gif"),
            ImageFormat::Bmp => Some("bmp"),
            _ => None,
        };
        if let Some(ext) = safe_ext {
            return Some((raw_bytes.to_vec(), ext, decoded));
        }
    }

    let final_img = if needs_resize {
        decoded.thumbnail(MAX_EXTRACTED_IMAGE_DIM, MAX_EXTRACTED_IMAGE_DIM)
    } else {
        decoded
    };

    if guessed_fmt == ImageFormat::Jpeg || (needs_resize && !final_img.color().has_alpha()) {
        let rgb = final_img.to_rgb8();
        let mut out = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut out, 85);
        enc.encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
        Some((out, "jpg", final_img))
    } else {
        let mut cursor = Cursor::new(Vec::new());
        final_img.write_to(&mut cursor, ImageFormat::Png).ok()?;
        Some((cursor.into_inner(), "png", final_img))
    }
}

pub(crate) struct ImageExtractor {
    out_dir: Option<PathBuf>,
    prefix: String,
    seen_hashes: HashSet<[u8; 32]>,
    next_index: usize,
}

impl ImageExtractor {
    pub(crate) fn new(out_dir: Option<PathBuf>, prefix: &str) -> Self {
        Self {
            out_dir,
            prefix: prefix.to_string(),
            seen_hashes: HashSet::new(),
            next_index: 0,
        }
    }

    pub(crate) fn save_image(
        &mut self,
        raw_bytes: &[u8],
        page: i32,
    ) -> Option<(Option<ExtractedImageMeta>, DynamicImage)> {
        if raw_bytes.is_empty() || raw_bytes.len() > MAX_EXTRACTED_IMAGE_RAW_BYTES {
            return None;
        }
        let sha: [u8; 32] = Sha256::digest(raw_bytes).into();
        if !self.seen_hashes.insert(sha) {
            return None;
        }

        let (clean_bytes, ext, decoded) = sanitize_extracted_image_bytes(raw_bytes, false)?;
        let Some(ref dir) = self.out_dir else {
            return Some((None, decoded));
        };

        std::fs::create_dir_all(dir).ok()?;
        let idx = self.next_index;
        self.next_index += 1;
        let file_path = dir.join(format!("{}_p{}_img_{}.{}", self.prefix, page.max(1), idx + 1, ext));
        std::fs::write(&file_path, &clean_bytes).ok()?;

        let meta = ExtractedImageMeta {
            path: file_path.to_string_lossy().into_owned(),
            page: page.max(1),
            bbox: None,
            caption: None,
            ext: ext.to_string(),
            index: idx,
        };
        Some((Some(meta), decoded))
    }
}

fn gather_sections_text(sections: &[RichSection], out: &mut String) {
    for sec in sections {
        if !sec.title.trim().is_empty() {
            out.push_str(&sec.title);
            out.push('\n');
        }
        for blk in &sec.blocks {
            if let Some(ref txt) = blk.text
                && !txt.trim().is_empty()
            {
                out.push_str(txt);
                out.push('\n');
            }
        }
        gather_sections_text(&sec.children, out);
    }
}

fn infer_non_pdf_kind(path: &Path, explicit_kind: Option<&str>) -> AppResult<String> {
    let raw = explicit_kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .or_else(|| {
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
        })
        .unwrap_or_default();

    let canonical = match raw.as_str() {
        "txt" => "txt",
        "md" | "markdown" => "md",
        "docx" => "docx",
        "pptx" => "pptx",
        "epub" => "epub",
        "doc" => "doc",
        "ppt" => "ppt",
        "pdf" => {
            return Err(AppError::invalid_input(
                "PDF documents must be routed to the PDF parser, not parse_non_pdf_document",
            ));
        }
        other => {
            return Err(AppError::unsupported_format(format!(
                "Unsupported non-PDF document format: {}",
                if other.is_empty() { "unknown" } else { other }
            )));
        }
    };
    Ok(canonical.to_string())
}

/// Parses a non-PDF document (`txt`, `md`, `docx`, `pptx`, `epub`, legacy `doc`/`ppt`) into both
/// a typed `DocTree` (for `materials/import.rs`) and a full `DocTree` JSON `Value` (`sections[*].images`, `slides`, `warnings`).
pub fn parse_non_pdf_with_options<F>(
    opts: &NonPdfParseOptions,
    mut on_progress: F,
) -> AppResult<NonPdfParseOutput>
where
    F: FnMut(&str, u64, u64),
{
    if !opts.path.is_file() {
        return Err(AppError::file_not_found(&opts.path.to_string_lossy()));
    }
    let kind = infer_non_pdf_kind(&opts.path, opts.kind.as_deref())?;

    let raw_doc = match kind.as_str() {
        "txt" => txt::parse_txt(&opts.path, opts.title_hint.as_deref(), &mut on_progress)?,
        "md" => md::parse_md(&opts.path, opts.title_hint.as_deref(), &mut on_progress)?,
        "docx" => docx::parse_docx(
            &opts.path,
            opts.images_out_dir.as_deref(),
            opts.title_hint.as_deref(),
            &mut on_progress,
        )?,
        "pptx" => pptx::parse_pptx(
            &opts.path,
            opts.render_slides,
            opts.slides_out_dir.as_deref(),
            opts.images_out_dir.as_deref(),
            opts.title_hint.as_deref(),
            &mut on_progress,
        )?,
        "epub" => epub::parse_epub(
            &opts.path,
            opts.images_out_dir.as_deref(),
            opts.title_hint.as_deref(),
            &mut on_progress,
        )?,
        "doc" | "ppt" => legacy::parse_legacy(opts, &kind, &mut on_progress)?,
        _ => unreachable!(),
    };

    let mut full_text = String::new();
    gather_sections_text(&raw_doc.sections, &mut full_text);
    let lang = detect_lang(&full_text);
    let page_count = raw_doc.page_count.max(1);

    let doc_sections: Vec<DocSection> = raw_doc
        .sections
        .iter()
        .map(RichSection::to_doc_section)
        .collect();
    let warnings = raw_doc.warnings.clone();

    let doctree = DocTree {
        title: raw_doc.title.clone(),
        kind: raw_doc.kind.clone(),
        lang: Some(lang.clone()),
        page_count,
        sections: doc_sections,
        warnings: warnings.clone(),
    };

    let doctree_json = serde_json::json!({
        "title": raw_doc.title,
        "kind": raw_doc.kind,
        "page_count": page_count,
        "lang": lang,
        "sections": raw_doc.sections,
        "slides": raw_doc.slides,
        "warnings": warnings,
    });

    Ok(NonPdfParseOutput {
        doctree,
        doctree_json,
        warnings,
    })
}

/// Drop-in pure-Rust parser entrypoint taking `ParseParams` and returning `DocTree` for `materials/import.rs`.
pub fn parse_non_pdf_document<F>(params: &ParseParams, on_progress: F) -> AppResult<DocTree>
where
    F: FnMut(&str, u64, u64),
{
    let opts = NonPdfParseOptions {
        path: PathBuf::from(params.path.trim()),
        kind: params.kind.clone(),
        render_slides: params.render_slides.unwrap_or(false),
        slides_out_dir: params
            .slides_out_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        images_out_dir: params
            .images_out_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
        title_hint: params.title_hint.clone(),
    };
    Ok(parse_non_pdf_with_options(&opts, on_progress)?.doctree)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    use image::{Rgb, RgbImage};
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::*;

    fn collect_all_blocks(sections: &[DocSection]) -> Vec<&DocBlock> {
        let mut out = Vec::new();
        for s in sections {
            for b in &s.blocks {
                out.push(b);
            }
            out.extend(collect_all_blocks(&s.children));
        }
        out
    }

    fn collect_all_titles(sections: &[DocSection]) -> Vec<String> {
        let mut out = Vec::new();
        for s in sections {
            out.push(s.title.clone());
            out.extend(collect_all_titles(&s.children));
        }
        out
    }

    fn make_patterned_png_bytes(w: u32, h: u32, seed: u8) -> Vec<u8> {
        let img = RgbImage::from_fn(w, h, |x, y| {
            Rgb([
                ((x * 7 + u32::from(seed)) % 251) as u8,
                ((y * 11 + u32::from(seed)) % 239) as u8,
                (((x + y) * 5) % 197) as u8,
            ])
        });
        let mut cur = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img)
            .write_to(&mut cur, ImageFormat::Png)
            .unwrap();
        cur.into_inner()
    }

    fn write_zip_entries(dest: &Path, entries: &[(&str, &[u8])]) {
        let f = std::fs::File::create(dest).unwrap();
        let mut zw = ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, data) in entries {
            zw.start_file(*name, opts).unwrap();
            zw.write_all(data).unwrap();
        }
        zw.finish().unwrap();
    }

    #[test]
    fn txt_parser_handles_utf8_bom_utf16_gb18030_latin1_headings_and_virtual_pages() {
        let dir = tempdir().unwrap();

        // 1. UTF-8 with BOM + CRLF + nested headings
        let utf8_path = dir.path().join("utf8_bom.txt");
        let mut utf8_bytes = Vec::from("\u{FEFF}".as_bytes());
        utf8_bytes.extend_from_slice(
            "Chapter 1 Overview\r\n\r\n1.1 Subtopic\r\n\r\nBody under 1.1.\r\n\r\nChapter 2 Next\r\n"
                .as_bytes(),
        );
        std::fs::write(&utf8_path, &utf8_bytes).unwrap();
        let dt_utf8 = parse_non_pdf_document(
            &ParseParams {
                path: utf8_path.to_string_lossy().into_owned(),
                kind: Some("txt".to_string()),
                ..Default::default()
            },
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(dt_utf8.kind, "txt");
        assert_eq!(
            collect_all_titles(&dt_utf8.sections),
            vec!["Chapter 1 Overview", "1.1 Subtopic", "Chapter 2 Next"]
        );
        assert_eq!(dt_utf8.sections[0].children[0].title, "1.1 Subtopic");

        // 2. UTF-16LE with BOM + Chinese headings + >2000 chars virtual pagination
        let utf16_path = dir.path().join("utf16le.txt");
        let long_zh = format!(
            "第一章 向量检索导论\n\n{}\n\n第二章 混合排序算法\n\n{}",
            "梯度下降与向量索引原理详解。".repeat(160),
            "倒数排名融合算法收敛性分析。".repeat(40)
        );
        let mut utf16_bytes = vec![0xFF, 0xFE];
        for unit in long_zh.encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(&utf16_path, &utf16_bytes).unwrap();
        let dt_utf16 = parse_non_pdf_document(
            &ParseParams {
                path: utf16_path.to_string_lossy().into_owned(),
                ..Default::default()
            },
            |_, _, _| {},
        )
        .unwrap();
        assert!(dt_utf16.page_count >= 2);
        assert_eq!(dt_utf16.lang.as_deref(), Some("zh"));
        assert_eq!(dt_utf16.sections[0].title, "第一章 向量检索导论");

        // 3. GB18030 Chinese bytes without UTF-8 validity
        let gb_path = dir.path().join("gb18030.txt");
        let (gb_cow, _, had_err) =
            encoding_rs::GB18030.encode("第1章 编码测试\n\n支持国标 GB18030 纯文本无损解析。");
        assert!(!had_err);
        std::fs::write(&gb_path, gb_cow.as_ref()).unwrap();
        let dt_gb = parse_non_pdf_document(
            &ParseParams {
                path: gb_path.to_string_lossy().into_owned(),
                ..Default::default()
            },
            |_, _, _| {},
        )
        .unwrap();
        let gb_blocks = collect_all_blocks(&dt_gb.sections);
        assert!(
            gb_blocks
                .iter()
                .any(|b| b.text.as_deref().unwrap_or("").contains("GB18030 纯文本无损解析"))
        );

        // 4. ISO-8859-1 / Latin-1 fallback ("Café\n")
        let latin1_path = dir.path().join("latin1.txt");
        std::fs::write(&latin1_path, b"Caf\xe9 \n\nR\xe9sum\xe9 notes.\n").unwrap();
        let dt_l1 = parse_non_pdf_document(
            &ParseParams {
                path: latin1_path.to_string_lossy().into_owned(),
                ..Default::default()
            },
            |_, _, _| {},
        )
        .unwrap();
        let l1_blocks = collect_all_blocks(&dt_l1.sections);
        assert!(
            l1_blocks
                .iter()
                .any(|b| b.text.as_deref().unwrap_or("").contains("Café"))
        );
    }

    #[test]
    fn md_parser_handles_frontmatter_tables_consecutive_headings_and_zero_nested_duplicates() {
        let dir = tempdir().unwrap();
        let md_path = dir.path().join("guide.md");
        std::fs::write(
            &md_path,
            concat!(
                "---\n",
                "title: Custom Frontmatter Title\n",
                "author: KnowStar\n",
                "---\n\n",
                "# Lists\n\n",
                "- Outer 1\n",
                "  - Inner 1\n",
                "- Outer 2\n\n",
                "## Subheading Under Lists\n\n",
                "| Engine | Score |\n",
                "| --- | --- |\n",
                "| Rust | 99.5 |\n\n",
                "# Ordered\n\n",
                "1. First\n",
                "   1. Sub\n",
                "2. Second\n\n",
                "# Quotes\n\n",
                "> Outer quote\n",
                ">\n",
                "> > Inner quote\n",
                ">\n",
                "> Trailing quote\n"
            ),
        )
        .unwrap();

        let out = parse_non_pdf_with_options(
            &NonPdfParseOptions {
                path: md_path,
                kind: Some("md".to_string()),
                render_slides: false,
                slides_out_dir: None,
                images_out_dir: None,
                title_hint: None,
            },
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(out.doctree.title, "Custom Frontmatter Title");
        assert_eq!(out.doctree.sections.len(), 3);
        assert_eq!(out.doctree.sections[0].title, "Lists");
        assert_eq!(out.doctree.sections[0].blocks.len(), 1);
        let list_txt = out.doctree.sections[0].blocks[0].text.as_deref().unwrap();
        assert!(list_txt.contains("Outer 1") && list_txt.contains("Inner 1") && list_txt.contains("Outer 2"));

        assert_eq!(out.doctree.sections[0].children.len(), 1);
        let sub = &out.doctree.sections[0].children[0];
        assert_eq!(sub.title, "Subheading Under Lists");
        assert_eq!(sub.blocks[0].block_type, "table");
        assert!(sub.blocks[0].text.as_deref().unwrap().contains("| Engine | Score |"));
        assert!(sub.blocks[0].text.as_deref().unwrap().contains("| Rust | 99.5 |"));

        assert_eq!(out.doctree.sections[1].blocks.len(), 1);
        assert_eq!(out.doctree.sections[2].blocks.len(), 1);
    }

    #[test]
    fn docx_parser_extracts_styles_headings_tables_page_breaks_and_deduplicated_safe_images() {
        let dir = tempdir().unwrap();
        let docx_path = dir.path().join("synth.docx");
        let images_dir = dir.path().join("docx_imgs");

        let valid_png = make_patterned_png_bytes(180, 140, 17);
        let micro_icon_png = make_patterned_png_bytes(16, 16, 3);
        let evil_svg = b"<svg><script>alert(1)</script></svg>";

        let core_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                               xmlns:dc="http://purl.org/dc/elements/1.1/">
                <dc:title>Synthesized DOCX Specification</dc:title>
            </cp:coreProperties>"#;

        let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:style w:type="paragraph" w:styleId="H1Custom">
                    <w:name w:val="Heading 1"/>
                </w:style>
                <w:style w:type="paragraph" w:styleId="ZhH2">
                    <w:name w:val="标题 2"/>
                </w:style>
            </w:styles>"#.as_bytes();

        let rels_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rIdFig1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/fig1.png"/>
                <Relationship Id="rIdFig1Dup" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/fig1_copy.png"/>
                <Relationship Id="rIdTiny" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/tiny.png"/>
                <Relationship Id="rIdSvg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/evil.png"/>
            </Relationships>"#;

        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                        xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                        xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="H1Custom"/></w:pPr><w:r><w:t>Chapter One &amp; Intro</w:t></w:r></w:p>
                    <w:p><w:r><w:t>First page paragraph with figure.</w:t><a:blip r:embed="rIdFig1"/><a:blip r:embed="rIdFig1Dup"/><a:blip r:embed="rIdTiny"/><a:blip r:embed="rIdSvg"/></w:r></w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r><w:pPr><w:pStyle w:val="ZhH2"/></w:pPr><w:r><w:t>第二节 实验评估表格</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>NDCG@10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>0.94</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#;

        write_zip_entries(
            &docx_path,
            &[
                ("docProps/core.xml", core_xml),
                ("word/styles.xml", styles_xml),
                ("word/_rels/document.xml.rels", rels_xml),
                ("word/document.xml", doc_xml.as_bytes()),
                ("word/media/fig1.png", &valid_png),
                ("word/media/fig1_copy.png", &valid_png),
                ("word/media/tiny.png", &micro_icon_png),
                ("word/media/evil.png", evil_svg),
            ],
        );

        let parsed = parse_non_pdf_with_options(
            &NonPdfParseOptions {
                path: docx_path,
                kind: Some("docx".to_string()),
                render_slides: false,
                slides_out_dir: None,
                images_out_dir: Some(images_dir),
                title_hint: None,
            },
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(parsed.doctree.title, "Synthesized DOCX Specification");
        assert_eq!(parsed.doctree.page_count, 2);
        assert_eq!(parsed.doctree.sections.len(), 1);
        let root = &parsed.doctree.sections[0];
        assert_eq!(root.title, "Chapter One & Intro");
        assert_eq!(root.page_start, 1);
        assert_eq!(root.page_end, 2);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].title, "第二节 实验评估表格");
        assert_eq!(root.children[0].page_start, 2);

        let all_blocks = collect_all_blocks(&parsed.doctree.sections);
        // Deduplicated fig1 + filtered tiny 16x16 + rejected SVG => exactly 1 extracted image
        let img_blocks: Vec<_> = all_blocks
            .iter()
            .filter(|b| b.block_type == "image")
            .collect();
        assert_eq!(img_blocks.len(), 1);
        assert!(Path::new(img_blocks[0].image_path.as_deref().unwrap()).is_file());
        assert_eq!(parsed.doctree_json["sections"][0]["images"].as_array().unwrap().len(), 1);

        let tbl_blocks: Vec<_> = all_blocks
            .iter()
            .filter(|b| b.block_type == "table")
            .collect();
        assert_eq!(tbl_blocks.len(), 1);
        assert!(tbl_blocks[0].text.as_deref().unwrap().contains("NDCG@10"));

        // Direct image sanitizer checks (SVG, EXE, TIFF -> PNG transcode, flat spacer < 128x128)
        assert!(sanitize_extracted_image_bytes(evil_svg, false).is_none());
        assert!(sanitize_extracted_image_bytes(b"MZ\x90\x00\x03\x00", false).is_none());
        let flat_64 = {
            let img = RgbImage::from_pixel(64, 64, Rgb([100, 100, 100]));
            let mut cur = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(img)
                .write_to(&mut cur, ImageFormat::Png)
                .unwrap();
            cur.into_inner()
        };
        assert!(sanitize_extracted_image_bytes(&flat_64, false).is_none());

        let tiff_patterned = {
            let img = RgbImage::from_fn(80, 60, |x, y| Rgb([(x * 3) as u8, (y * 4) as u8, 120]));
            let mut cur = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(img)
                .write_to(&mut cur, ImageFormat::Tiff)
                .unwrap();
            cur.into_inner()
        };
        let (_, ext, _) = sanitize_extracted_image_bytes(&tiff_patterned, false).unwrap();
        assert_eq!(ext, "png");
    }

    #[test]
    fn physical_slides_and_original_figures_survive_missing_relationships_and_legacy_conversion() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("slides.pptx");
        let root = dir.path().join("images");
        let first = make_patterned_png_bytes(220, 160, 42);
        let second = make_patterned_png_bytes(40, 56, 72);
        let rels = br#"<Relationships><Relationship Id="x" Target="../media/a.png" Type="r/image"/><Relationship Id="y" Target="../media/b.png" Type="r/image"/><Relationship Id="z" Target="../media/spoof.jpg" Type="r/image"/></Relationships>"#;
        write_zip_entries(&path,&[
            ("ppt/presentation.xml", br#"<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId r:id="3"/><p:sldId r:id="1"/><p:sldId r:id="lost"/><p:sldId r:id="2"/></p:sldIdLst></p:presentation>"#),
            ("ppt/_rels/presentation.xml.rels", br#"<Relationships><Relationship Id="1" Target="slides/slide1.xml"/><Relationship Id="2" Target="slides/slide2.xml"/><Relationship Id="3" Target="slides/slide3.xml"/></Relationships>"#),
            ("ppt/slides/slide1.xml",br#"<p:sld xmlns:p="p" show="0"><p:sp><a:t>Hidden</a:t></p:sp></p:sld>"#),
            ("ppt/slides/slide2.xml",br#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="r"><a:blip r:embed="x"/><a:blip r:embed="y"/><a:blip r:embed="z"/></p:sld>"#),
            ("ppt/slides/slide3.xml",br#"<p:sld xmlns:p="p" xmlns:a="a" xmlns:r="r"><p:sp><p:txBody><a:p><a:r><a:t>First</a:t></a:r></a:p></p:txBody></p:sp><a:blip r:embed="x"/></p:sld>"#),
            ("ppt/slides/_rels/slide2.xml.rels",rels),("ppt/slides/_rels/slide3.xml.rels",rels),
            ("ppt/media/a.png",&first),("ppt/media/b.png",&second),("ppt/media/spoof.jpg",&first),
        ]);
        let opts = NonPdfParseOptions {
            path: path.clone(),
            kind: Some("pptx".into()),
            render_slides: false,
            slides_out_dir: None,
            images_out_dir: Some(root.clone()),
            title_hint: None,
        };
        // Even when the manifest root is writable, a blocked figures directory
        // must abort the import rather than publishing an incomplete source.
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("figures"), b"blocked").unwrap();
        assert!(parse_non_pdf_with_options(&opts, |_, _, _| {}).is_err());
        std::fs::remove_file(root.join("figures")).unwrap();
        let out = parse_non_pdf_with_options(&opts, |_, _, _| {}).unwrap();
        assert_eq!(out.doctree.page_count, 2);
        let manifest = crate::sidecar::read_source_manifest(&root).unwrap();
        let pages = &manifest.pages;
        assert_eq!(
            pages.iter().map(|p| p.reader_page).collect::<Vec<_>>(),
            vec![Some(1), None, None, Some(2)]
        );
        assert!(pages[0].text.contains("First"));
        assert!(pages[1].hidden && pages[1].text.is_empty() && pages[1].figures.is_empty());
        assert!(!pages[2].hidden && !pages[2].warnings.is_empty());
        assert_eq!(pages[0].figures.len(), 1);
        assert_eq!(pages[3].figures.len(), 2);
        assert!(!pages[3].warnings.is_empty());
        assert_eq!(pages[0].figures[0].file, pages[3].figures[0].file);
        assert_eq!(
            std::fs::read(root.join(&pages[0].figures[0].file)).unwrap(),
            first
        );
        assert_eq!(
            std::fs::read(root.join(&pages[3].figures[1].file)).unwrap(),
            second
        );
        assert_eq!(std::fs::read_dir(root.join("figures")).unwrap().count(), 2);

        // Supply the converted payload at the real post-conversion boundary.
        legacy::parse_converted(&opts, "ppt", &path, &mut |_, _, _| {}).unwrap();
        let converted = crate::sidecar::read_source_manifest(&root).unwrap();
        assert!(
            converted
                .pages
                .iter()
                .all(|p| p.warnings.iter().any(|w| w == "converted_ppt"))
        );
    }

    #[test]
    fn pptx_parser_handles_hidden_slides_group_shapes_notes_tables_images_and_fallback_pngs() {
        let dir = tempdir().unwrap();
        let pptx_path = dir.path().join("deck.pptx");
        let slides_dir = dir.path().join("slides_out");
        let images_dir = dir.path().join("images_out");
        let slide_img = make_patterned_png_bytes(220, 160, 42);

        let pres_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/>
                    <p:sldId id="257" r:id="rId2"/>
                    <p:sldId id="258" r:id="rId3"/>
                </p:sldIdLst>
            </p:presentation>"#;

        let pres_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
                <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
                <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide3.xml"/>
            </Relationships>"#;

        let slide1_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                   xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                   xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <p:cSld><p:spTree>
                    <p:sp>
                        <p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
                        <p:txBody><a:p><a:r><a:t>Visible Slide One</a:t></a:r></a:p></p:txBody>
                    </p:sp>
                    <p:grpSp>
                        <p:grpSp>
                            <p:sp><p:txBody><a:p><a:r><a:t>Deeply Grouped Shape Text</a:t></a:r></a:p></p:txBody></p:sp>
                        </p:grpSp>
                    </p:grpSp>
                    <p:pic><p:blipFill><a:blip r:embed="rIdImg1"/></p:blipFill></p:pic>
                </p:spTree></p:cSld>
            </p:sld>"#;

        let slide1_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/diagram1.png"/>
                <Relationship Id="rIdNotes1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
            </Relationships>"#;

        let notes1_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                     xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
                <p:cSld><p:spTree>
                    <p:sp><p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr>
                        <p:txBody><a:p><a:r><a:t>Speaker note: remember eigenvalue proof.</a:t></a:r></a:p></p:txBody>
                    </p:sp>
                    <p:sp><p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr>
                        <p:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody>
                    </p:sp>
                </p:spTree></p:cSld>
            </p:notes>"#;

        let slide2_hidden_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <p:sld show="0" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                   xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
                <p:cSld><p:spTree>
                    <p:sp><p:txBody><a:p><a:r><a:t>SECRET_HIDDEN_SLIDE_TWO</a:t></a:r></a:p></p:txBody></p:sp>
                </p:spTree></p:cSld>
            </p:sld>"#;

        let slide3_table_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                   xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
                <p:cSld><p:spTree>
                    <p:sp>
                        <p:nvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr>
                        <p:txBody><a:p><a:r><a:t>Results Table</a:t></a:r></a:p></p:txBody>
                    </p:sp>
                    <p:graphicFrame><a:graphic><a:graphicData>
                        <a:tbl>
                            <a:tr>
                                <a:tc><a:txBody><a:p><a:r><a:t>Model</a:t></a:r></a:p></a:txBody></a:tc>
                                <a:tc><a:txBody><a:p><a:r><a:t>Recall</a:t></a:r></a:p></a:txBody></a:tc>
                            </a:tr>
                            <a:tr>
                                <a:tc><a:txBody><a:p><a:r><a:t>BGE-M3</a:t></a:r></a:p></a:txBody></a:tc>
                                <a:tc><a:txBody><a:p><a:r><a:t>0.95</a:t></a:r></a:p></a:txBody></a:tc>
                            </a:tr>
                        </a:tbl>
                    </a:graphicData></a:graphic></p:graphicFrame>
                </p:spTree></p:cSld>
            </p:sld>"#;

        write_zip_entries(
            &pptx_path,
            &[
                ("ppt/presentation.xml", pres_xml),
                ("ppt/_rels/presentation.xml.rels", pres_rels),
                ("ppt/slides/slide1.xml", slide1_xml),
                ("ppt/slides/_rels/slide1.xml.rels", slide1_rels),
                ("ppt/notesSlides/notesSlide1.xml", notes1_xml),
                ("ppt/slides/slide2.xml", slide2_hidden_xml),
                ("ppt/slides/slide3.xml", slide3_table_xml),
                ("ppt/media/diagram1.png", &slide_img),
            ],
        );

        let parsed = parse_non_pdf_with_options(
            &NonPdfParseOptions {
                path: pptx_path,
                kind: Some("pptx".to_string()),
                render_slides: true,
                slides_out_dir: Some(slides_dir.clone()),
                images_out_dir: Some(images_dir),
                title_hint: None,
            },
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(parsed.doctree.page_count, 2);
        assert_eq!(parsed.doctree.sections.len(), 2);
        assert!(
            parsed
                .warnings
                .iter()
                .any(|w| w == "skipped_hidden_slide_2")
        );

        let blocks = collect_all_blocks(&parsed.doctree.sections);
        let joined: String = blocks
            .iter()
            .filter_map(|b| b.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("Deeply Grouped Shape Text"));
        assert!(!joined.contains("SECRET_HIDDEN_SLIDE_TWO"));
        assert!(
            blocks
                .iter()
                .any(|b| b.block_type == "notes" && b.text.as_deref() == Some("Speaker note: remember eigenvalue proof."))
        );
        assert!(
            blocks
                .iter()
                .any(|b| b.block_type == "table" && b.text.as_deref().unwrap_or("").contains("BGE-M3"))
        );
        assert!(blocks.iter().any(|b| b.block_type == "image" && b.image_path.is_some()));

        let s1_png = slides_dir.join("slide_1.png");
        let s2_png = slides_dir.join("slide_2.png");
        assert!(s1_png.is_file() && s1_png.metadata().unwrap().len() > 1000);
        assert!(s2_png.is_file() && s2_png.metadata().unwrap().len() > 1000);
        let decoded_card = image::open(&s1_png).unwrap();
        assert_eq!((decoded_card.width(), decoded_card.height()), (1280, 720));
        assert_eq!(parsed.doctree_json["slides"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn epub_parser_handles_opf_spine_xhtml_tables_images_and_nested_blocks_without_duplication() {
        let dir = tempdir().unwrap();
        let epub_path = dir.path().join("book.epub");
        let images_dir = dir.path().join("epub_imgs");
        let fig_png = make_patterned_png_bytes(160, 120, 77);

        let container_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
                <rootfiles>
                    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
                </rootfiles>
            </container>"#;

        let opf_xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <package xmlns="http://www.idpf.org/2007/opf" version="3.0">
                <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
                    <dc:title>Distributed Systems Monograph</dc:title>
                </metadata>
                <manifest>
                    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
                    <item id="c1" href="chapters/ch1.xhtml" media-type="application/xhtml+xml"/>
                    <item id="c2" href="chapters/ch2.xhtml" media-type="application/xhtml+xml"/>
                    <item id="fig1" href="images/arch.png" media-type="image/png"/>
                </manifest>
                <spine>
                    <itemref idref="nav"/>
                    <itemref idref="c1"/>
                    <itemref idref="c2"/>
                </spine>
            </package>"#;

        let nav_xhtml = br#"<html><body><nav><ol><li>NAV_SHOULD_SKIP</li></ol></nav></body></html>"#;
        let ch1_xhtml = br#"<html>
            <head><title>Ignored Head</title><style>body { color: black; }</style></head>
            <body>
                <h1>Chapter 1 &amp; Consensus</h1>
                <script>const secret = "SCRIPT_MUST_IGNORE";</script>
                <p>Raft guarantees linearizable state machine replication.<br>Second line.</p>
                <img src="../images/arch.png">
                <ul>
                    <li><p>UNIQUE_LI_PARA_ALPHA</p></li>
                    <li>UNIQUE_OUTER_LI<ul><li><p>UNIQUE_NESTED_LI_BETA</p></li></ul></li>
                </ul>
                <blockquote><p>UNIQUE_BLOCKQUOTE_GAMMA</p><p>UNIQUE_BLOCKQUOTE_DELTA</p></blockquote>
                <table>
                    <tr><th>Protocol</th><th>Faults</th></tr>
                    <tr><td><p>UNIQUE_TABLE_CELL_EPSILON</p></td><td>2f + 1</td></tr>
                </table>
            </body></html>"#;
        let ch2_xhtml = r#"<html><body><h2>第二章 向量数据库</h2><p>支持大规模高维检索。</p></body></html>"#.as_bytes();

        write_zip_entries(
            &epub_path,
            &[
                ("META-INF/container.xml", container_xml),
                ("OEBPS/content.opf", opf_xml),
                ("OEBPS/nav.xhtml", nav_xhtml),
                ("OEBPS/chapters/ch1.xhtml", ch1_xhtml),
                ("OEBPS/chapters/ch2.xhtml", ch2_xhtml),
                ("OEBPS/images/arch.png", &fig_png),
            ],
        );

        let parsed = parse_non_pdf_with_options(
            &NonPdfParseOptions {
                path: epub_path,
                kind: Some("epub".to_string()),
                render_slides: false,
                slides_out_dir: None,
                images_out_dir: Some(images_dir),
                title_hint: None,
            },
            |_, _, _| {},
        )
        .unwrap();

        assert_eq!(parsed.doctree.title, "Distributed Systems Monograph");
        assert_eq!(parsed.doctree.page_count, 2);
        assert_eq!(parsed.doctree.sections.len(), 2);
        assert_eq!(parsed.doctree.sections[0].title, "Chapter 1 & Consensus");
        assert_eq!(parsed.doctree.sections[1].title, "第二章 向量数据库");

        let blocks = collect_all_blocks(&parsed.doctree.sections);
        let combined: String = blocks
            .iter()
            .filter_map(|b| b.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!combined.contains("NAV_SHOULD_SKIP"));
        assert!(!combined.contains("SCRIPT_MUST_IGNORE"));
        assert_eq!(combined.matches("UNIQUE_LI_PARA_ALPHA").count(), 1);
        assert_eq!(combined.matches("UNIQUE_OUTER_LI").count(), 1);
        assert_eq!(combined.matches("UNIQUE_NESTED_LI_BETA").count(), 1);
        assert_eq!(combined.matches("UNIQUE_BLOCKQUOTE_GAMMA").count(), 1);
        assert_eq!(combined.matches("UNIQUE_BLOCKQUOTE_DELTA").count(), 1);
        assert_eq!(combined.matches("UNIQUE_TABLE_CELL_EPSILON").count(), 1);
        assert!(blocks.iter().any(|b| b.block_type == "image" && b.image_path.is_some()));
    }

    #[test]
    fn legacy_parser_returns_structured_libreoffice_error_and_handles_timeout_and_corrupt_archives() {
        let dir = tempdir().unwrap();

        // Corrupt ZIP archives return structured `parse_failed`
        for ext in ["docx", "pptx", "epub"] {
            let bad = dir.path().join(format!("corrupt.{ext}"));
            std::fs::write(&bad, b"NOT_A_VALID_ZIP_ARCHIVE_PAYLOAD").unwrap();
            let err = parse_non_pdf_document(
                &ParseParams {
                    path: bad.to_string_lossy().into_owned(),
                    kind: Some(ext.to_string()),
                    ..Default::default()
                },
                |_, _, _| {},
            )
            .unwrap_err();
            assert_eq!(err.code, "parse_failed");
        }

        // Legacy .doc / .ppt with KS_DISABLE_SOFFICE=1 returns exact `legacy_format_needs_libreoffice`
        let prev_disable = std::env::var("KS_DISABLE_SOFFICE").ok();
        // SAFETY: serialized within single test function before restoring previous value.
        unsafe {
            std::env::set_var("KS_DISABLE_SOFFICE", "1");
        }
        assert!(find_soffice().is_none());
        for ext in ["doc", "ppt"] {
            let legacy_file = dir.path().join(format!("old.{ext}"));
            std::fs::write(&legacy_file, b"\xd0\xcf\x11\xe0dummy").unwrap();
            let err = parse_non_pdf_document(
                &ParseParams {
                    path: legacy_file.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                |_, _, _| {},
            )
            .unwrap_err();
            assert_eq!(err.code, "legacy_format_needs_libreoffice");
        }
        unsafe {
            match prev_disable {
                Some(v) => std::env::set_var("KS_DISABLE_SOFFICE", v),
                None => std::env::remove_var("KS_DISABLE_SOFFICE"),
            }
        }

        // Subprocess timeout kills hung process cleanly
        let sleeper_shim = if cfg!(windows) {
            let p = dir.path().join("hang_soffice.cmd");
            std::fs::write(&p, "@echo off\r\nping -n 20 127.0.0.1 >nul\r\n").unwrap();
            p
        } else {
            let p = dir.path().join("hang_soffice");
            std::fs::write(&p, "#!/bin/sh\nsleep 20\n").unwrap();
            p
        };
        let t0 = Instant::now();
        let timeout_err =
            legacy::run_soffice_headless_with_timeout(&sleeper_shim, &[], Duration::from_millis(300))
                .unwrap_err();
        assert_eq!(timeout_err.code, "parse_failed");
        assert!(t0.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn real_sidecar_non_pdf_fixtures_parse_with_100_percent_schema_parity_if_present() {
        let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../sidecar/tests/fixtures");
        if !fixtures_dir.is_dir() {
            return;
        }
        let dir = tempdir().unwrap();

        for (file_name, expected_kind) in [
            ("sample.txt", "txt"),
            ("sample.md", "md"),
            ("sample.docx", "docx"),
            ("sample.epub", "epub"),
            ("sample.pptx", "pptx"),
        ] {
            let fixture_path = fixtures_dir.join(file_name);
            if !fixture_path.is_file() {
                continue;
            }
            let slides_dir = dir.path().join(format!("{file_name}_slides"));
            let images_dir = dir.path().join(format!("{file_name}_images"));
            let mut events: Vec<(String, u64, u64)> = Vec::new();
            let dt = parse_non_pdf_document(
                &ParseParams {
                    path: fixture_path.to_string_lossy().into_owned(),
                    kind: Some(expected_kind.to_string()),
                    render_slides: Some(expected_kind == "pptx"),
                    slides_out_dir: if expected_kind == "pptx" {
                        Some(slides_dir.to_string_lossy().into_owned())
                    } else {
                        None
                    },
                    images_out_dir: Some(images_dir.to_string_lossy().into_owned()),
                    ..Default::default()
                },
                |stage, done, total| events.push((stage.to_string(), done, total)),
            )
            .unwrap();

            assert_eq!(dt.kind, expected_kind);
            assert!(!dt.title.trim().is_empty());
            assert!(dt.page_count >= 1);
            assert!(!dt.sections.is_empty());
            assert!(!events.is_empty());
            assert_eq!(events.last().unwrap().1, events.last().unwrap().2);

            let blocks = collect_all_blocks(&dt.sections);
            let titles = collect_all_titles(&dt.sections);
            let joined_text: String = blocks
                .iter()
                .filter_map(|b| b.text.as_deref())
                .collect::<Vec<_>>()
                .join("\n");

            match expected_kind {
                "docx" => {
                    assert!(titles.contains(&"Course Syllabus".to_string()));
                    assert!(titles.contains(&"Grading Policy".to_string()));
                    assert!(joined_text.contains("Assignments"));
                }
                "epub" => {
                    assert!(dt.page_count >= 2);
                    assert!(joined_text.contains("RapidOCR"));
                    assert!(joined_text.contains("BGE-M3"));
                }
                "md" => {
                    assert!(joined_text.contains("PyMuPDF"));
                    assert!(joined_text.contains("hello knowstar"));
                }
                "txt" => {
                    assert!(titles.iter().any(|t| t.contains("Introduction")));
                    assert!(titles.iter().any(|t| t.contains("向量索引")));
                }
                "pptx" => {
                    assert_eq!(dt.page_count, 3);
                    assert!(blocks.iter().any(|b| b.block_type == "notes" && b.text.as_deref().unwrap_or("").contains("Hybrid RRF")));
                    assert!(blocks.iter().any(|b| b.block_type == "table" && b.text.as_deref().unwrap_or("").contains("NDCG@10")));
                    assert!(slides_dir.join("slide_1.png").is_file());
                    assert!(slides_dir.join("slide_2.png").is_file());
                    assert!(slides_dir.join("slide_3.png").is_file());
                }
                _ => {}
            }
        }
    }
}
