use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use quick_xml::Reader as XmlReader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

use crate::error::{AppError, AppResult};

use super::{
    ExtractedImageMeta, FlatSectionItem, ImageExtractor, ParseProgressFn, RawParsedDocument,
    build_nested_sections, decode_text_bytes, decode_xml_general_ref, fallback_title_for,
    make_image_block, make_text_block, parse_opc_core_title, read_zip_entry_bytes,
    resolve_zip_rel_path, rows_to_markdown_table,
};

const MAX_XML_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_MEDIA_ENTRY_BYTES: usize = 32 * 1024 * 1024;
const CHARS_PER_DOCX_PAGE: usize = 1800;

fn attr_local_val(e: &BytesStart<'_>, wanted_local: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        let key_q = attr.key.local_name();
        let key_local: &str = key_q.as_ref();
        if key_local.eq_ignore_ascii_case(wanted_local)
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            return Some(val.into_owned());
        }
    }
    None
}

fn heading_level_from_style_label(label: &str) -> Option<i32> {
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "title" || trimmed == "标题" {
        return Some(1);
    }
    if let Some(rest) = lower.strip_prefix("heading") {
        let num_str = rest.trim();
        if let Ok(n) = num_str.parse::<i32>()
            && (1..=6).contains(&n)
        {
            return Some(n);
        }
    }
    if let Some(rest) = trimmed.strip_prefix("标题") {
        let num_str = rest.trim();
        if let Ok(n) = num_str.parse::<i32>()
            && (1..=6).contains(&n)
        {
            return Some(n);
        }
    }
    None
}

fn parse_docx_styles(xml_str: &str) -> HashMap<String, i32> {
    let mut direct_levels: HashMap<String, i32> = HashMap::new();
    let mut based_on: HashMap<String, String> = HashMap::new();

    let mut reader = XmlReader::from_str(xml_str);
    reader.config_mut().check_end_names = false;

    let mut cur_style_id: Option<String> = None;
    let mut cur_level: Option<i32> = None;
    let mut cur_parent: Option<String> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if local == "style" {
                    cur_style_id = attr_local_val(&e, "styleId");
                    cur_level = cur_style_id
                        .as_deref()
                        .and_then(heading_level_from_style_label);
                    cur_parent = None;
                } else if cur_style_id.is_some() {
                    if local == "name" {
                        if let Some(val) = attr_local_val(&e, "val")
                            && let Some(lvl) = heading_level_from_style_label(&val)
                        {
                            cur_level = Some(lvl);
                        }
                    } else if local == "outlineLvl" {
                        if let Some(val) = attr_local_val(&e, "val")
                            && let Ok(n) = val.trim().parse::<i32>()
                            && (0..=5).contains(&n)
                        {
                            cur_level = Some(n + 1);
                        }
                    } else if local == "basedOn" {
                        cur_parent = attr_local_val(&e, "val");
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                let q = e.local_name();
                let local: &str = q.as_ref();
                if cur_style_id.is_some() {
                    if local == "name" {
                        if let Some(val) = attr_local_val(&e, "val")
                            && let Some(lvl) = heading_level_from_style_label(&val)
                        {
                            cur_level = Some(lvl);
                        }
                    } else if local == "outlineLvl" {
                        if let Some(val) = attr_local_val(&e, "val")
                            && let Ok(n) = val.trim().parse::<i32>()
                            && (0..=5).contains(&n)
                        {
                            cur_level = Some(n + 1);
                        }
                    } else if local == "basedOn" {
                        cur_parent = attr_local_val(&e, "val");
                    }
                }
            }
            Ok(Event::End(e)) => {
                let q = e.local_name();
                if q.as_ref() == "style"
                    && let Some(sid) = cur_style_id.take()
                {
                    if let Some(lvl) = cur_level.take() {
                        direct_levels.insert(sid.clone(), lvl);
                    }
                    if let Some(parent) = cur_parent.take() {
                        based_on.insert(sid, parent);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    // Propagate inherited heading levels through `w:basedOn` chains (bounded to 8 hops).
    for (sid, parent_start) in &based_on {
        if direct_levels.contains_key(sid) {
            continue;
        }
        let mut cursor = parent_start.as_str();
        for _ in 0..8 {
            if let Some(&lvl) = direct_levels.get(cursor) {
                direct_levels.insert(sid.clone(), lvl);
                break;
            }
            if let Some(next_p) = based_on.get(cursor) {
                cursor = next_p.as_str();
            } else {
                break;
            }
        }
    }

    direct_levels
}

fn parse_docx_rels(xml_str: &str) -> HashMap<String, String> {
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
                        && let Some(resolved) = resolve_zip_rel_path("word", &target)
                    {
                        map.insert(id, resolved);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

fn resolve_style_heading(style_id: &str, style_map: &HashMap<String, i32>) -> Option<i32> {
    style_map
        .get(style_id)
        .copied()
        .or_else(|| heading_level_from_style_label(style_id))
}

fn collect_blip_or_imagedata_rid(local_tag: &str, e: &BytesStart<'_>, out: &mut Vec<String>) {
    if local_tag == "blip" {
        if let Some(rid) = attr_local_val(e, "embed").or_else(|| attr_local_val(e, "link"))
            && !rid.is_empty()
        {
            out.push(rid);
        }
    } else if local_tag == "imagedata"
        && let Some(rid) = attr_local_val(e, "id")
        && !rid.is_empty()
    {
        out.push(rid);
    }
}

pub(crate) fn parse_docx(
    path: &Path,
    images_out_dir: Option<&Path>,
    title_hint: Option<&str>,
    on_progress: ParseProgressFn<'_>,
) -> AppResult<RawParsedDocument> {
    let fallback_title = fallback_title_for(path, title_hint);
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| {
        AppError::parse_failed(format!(
            "Failed to open DOCX archive '{}': {e}",
            path.display()
        ))
    })?;

    let core_title = parse_opc_core_title(&mut archive);
    let doc_title = core_title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| fallback_title.clone());

    let style_map = read_zip_entry_bytes(&mut archive, "word/styles.xml", MAX_XML_ENTRY_BYTES)
        .map(|b| parse_docx_styles(&decode_text_bytes(&b)))
        .unwrap_or_default();

    let rels_map = read_zip_entry_bytes(
        &mut archive,
        "word/_rels/document.xml.rels",
        MAX_XML_ENTRY_BYTES,
    )
    .map(|b| parse_docx_rels(&decode_text_bytes(&b)))
    .unwrap_or_default();

    let doc_xml_bytes =
        read_zip_entry_bytes(&mut archive, "word/document.xml", MAX_XML_ENTRY_BYTES).ok_or_else(
            || {
                AppError::parse_failed(format!(
                    "Invalid DOCX '{}': missing word/document.xml",
                    path.display()
                ))
            },
        )?;
    let doc_xml = decode_text_bytes(&doc_xml_bytes);

    on_progress("parse", 0, 1);

    let mut image_extractor = ImageExtractor::new(images_out_dir.map(PathBuf::from), "docx");
    let mut flat_items: Vec<FlatSectionItem> = Vec::new();
    let mut cur_level = 1i32;
    let mut cur_title = doc_title.clone();
    let mut cur_page_start = 1i32;
    let mut cur_blocks = Vec::new();
    let mut cur_images: Vec<ExtractedImageMeta> = Vec::new();
    let mut has_active_section = false;
    let mut current_page = 1i32;
    let mut chars_on_page = 0usize;

    let mut extract_rids_into_current = |rids: &[String],
                                         page: i32,
                                         blocks: &mut Vec<crate::sidecar::DocBlock>,
                                         imgs: &mut Vec<ExtractedImageMeta>,
                                         active: &mut bool| {
        if images_out_dir.is_none() || rids.is_empty() {
            return;
        }
        for rid in rids {
            let Some(zip_target) = rels_map.get(rid) else {
                continue;
            };
            let Some(raw_img) =
                read_zip_entry_bytes(&mut archive, zip_target, MAX_MEDIA_ENTRY_BYTES)
            else {
                continue;
            };
            if let Some((Some(meta), _)) = image_extractor.save_image(&raw_img, page) {
                blocks.push(make_image_block(page, Some(meta.path.clone()), None));
                imgs.push(meta);
                *active = true;
            }
        }
    };

    let mut reader = XmlReader::from_str(&doc_xml);
    reader.config_mut().check_end_names = false;

    let mut in_body = false;
    let mut fallback_skip_depth = 0usize;

    // Top-level paragraph tracking (outside tables)
    let mut para_depth = 0usize;
    let mut in_p_pr = false;
    let mut p_style: Option<String> = None;
    let mut p_outline_lvl: Option<i32> = None;
    let mut p_page_break = false;
    let mut p_text = String::new();
    let mut p_rids: Vec<String> = Vec::new();
    let mut in_w_t = false;

    // Top-level table tracking
    let mut table_depth = 0usize;
    let mut tbl_rows: Vec<Vec<String>> = Vec::new();
    let mut tbl_cur_row: Vec<String> = Vec::new();
    let mut tbl_cell_paras: Vec<String> = Vec::new();
    let mut tbl_cur_para = String::new();
    let mut tbl_in_cell = false;
    let mut tbl_in_t = false;
    let mut tbl_rids: Vec<String> = Vec::new();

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
                if local == "body" {
                    in_body = true;
                    continue;
                }
                if !in_body {
                    continue;
                }

                if local == "tbl" {
                    table_depth += 1;
                    if table_depth == 1 {
                        tbl_rows.clear();
                        tbl_cur_row.clear();
                        tbl_cell_paras.clear();
                        tbl_cur_para.clear();
                        tbl_in_cell = false;
                        tbl_in_t = false;
                        tbl_rids.clear();
                    }
                    continue;
                }

                if table_depth > 0 {
                    collect_blip_or_imagedata_rid(local, &e, &mut tbl_rids);
                    if table_depth == 1 {
                        match local {
                            "tr" => tbl_cur_row.clear(),
                            "tc" => {
                                tbl_in_cell = true;
                                tbl_cell_paras.clear();
                                tbl_cur_para.clear();
                            }
                            "p" if tbl_in_cell => tbl_cur_para.clear(),
                            "t" if tbl_in_cell => tbl_in_t = true,
                            "tab" if tbl_in_cell => tbl_cur_para.push('\t'),
                            "br" | "cr" if tbl_in_cell => tbl_cur_para.push(' '),
                            _ => {}
                        }
                    } else if tbl_in_cell && local == "t" {
                        tbl_in_t = true;
                    }
                    continue;
                }

                if local == "p" {
                    para_depth += 1;
                    if para_depth == 1 {
                        in_p_pr = false;
                        p_style = None;
                        p_outline_lvl = None;
                        p_page_break = false;
                        p_text.clear();
                        p_rids.clear();
                        in_w_t = false;
                    }
                    continue;
                }

                if para_depth > 0 {
                    collect_blip_or_imagedata_rid(local, &e, &mut p_rids);
                    match local {
                        "pPr" if para_depth == 1 => in_p_pr = true,
                        "pStyle" if in_p_pr => p_style = attr_local_val(&e, "val"),
                        "outlineLvl" if in_p_pr => {
                            if let Some(val) = attr_local_val(&e, "val")
                                && let Ok(n) = val.trim().parse::<i32>()
                                && (0..=5).contains(&n)
                            {
                                p_outline_lvl = Some(n + 1);
                            }
                        }
                        "pageBreakBefore" if in_p_pr => {
                            let disabled = attr_local_val(&e, "val")
                                .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"));
                            if !disabled {
                                p_page_break = true;
                            }
                        }
                        "lastRenderedPageBreak" => p_page_break = true,
                        "br" => {
                            if attr_local_val(&e, "type")
                                .is_some_and(|t| t.eq_ignore_ascii_case("page"))
                            {
                                p_page_break = true;
                            } else {
                                p_text.push('\n');
                            }
                        }
                        "cr" => p_text.push('\n'),
                        "tab" => p_text.push('\t'),
                        "t" => in_w_t = true,
                        _ => {}
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if fallback_skip_depth > 0 || !in_body {
                    continue;
                }
                let q = e.local_name();
                let local: &str = q.as_ref();

                if table_depth > 0 {
                    collect_blip_or_imagedata_rid(local, &e, &mut tbl_rids);
                    if tbl_in_cell {
                        match local {
                            "tab" => tbl_cur_para.push('\t'),
                            "br" | "cr" => tbl_cur_para.push(' '),
                            _ => {}
                        }
                    }
                    continue;
                }

                if para_depth > 0 {
                    collect_blip_or_imagedata_rid(local, &e, &mut p_rids);
                    match local {
                        "pStyle" if in_p_pr => p_style = attr_local_val(&e, "val"),
                        "outlineLvl" if in_p_pr => {
                            if let Some(val) = attr_local_val(&e, "val")
                                && let Ok(n) = val.trim().parse::<i32>()
                                && (0..=5).contains(&n)
                            {
                                p_outline_lvl = Some(n + 1);
                            }
                        }
                        "pageBreakBefore" if in_p_pr => {
                            let disabled = attr_local_val(&e, "val")
                                .is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"));
                            if !disabled {
                                p_page_break = true;
                            }
                        }
                        "lastRenderedPageBreak" => p_page_break = true,
                        "br" => {
                            if attr_local_val(&e, "type")
                                .is_some_and(|t| t.eq_ignore_ascii_case("page"))
                            {
                                p_page_break = true;
                            } else {
                                p_text.push('\n');
                            }
                        }
                        "cr" => p_text.push('\n'),
                        "tab" => p_text.push('\t'),
                        _ => {}
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if fallback_skip_depth > 0 || !in_body {
                    continue;
                }
                let txt = quick_xml::escape::unescape(e.as_ref())
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| e.as_ref().to_string());
                if table_depth > 0 && tbl_in_t {
                    tbl_cur_para.push_str(&txt);
                } else if para_depth > 0 && in_w_t {
                    p_text.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if fallback_skip_depth > 0 || !in_body {
                    continue;
                }
                let resolved = decode_xml_general_ref(&e);
                if table_depth > 0 && tbl_in_t {
                    tbl_cur_para.push_str(&resolved);
                } else if para_depth > 0 && in_w_t {
                    p_text.push_str(&resolved);
                }
            }
            Ok(Event::CData(e)) => {
                if fallback_skip_depth > 0 || !in_body {
                    continue;
                }
                if table_depth > 0 && tbl_in_t {
                    tbl_cur_para.push_str(e.as_ref());
                } else if para_depth > 0 && in_w_t {
                    p_text.push_str(e.as_ref());
                }
            }
            Ok(Event::End(e)) => {
                if fallback_skip_depth > 0 {
                    fallback_skip_depth -= 1;
                    continue;
                }
                let q = e.local_name();
                let local: &str = q.as_ref();

                if local == "body" {
                    in_body = false;
                    continue;
                }
                if !in_body {
                    continue;
                }

                if table_depth > 0 {
                    match local {
                        "t" => tbl_in_t = false,
                        "p" if table_depth == 1 && tbl_in_cell => {
                            let trimmed = tbl_cur_para.trim();
                            if !trimmed.is_empty() {
                                tbl_cell_paras.push(trimmed.to_string());
                            }
                            tbl_cur_para.clear();
                        }
                        "tc" if table_depth == 1 => {
                            let trailing = tbl_cur_para.trim();
                            if !trailing.is_empty() {
                                tbl_cell_paras.push(trailing.to_string());
                            }
                            tbl_cur_para.clear();
                            let cell_txt = tbl_cell_paras.join(" ");
                            tbl_cell_paras.clear();
                            tbl_cur_row.push(cell_txt);
                            tbl_in_cell = false;
                        }
                        "tr" if table_depth == 1 => {
                            if !tbl_cur_row.is_empty() {
                                tbl_rows.push(std::mem::take(&mut tbl_cur_row));
                            }
                        }
                        "tbl" => {
                            table_depth -= 1;
                            if table_depth == 0 {
                                let md_tbl = rows_to_markdown_table(&tbl_rows);
                                tbl_rows.clear();
                                if !md_tbl.is_empty() {
                                    chars_on_page += md_tbl.chars().count();
                                    cur_blocks.push(make_text_block("table", current_page, md_tbl));
                                    has_active_section = true;
                                }
                                extract_rids_into_current(
                                    &tbl_rids,
                                    current_page,
                                    &mut cur_blocks,
                                    &mut cur_images,
                                    &mut has_active_section,
                                );
                                tbl_rids.clear();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                if para_depth > 0 {
                    match local {
                        "t" => in_w_t = false,
                        "pPr" if para_depth == 1 => in_p_pr = false,
                        "p" => {
                            para_depth -= 1;
                            if para_depth == 0 {
                                if p_page_break && chars_on_page > 0 {
                                    current_page += 1;
                                    chars_on_page = 0;
                                }
                                let trimmed = p_text.trim();
                                if !trimmed.is_empty() {
                                    let heading_lvl = p_outline_lvl.or_else(|| {
                                        p_style
                                            .as_deref()
                                            .and_then(|s| resolve_style_heading(s, &style_map))
                                    });
                                    if let Some(lvl) = heading_lvl {
                                        if has_active_section
                                            || !cur_blocks.is_empty()
                                            || !cur_images.is_empty()
                                        {
                                            flat_items.push(FlatSectionItem {
                                                level: cur_level,
                                                title: cur_title.clone(),
                                                page_start: cur_page_start,
                                                page_end: current_page,
                                                blocks: std::mem::take(&mut cur_blocks),
                                                images: std::mem::take(&mut cur_images),
                                            });
                                        }
                                        cur_level = lvl;
                                        cur_title = trimmed.to_string();
                                        cur_page_start = current_page;
                                        has_active_section = true;
                                    } else {
                                        cur_blocks.push(make_text_block(
                                            "text",
                                            current_page,
                                            trimmed.to_string(),
                                        ));
                                        has_active_section = true;
                                    }
                                    chars_on_page += trimmed.chars().count();
                                    if chars_on_page >= CHARS_PER_DOCX_PAGE {
                                        current_page += 1;
                                        chars_on_page = 0;
                                    }
                                }
                                extract_rids_into_current(
                                    &p_rids,
                                    current_page,
                                    &mut cur_blocks,
                                    &mut cur_images,
                                    &mut has_active_section,
                                );
                                p_rids.clear();
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(AppError::parse_failed(format!(
                    "Malformed word/document.xml in '{}': {err}",
                    path.display()
                )));
            }
            _ => {}
        }
    }

    if has_active_section || !cur_blocks.is_empty() || !cur_images.is_empty() {
        flat_items.push(FlatSectionItem {
            level: cur_level,
            title: cur_title,
            page_start: cur_page_start,
            page_end: current_page,
            blocks: cur_blocks,
            images: cur_images,
        });
    }

    let sections = build_nested_sections(flat_items, &doc_title);
    on_progress("parse", 1, 1);

    Ok(RawParsedDocument {
        title: doc_title,
        kind: "docx".to_string(),
        page_count: current_page.max(1),
        sections,
        slides: Vec::new(),
        warnings: Vec::new(),
    })
}
