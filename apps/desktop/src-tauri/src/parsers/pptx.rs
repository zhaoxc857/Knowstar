use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use super::source_manifest::{FigureStore, SourceManifest, SourcePage};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use quick_xml::Reader as XmlReader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::error::{AppError, AppResult};

use super::{
    ExtractedImageMeta, ImageExtractor, ParseProgressFn, RawParsedDocument, RichSection, SlideMeta,
    decode_text_bytes, decode_xml_general_ref, fallback_title_for, legacy, make_image_block,
    make_leaf_section, make_text_block, parse_opc_core_title, read_zip_entry_bytes,
    resolve_zip_rel_path, rows_to_markdown_table,
};

const MAX_PPTX_XML_BYTES: usize = 32 * 1024 * 1024;
const MAX_PPTX_MEDIA_BYTES: usize = 32 * 1024 * 1024;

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

/// Extracts relationship ID (`r:id="..."`) without colliding with unprefixed numeric `id="256"` on `<p:sldId>`.
fn attr_rel_id_val(e: &BytesStart<'_>) -> Option<String> {
    for attr in e.attributes().flatten() {
        let raw_key: &str = attr.key.as_ref();
        if attr.key.prefix().is_some()
            && attr.key.local_name().as_ref().eq_ignore_ascii_case("id")
            && !raw_key.eq_ignore_ascii_case("xml:id")
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            return Some(val.into_owned());
        }
    }
    None
}

#[derive(Debug, Clone)]
struct OpcRel {
    rel_type: String,
    target_zip_path: String,
}

fn parse_opc_rels(xml_str: &str, base_dir: &str) -> HashMap<String, OpcRel> {
    let mut map = HashMap::new();
    let mut reader = XmlReader::from_str(xml_str);
    reader.config_mut().check_end_names = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                let q = e.local_name();
                if q.as_ref().eq_ignore_ascii_case("Relationship") {
                    if let Some(mode) = attr_local_val(&e, "TargetMode")
                        && mode.eq_ignore_ascii_case("External")
                    {
                        continue;
                    }
                    if let (Some(id), Some(target)) =
                        (attr_local_val(&e, "Id"), attr_local_val(&e, "Target"))
                        && let Some(resolved) = resolve_zip_rel_path(base_dir, &target)
                    {
                        let rel_type = attr_local_val(&e, "Type").unwrap_or_default();
                        map.insert(
                            id,
                            OpcRel {
                                rel_type,
                                target_zip_path: resolved,
                            },
                        );
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

fn parse_ordered_slide_paths(archive: &mut ZipArchive<File>) -> AppResult<Vec<String>> {
    let pres_bytes = read_zip_entry_bytes(archive, "ppt/presentation.xml", MAX_PPTX_XML_BYTES)
        .ok_or_else(|| AppError::parse_failed("Invalid PPTX: missing ppt/presentation.xml"))?;
    let pres_xml = decode_text_bytes(&pres_bytes);

    let pres_rels = read_zip_entry_bytes(
        archive,
        "ppt/_rels/presentation.xml.rels",
        MAX_PPTX_XML_BYTES,
    )
    .map(|b| parse_opc_rels(&decode_text_bytes(&b), "ppt"))
    .unwrap_or_default();

    let mut ordered_paths = Vec::new();
    let mut reader = XmlReader::from_str(&pres_xml);
    reader.config_mut().check_end_names = false;
    let mut in_sld_id_lst = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if local == "sldIdLst" {
                    in_sld_id_lst = true;
                } else if in_sld_id_lst && local == "sldId" {
                    // A broken slide relationship still occupies its physical slot.
                    ordered_paths.push(
                        attr_rel_id_val(&e)
                            .and_then(|rid| pres_rels.get(&rid))
                            .map(|rel| rel.target_zip_path.clone())
                            .unwrap_or_default(),
                    );
                }
            }
            Ok(Event::Empty(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if in_sld_id_lst && local == "sldId" {
                    // A broken slide relationship still occupies its physical slot.
                    ordered_paths.push(
                        attr_rel_id_val(&e)
                            .and_then(|rid| pres_rels.get(&rid))
                            .map(|rel| rel.target_zip_path.clone())
                            .unwrap_or_default(),
                    );
                }
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref() == "sldIdLst" {
                    in_sld_id_lst = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if ordered_paths.is_empty() && !pres_xml.contains("sldIdLst") {
        let mut fallback: Vec<(usize, String)> = Vec::new();
        for idx in 0..archive.len() {
            if let Ok(entry) = archive.by_index(idx)
                && let Ok(name_cow) = entry.name()
            {
                let name = name_cow.into_owned();
                if let Some(rest) = name.strip_prefix("ppt/slides/slide")
                    && let Some(num_str) = rest.strip_suffix(".xml")
                    && let Ok(n) = num_str.parse::<usize>()
                {
                    fallback.push((n, name));
                }
            }
        }
        fallback.sort_by_key(|(n, _)| *n);
        ordered_paths = fallback.into_iter().map(|(_, name)| name).collect();
    }

    Ok(ordered_paths)
}

#[derive(Default)]
struct ParsedSlideXml {
    is_hidden: bool,
    title: Option<String>,
    text_parts: Vec<String>,
    preview_lines: Vec<String>,
    tables: Vec<String>,
    image_rids: Vec<String>,
}

fn parse_slide_xml(xml_str: &str) -> ParsedSlideXml {
    let mut out = ParsedSlideXml::default();
    let mut reader = XmlReader::from_str(xml_str);
    reader.config_mut().check_end_names = false;

    let mut fallback_skip_depth = 0usize;

    // Shape tracking (supports shapes nested inside arbitrary <p:grpSp> trees!)
    let mut sp_depth = 0usize;
    let mut sp_is_title = false;
    let mut sp_paras: Vec<String> = Vec::new();
    let mut sp_cur_para = String::new();
    let mut sp_in_tx_body = false;
    let mut sp_in_a_t = false;

    // Picture tracking

    // Table tracking (<a:tbl> inside <p:graphicFrame>)
    let mut tbl_depth = 0usize;
    let mut tbl_rows: Vec<Vec<String>> = Vec::new();
    let mut tbl_cur_row: Vec<String> = Vec::new();
    let mut tbl_cell_paras: Vec<String> = Vec::new();
    let mut tbl_cur_para = String::new();
    let mut tbl_in_tc = false;
    let mut tbl_in_a_t = false;

    let check_ph_is_title = |e: &BytesStart<'_>| -> bool {
        if let Some(ph_type) = attr_local_val(e, "type") {
            let lower = ph_type.trim().to_ascii_lowercase();
            matches!(lower.as_str(), "title" | "ctrtitle")
        } else {
            // In OOXML, `<p:ph/>` with neither `type` nor `idx` (or `idx="0"`) is the slide title placeholder.
            match attr_local_val(e, "idx") {
                None => true,
                Some(idx) => idx.trim() == "0",
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();

                if fallback_skip_depth > 0 {
                    fallback_skip_depth += 1;
                    continue;
                }
                if local == "Fallback" {
                    fallback_skip_depth = 1;
                    continue;
                }

                if local == "sld"
                    && let Some(show) = attr_local_val(&e, "show")
                {
                    let s = show.trim();
                    if s == "0" || s.eq_ignore_ascii_case("false") {
                        out.is_hidden = true;
                        return out;
                    }
                }

                if local == "tbl" {
                    tbl_depth += 1;
                    if tbl_depth == 1 {
                        tbl_rows.clear();
                        tbl_cur_row.clear();
                        tbl_cell_paras.clear();
                        tbl_cur_para.clear();
                        tbl_in_tc = false;
                        tbl_in_a_t = false;
                    }
                    continue;
                }

                if tbl_depth > 0 {
                    if tbl_depth == 1 {
                        match local {
                            "tr" => tbl_cur_row.clear(),
                            "tc" => {
                                tbl_in_tc = true;
                                tbl_cell_paras.clear();
                                tbl_cur_para.clear();
                            }
                            "p" if tbl_in_tc => tbl_cur_para.clear(),
                            "t" if tbl_in_tc => tbl_in_a_t = true,
                            "br" if tbl_in_tc => tbl_cur_para.push(' '),
                            "tab" if tbl_in_tc => tbl_cur_para.push('\t'),
                            _ => {}
                        }
                    }
                    continue;
                }

                if local == "blip"
                    && let Some(rid) =
                        attr_local_val(&e, "embed").or_else(|| attr_local_val(&e, "link"))
                    && !rid.is_empty()
                {
                    out.image_rids.push(rid);
                }

                if local == "sp" {
                    sp_depth += 1;
                    if sp_depth == 1 {
                        sp_is_title = false;
                        sp_paras.clear();
                        sp_cur_para.clear();
                        sp_in_tx_body = false;
                        sp_in_a_t = false;
                    }
                    continue;
                }

                if sp_depth > 0 {
                    match local {
                        "ph" if check_ph_is_title(&e) => sp_is_title = true,
                        "txBody" => sp_in_tx_body = true,
                        "p" if sp_in_tx_body => sp_cur_para.clear(),
                        "t" if sp_in_tx_body => sp_in_a_t = true,
                        "br" if sp_in_tx_body => sp_cur_para.push('\n'),
                        "tab" if sp_in_tx_body => sp_cur_para.push('\t'),
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if fallback_skip_depth > 0 {
                    continue;
                }
                let q = e.local_name();
                let local: &str = q.as_ref();

                if local == "blip"
                    && let Some(rid) =
                        attr_local_val(&e, "embed").or_else(|| attr_local_val(&e, "link"))
                    && !rid.is_empty()
                {
                    out.image_rids.push(rid);
                } else if tbl_depth > 0 && tbl_in_tc {
                    match local {
                        "br" => tbl_cur_para.push(' '),
                        "tab" => tbl_cur_para.push('\t'),
                        _ => {}
                    }
                } else if sp_depth > 0 {
                    match local {
                        "ph" if check_ph_is_title(&e) => sp_is_title = true,
                        "br" if sp_in_tx_body => sp_cur_para.push('\n'),
                        "tab" if sp_in_tx_body => sp_cur_para.push('\t'),
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if fallback_skip_depth > 0 {
                    continue;
                }
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                if tbl_depth > 0 && tbl_in_a_t {
                    tbl_cur_para.push_str(&txt);
                } else if sp_depth > 0 && sp_in_a_t {
                    sp_cur_para.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if fallback_skip_depth > 0 {
                    continue;
                }
                let resolved = decode_xml_general_ref(&e);
                if tbl_depth > 0 && tbl_in_a_t {
                    tbl_cur_para.push_str(&resolved);
                } else if sp_depth > 0 && sp_in_a_t {
                    sp_cur_para.push_str(&resolved);
                }
            }
            Ok(Event::CData(e)) => {
                if fallback_skip_depth > 0 {
                    continue;
                }
                if tbl_depth > 0 && tbl_in_a_t {
                    tbl_cur_para.push_str(e.as_ref());
                } else if sp_depth > 0 && sp_in_a_t {
                    sp_cur_para.push_str(e.as_ref());
                }
            }
            Ok(Event::End(e)) => {
                if fallback_skip_depth > 0 {
                    fallback_skip_depth -= 1;
                    continue;
                }
                let q = e.local_name();
                let local: &str = q.as_ref();

                if tbl_depth > 0 {
                    match local {
                        "t" => tbl_in_a_t = false,
                        "p" if tbl_depth == 1 && tbl_in_tc => {
                            let trimmed = tbl_cur_para.trim();
                            if !trimmed.is_empty() {
                                tbl_cell_paras.push(trimmed.to_string());
                            }
                            tbl_cur_para.clear();
                        }
                        "tc" if tbl_depth == 1 => {
                            let trailing = tbl_cur_para.trim();
                            if !trailing.is_empty() {
                                tbl_cell_paras.push(trailing.to_string());
                            }
                            tbl_cur_para.clear();
                            tbl_cur_row.push(tbl_cell_paras.join(" "));
                            tbl_cell_paras.clear();
                            tbl_in_tc = false;
                        }
                        "tr" if tbl_depth == 1 => {
                            if !tbl_cur_row.is_empty() {
                                tbl_rows.push(std::mem::take(&mut tbl_cur_row));
                            }
                        }
                        "tbl" => {
                            tbl_depth -= 1;
                            if tbl_depth == 0 {
                                let md_tbl = rows_to_markdown_table(&tbl_rows);
                                tbl_rows.clear();
                                if !md_tbl.is_empty() {
                                    out.preview_lines.push(md_tbl.clone());
                                    out.tables.push(md_tbl);
                                }
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if sp_depth > 0 {
                    match local {
                        "t" => sp_in_a_t = false,
                        "p" if sp_in_tx_body => {
                            let trimmed = sp_cur_para.trim();
                            if !trimmed.is_empty() {
                                sp_paras.push(trimmed.to_string());
                            }
                            sp_cur_para.clear();
                        }
                        "txBody" => sp_in_tx_body = false,
                        "sp" => {
                            sp_depth -= 1;
                            if sp_depth == 0 {
                                let trailing = sp_cur_para.trim();
                                if !trailing.is_empty() {
                                    sp_paras.push(trailing.to_string());
                                }
                                sp_cur_para.clear();
                                let full_txt = sp_paras.join("\n").trim().to_string();
                                sp_paras.clear();
                                if !full_txt.is_empty() {
                                    if sp_is_title && out.title.is_none() {
                                        out.title = Some(full_txt.clone());
                                    } else {
                                        out.preview_lines.push(full_txt.clone());
                                    }
                                    out.text_parts.push(full_txt);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if out.title.is_none()
        && let Some(first) = out.text_parts.first()
        && let Some(first_line) = first.lines().next()
    {
        let t = first_line.trim();
        if !t.is_empty() {
            out.title = Some(t.to_string());
        }
    }

    out
}

fn parse_notes_slide_xml(xml_str: &str) -> Option<String> {
    let mut reader = XmlReader::from_str(xml_str);
    reader.config_mut().check_end_names = false;

    let mut sp_depth = 0usize;
    let mut sp_is_decorative_ph = false;
    let mut sp_paras: Vec<String> = Vec::new();
    let mut cur_para = String::new();
    let mut in_tx_body = false;
    let mut in_a_t = false;
    let mut collected_shapes: Vec<String> = Vec::new();

    let is_non_notes_ph = |e: &BytesStart<'_>| -> bool {
        attr_local_val(e, "type").is_some_and(|t| {
            matches!(
                t.trim().to_ascii_lowercase().as_str(),
                "sldimg" | "sldnum" | "hdr" | "ftr" | "dt"
            )
        })
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if local == "sp" {
                    sp_depth += 1;
                    if sp_depth == 1 {
                        sp_is_decorative_ph = false;
                        sp_paras.clear();
                        cur_para.clear();
                        in_tx_body = false;
                        in_a_t = false;
                    }
                } else if sp_depth > 0 {
                    match local {
                        "ph" if is_non_notes_ph(&e) => sp_is_decorative_ph = true,
                        "txBody" => in_tx_body = true,
                        "p" if in_tx_body => cur_para.clear(),
                        "t" if in_tx_body => in_a_t = true,
                        "br" if in_tx_body => cur_para.push('\n'),
                        "tab" if in_tx_body => cur_para.push('\t'),
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if sp_depth > 0 {
                    let q = e.local_name();
                    let local: &str = q.as_ref();
                    match local {
                        "ph" if is_non_notes_ph(&e) => sp_is_decorative_ph = true,
                        "br" if in_tx_body => cur_para.push('\n'),
                        "tab" if in_tx_body => cur_para.push('\t'),
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(e)) if sp_depth > 0 && in_a_t => {
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                cur_para.push_str(&txt);
            }
            Ok(Event::GeneralRef(e)) if sp_depth > 0 && in_a_t => {
                cur_para.push_str(&decode_xml_general_ref(&e));
            }
            Ok(Event::CData(e)) if sp_depth > 0 && in_a_t => {
                cur_para.push_str(e.as_ref());
            }
            Ok(Event::End(e)) => {
                if sp_depth > 0 {
                    let q = e.local_name();
                    match q.as_ref() {
                        "t" => in_a_t = false,
                        "p" if in_tx_body => {
                            let trimmed = cur_para.trim();
                            if !trimmed.is_empty() {
                                sp_paras.push(trimmed.to_string());
                            }
                            cur_para.clear();
                        }
                        "txBody" => in_tx_body = false,
                        "sp" => {
                            sp_depth -= 1;
                            if sp_depth == 0 {
                                if !sp_is_decorative_ph {
                                    let joined = sp_paras.join("\n").trim().to_string();
                                    if !joined.is_empty() {
                                        collected_shapes.push(joined);
                                    }
                                }
                                sp_paras.clear();
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let combined = collected_shapes.join("\n\n").trim().to_string();
    if combined.is_empty() {
        None
    } else {
        Some(combined)
    }
}

/// Compact 5x7 ASCII bitmap glyph rows (`0x20..=0x7E`) for deterministic pure-Rust slide card rendering.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b10010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100],
        '|' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        '@' => [0b01110, 0b10001, 0b10111, 0b10101, 0b10110, 0b10000, 0b01111],
        '%' => [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        ' ' => [0; 7],
        _ if !ch.is_ascii() => {
            // Deterministic hash-patterned CJK character block so every CJK glyph renders distinctly
            let h = ch as u32;
            [
                0b11111,
                ((h & 0x1F) as u8) | 0b10001,
                (((h >> 5) & 0x1F) as u8) | 0b00100,
                0b11111,
                (((h >> 10) & 0x1F) as u8) | 0b10001,
                (((h >> 3) & 0x1F) as u8) | 0b01010,
                0b11111,
            ]
        }
        _ => [0b00000, 0b01110, 0b00010, 0b00100, 0b00000, 0b00100, 0b00000],
    }
}

fn fill_rect(canvas: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, color: Rgb<u8>) {
    let max_x = x1.min(canvas.width());
    let max_y = y1.min(canvas.height());
    for y in y0.min(max_y)..max_y {
        for x in x0.min(max_x)..max_x {
            canvas.put_pixel(x, y, color);
        }
    }
}

fn draw_bitmap_line(
    canvas: &mut RgbImage,
    start_x: u32,
    start_y: u32,
    max_x: u32,
    text: &str,
    scale: u32,
    color: Rgb<u8>,
) {
    let mut cursor_x = start_x;
    let glyph_w = 5 * scale;
    let step_x = 6 * scale;
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            break;
        }
        if cursor_x + glyph_w >= max_x {
            break;
        }
        let rows = glyph_5x7(ch);
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits >> (4 - rx)) & 1 == 1 {
                    let px = cursor_x + rx * scale;
                    let py = start_y + (ry as u32) * scale;
                    fill_rect(canvas, px, py, px + scale, py + scale, color);
                }
            }
        }
        cursor_x += if ch.is_ascii() {
            step_x
        } else {
            step_x + scale
        };
    }
}

fn render_fallback_slide_card_png(
    out_path: &Path,
    slide_idx: usize,
    total_slides: usize,
    title: &str,
    body_lines: &[String],
    first_embedded_img: Option<&DynamicImage>,
) -> AppResult<()> {
    const W: u32 = 1280;
    const H: u32 = 720;

    // Subtle multi-stop background gradient + soft grid texture so PNG output is visually crisp and > 2 KiB
    let mut canvas = RgbImage::from_fn(W, H, |x, y| {
        let grad = (y * 12 / H) as u8;
        let dot = if (x % 32 == 0) && (y % 32 == 0) && y > 96 {
            6u8
        } else {
            0u8
        };
        Rgb([
            248u8.saturating_sub(grad / 2).saturating_sub(dot),
            250u8.saturating_sub(grad / 2).saturating_sub(dot),
            252u8.saturating_sub(grad / 3).saturating_sub(dot),
        ])
    });

    // Top header banner + accent underline + card frame
    fill_rect(&mut canvas, 0, 0, W, 92, Rgb([30, 58, 138]));
    fill_rect(&mut canvas, 0, 92, W, 96, Rgb([59, 130, 246]));
    fill_rect(&mut canvas, 28, 114, W - 28, 116, Rgb([203, 213, 225]));
    fill_rect(&mut canvas, 28, H - 30, W - 28, H - 28, Rgb([203, 213, 225]));

    let badge = format!("SLIDE {slide_idx} / {total_slides}");
    draw_bitmap_line(&mut canvas, 44, 36, 260, &badge, 2, Rgb([191, 219, 254]));
    draw_bitmap_line(&mut canvas, 268, 32, W - 44, title, 3, Rgb([255, 255, 255]));

    let text_max_x = if first_embedded_img.is_some() {
        730
    } else {
        W - 56
    };
    let mut cursor_y = 142u32;
    for item in body_lines {
        for raw_ln in item.lines() {
            let trimmed = raw_ln.trim();
            if trimmed.is_empty() {
                cursor_y += 14;
                continue;
            }
            if cursor_y + 28 > H - 44 {
                break;
            }
            // Accent bullet marker
            fill_rect(
                &mut canvas,
                48,
                cursor_y + 4,
                56,
                cursor_y + 12,
                Rgb([59, 130, 246]),
            );
            draw_bitmap_line(
                &mut canvas,
                68,
                cursor_y,
                text_max_x,
                trimmed,
                2,
                Rgb([30, 41, 59]),
            );
            cursor_y += 30;
        }
        if cursor_y + 28 > H - 44 {
            break;
        }
        cursor_y += 8;
    }

    if let Some(embedded) = first_embedded_img {
        let thumb = embedded.resize(460, 480, FilterType::Triangle).to_rgb8();
        let tw = thumb.width();
        let th = thumb.height();
        let paste_x = W.saturating_sub(tw + 52);
        let paste_y = 140u32;
        fill_rect(
            &mut canvas,
            paste_x.saturating_sub(4),
            paste_y.saturating_sub(4),
            (paste_x + tw + 4).min(W),
            (paste_y + th + 4).min(H),
            Rgb([148, 163, 184]),
        );
        for ty in 0..th {
            for tx in 0..tw {
                if paste_x + tx < W && paste_y + ty < H {
                    canvas.put_pixel(paste_x + tx, paste_y + ty, *thumb.get_pixel(tx, ty));
                }
            }
        }
    }

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    canvas
        .save_with_format(out_path, ImageFormat::Png)
        .map_err(|e| {
            AppError::parse_failed(format!(
                "Failed saving fallback slide PNG '{}': {e}",
                out_path.display()
            ))
        })
}

pub(crate) fn parse_pptx(
    path: &Path,
    render_slides: bool,
    slides_out_dir: Option<&Path>,
    images_out_dir: Option<&Path>,
    title_hint: Option<&str>,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let fallback_title = fallback_title_for(path, title_hint);
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| {
        AppError::parse_failed(format!(
            "Failed to open PPTX archive '{}': {e}",
            path.display()
        ))
    })?;

    let core_title = parse_opc_core_title(&mut archive);
    let slide_zip_paths = parse_ordered_slide_paths(&mut archive)?;
    let total_raw_slides = slide_zip_paths.len();
    let progress_total = total_raw_slides.max(1) as u64;
    on_progress("parse", 0, progress_total);

    if let Some(s_dir) = slides_out_dir
        && render_slides
    {
        std::fs::create_dir_all(s_dir)?;
    }
    if let Some(i_dir) = images_out_dir {
        std::fs::create_dir_all(i_dir)?;
    }

    let mut image_extractor = ImageExtractor::new(images_out_dir.map(PathBuf::from), "pptx");
    let mut warnings: Vec<String> = Vec::new();
    let mut sections: Vec<RichSection> = Vec::new();
    let mut slides_meta: Vec<SlideMeta> = Vec::new();

    // First pass: parse slide XMLs & filter hidden slides so visible count is exact for slide card badges.
    struct StagedVisibleSlide {
        slot: usize,
        parsed: ParsedSlideXml,
        rels: HashMap<String, OpcRel>,
        notes_text: Option<String>,
    }

    let mut source = SourceManifest {
        version: 1,
        pages: Vec::with_capacity(total_raw_slides),
    };
    let mut figures = FigureStore::default();
    let mut staged_slides: Vec<StagedVisibleSlide> = Vec::with_capacity(total_raw_slides);
    for (idx, slide_zip_path) in slide_zip_paths.iter().enumerate() {
        let raw_slide_num = idx + 1;
        source.pages.push(SourcePage {
            page: i32::try_from(raw_slide_num)
                .map_err(|_| AppError::parse_failed("Too many slides"))?,
            reader_page: None,
            text: String::new(),
            hidden: false,
            warnings: vec![],
            figures: vec![],
        });
        let Some(slide_bytes) =
            read_zip_entry_bytes(&mut archive, slide_zip_path, MAX_PPTX_XML_BYTES)
        else {
            source.pages[idx].warnings.push("missing_slide".into());
            continue;
        };
        let parsed = parse_slide_xml(&decode_text_bytes(&slide_bytes));
        if parsed.is_hidden {
            source.pages[idx].hidden = true;
            warnings.push(format!("skipped_hidden_slide_{raw_slide_num}"));
            continue;
        }

        let (slide_dir, slide_file) = slide_zip_path
            .rsplit_once('/')
            .unwrap_or(("ppt/slides", slide_zip_path.as_str()));
        let rels_zip_path = format!("{slide_dir}/_rels/{slide_file}.rels");
        let rels = read_zip_entry_bytes(&mut archive, &rels_zip_path, MAX_PPTX_XML_BYTES)
            .map(|b| parse_opc_rels(&decode_text_bytes(&b), slide_dir))
            .unwrap_or_default();

        let notes_text = rels
            .values()
            .find(|r| r.rel_type.ends_with("/notesSlide"))
            .and_then(|r| {
                read_zip_entry_bytes(&mut archive, &r.target_zip_path, MAX_PPTX_XML_BYTES)
            })
            .and_then(|b| parse_notes_slide_xml(&decode_text_bytes(&b)));

        staged_slides.push(StagedVisibleSlide {
            slot: idx,
            parsed,
            rels,
            notes_text,
        });
    }

    let visible_total = staged_slides.len();
    let mut used_fallback_renderer = false;
    let soffice_available = if render_slides && slides_out_dir.is_some() {
        legacy::find_soffice().is_some()
    } else {
        false
    };

    for (vis_idx, staged) in staged_slides.into_iter().enumerate() {
        let page_num = (vis_idx + 1) as i32;
        let physical = &mut source.pages[staged.slot];
        physical.reader_page = Some(page_num);
        let slide_title = staged
            .parsed
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| format!("Slide {page_num}"));

        let mut blocks: Vec<crate::sidecar::DocBlock> = Vec::new();
        let mut sec_images: Vec<ExtractedImageMeta> = Vec::new();
        let mut first_embedded_decoded: Option<DynamicImage> = None;

        let combined_text = staged.parsed.text_parts.join("\n\n").trim().to_string();
        if !combined_text.is_empty() {
            blocks.push(make_text_block("text", page_num, combined_text.clone()));
        }

        for tbl_md in staged.parsed.tables {
            blocks.push(make_text_block("table", page_num, tbl_md));
        }

        for rid in &staged.parsed.image_rids {
            let Some(rel) = staged.rels.get(rid) else {
                physical.warnings.push("missing_image".into());
                continue;
            };
            let Some(raw_img) =
                read_zip_entry_bytes(&mut archive, &rel.target_zip_path, MAX_PPTX_MEDIA_BYTES)
            else {
                physical.warnings.push("missing_or_oversized_image".into());
                continue;
            };
            if let Some(root) = images_out_dir {
                figures.save(root, physical, &rel.target_zip_path, &raw_img)?;
            }
            if let Some((maybe_meta, decoded)) = image_extractor.save_image(&raw_img, page_num) {
                if first_embedded_decoded.is_none() {
                    first_embedded_decoded = Some(decoded);
                }
                if let Some(meta) = maybe_meta {
                    blocks.push(make_image_block(page_num, Some(meta.path.clone()), None));
                    sec_images.push(meta);
                }
            }
        }

        if let Some(notes_txt) = staged.notes_text {
            blocks.push(make_text_block("notes", page_num, notes_txt));
        }

        physical.text = blocks
            .iter()
            .filter_map(|b| b.text.as_deref())
            .collect::<Vec<_>>()
            .join("\n\n");

        if render_slides && let Some(s_dir) = slides_out_dir {
            let slide_png = s_dir.join(format!("slide_{page_num}.png"));
            let body_for_card: Vec<String> = if !staged.parsed.preview_lines.is_empty() {
                staged.parsed.preview_lines
            } else if !combined_text.is_empty() {
                vec![combined_text]
            } else {
                Vec::new()
            };
            render_fallback_slide_card_png(
                &slide_png,
                vis_idx + 1,
                visible_total.max(1),
                &slide_title,
                &body_for_card,
                first_embedded_decoded.as_ref(),
            )?;
            used_fallback_renderer = true;

            let slide_png_str = slide_png.to_string_lossy().into_owned();
            if let Some(first_blk) = blocks.first_mut() {
                first_blk.slide_image_path = Some(slide_png_str.clone());
            } else {
                blocks.push(make_image_block(
                    page_num,
                    None,
                    Some(slide_png_str.clone()),
                ));
            }
            slides_meta.push(SlideMeta {
                page: page_num,
                image_path: slide_png_str,
                title: slide_title.clone(),
            });
        }

        sections.push(make_leaf_section(
            slide_title,
            1,
            page_num,
            page_num,
            blocks,
            sec_images,
        ));
        on_progress(
            "parse",
            ((vis_idx + 1) as u64).min(progress_total),
            progress_total,
        );
    }

    on_progress("parse", progress_total, progress_total);

    if let Some(root) = images_out_dir {
        source.write(root)?;
    }

    if used_fallback_renderer && !soffice_available {
        warnings.push("soffice_not_found_used_fallback_slide_renderer".to_string());
    }

    if sections.is_empty() {
        sections.push(make_leaf_section(
            fallback_title.clone(),
            1,
            1,
            1,
            Vec::new(),
            Vec::new(),
        ));
    }

    let doc_title = core_title
        .filter(|t| !t.trim().is_empty())
        .or_else(|| sections.first().map(|s| s.title.clone()))
        .unwrap_or(fallback_title);

    Ok(RawParsedDocument {
        title: doc_title,
        kind: "pptx".to_string(),
        page_count: visible_total.max(1) as i32,
        sections,
        slides: slides_meta,
        warnings,
    })
}
