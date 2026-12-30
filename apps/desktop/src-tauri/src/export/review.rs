//! Resolve references while each artifact still owns its metadata and output language.
use crate::materials::review_source::{ImageReq, image_descriptor, read_image};
use crate::review_contract::{ReviewCoverageState, ReviewMeta, ReviewRef, ReviewRefState};
use crate::state::AppState;
use crate::tasks::ArtifactDetail;
use pulldown_cmark::{Event, Parser, Tag};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

pub(super) struct Rendered {
    pub markdown: String,
    pub missing: usize,
}

pub(super) fn warn_missing(warnings: &mut Vec<String>, count: usize, lang: &str) {
    if count > 0 {
        warnings.push(if lang.starts_with("zh") {
            format!("缺失图片：{count}")
        } else {
            format!("Missing figures: {count}")
        });
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceBlock {
    keys: Vec<String>,
}

impl SourceBlock {
    fn read(body: &str, refs: &HashMap<&str, &ReviewRef>) -> Option<Self> {
        serde_json::from_str::<Self>(body)
            .ok()
            .filter(|b| !b.keys.is_empty() && b.keys.iter().all(|k| refs.contains_key(k.as_str())))
    }
}

mod slides;
pub(super) use slides::Budget;

enum PrintFigure {
    Illustration(String),
    Decoration,
}

// Keep original pixels accessible in the source browser. Suppress only the
// smooth fills behind headings, never a one-pixel wire or overbar.
fn horizontal_fill(image: &image::DynamicImage) -> bool {
    use image::GenericImageView;
    let (w, h) = image.dimensions();
    if !(12..=96).contains(&h) || w < 6 * h {
        return false;
    }
    let mut previous = image.get_pixel(0, 0);
    let mut changes = 0;
    for y in 0..h {
        let color = image.get_pixel(0, y);
        if color.0[3] != 255
            || (0..3).any(|c| previous.0[c].abs_diff(color.0[c]) > 20)
            || (1..w).any(|x| image.get_pixel(x, y) != color)
        {
            return false;
        }
        changes += u32::from(color != previous);
        previous = color;
    }
    changes >= h / 2
}

// A legacy PDF may have stored the bare black color plane of an image mask.
// Only suppress empty planes or frequent slide furniture in printed output.
// A thin line on a transparent background is enough to keep the figure.
fn is_page_decoration(image: &image::DynamicImage, repeated: bool) -> bool {
    use image::GenericImageView;

    let (w, h) = image.dimensions();
    if repeated && ((h <= 48 && w >= 16 * h) || (12..=48).contains(&w) && (12..=48).contains(&h)) {
        return true;
    }
    if horizontal_fill(image) {
        return true;
    }
    let shadow = repeated && h <= 96 && w >= 4 * h;
    let first = image.get_pixel(0, 0).0;
    let solid = matches!(first, [0, 0, 0, 255] | [255, 255, 255, 255]);
    if !solid && first[3] != 0 && !shadow {
        return false;
    }
    image.pixels().all(|(_, _, rgba)| {
        let pixel = rgba.0;
        if solid {
            pixel == first
        } else {
            pixel[3] == 0 || (shadow && pixel[3] < 110 && pixel[..3] == [0; 3])
        }
    })
}

fn original_image(state: &AppState, reference: &ReviewRef, repeated: bool) -> Option<PrintFigure> {
    let req = ImageReq {
        material_id: reference.material_id.clone(),
        revision: reference.revision.clone(),
        image_id: reference.image_id.clone()?,
    };
    let (descriptor, repeated) = {
        let db = state.db_read().ok()?;
        let descriptor = image_descriptor(&db, req).ok()?;
        // Also identify a recurring slide bullet when exporting only one page.
        // Figure numbering remains strictly local to this publication.
        let repeated = repeated
            || db
                .query_row(
                    "SELECT count(DISTINCT page)>=4 FROM rs_page_image
             WHERE material_id=?1 AND revision=?2 AND image_id=?3 AND role='embedded'",
                    rusqlite::params![
                        reference.material_id,
                        reference.revision,
                        reference.image_id
                    ],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap_or(false);
        (descriptor, repeated)
    };
    // No database lock during file access or image decoding. Never use a path from Markdown.
    let image = read_image(&state.data_dir, &descriptor).ok()?;
    let mut decoration = false;
    let uri = super::image_util::inspect_raster_uri(&image.data_uri, |raster| {
        decoration = is_page_decoration(raster, repeated);
    })
    .ok()?;
    Some(if decoration {
        PrintFigure::Decoration
    } else {
        PrintFigure::Illustration(uri)
    })
}

fn source_label(title: &str, page: i32, zh: bool) -> String {
    // Keep punctuation literal, including underscores, brackets and citation lookalikes.
    let title = title.replace(char::is_control, " ");
    let longest = title.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let title = format!("{fence} {title} {fence}");
    if zh {
        format!("{title} · 第 {page} 页")
    } else {
        format!("{title} · p. {page}")
    }
}

type Figure<'a> = (&'a str, &'a str, &'a str);

fn figure(r: &ReviewRef) -> Option<Figure<'_>> {
    Some((&r.material_id, &r.revision, r.image_id.as_deref()?))
}

#[derive(Default)]
struct PublishedSources<'a> {
    titles: HashMap<&'a str, &'a str>,
    pages: HashSet<(&'a str, i32)>,
    frequent: HashSet<Figure<'a>>,
    sheets: slides::Sheets<'a>,
    omitted: HashSet<Figure<'a>>,
    numbers: HashMap<Figure<'a>, usize>,
}

impl<'a> PublishedSources<'a> {
    fn new(refs: &HashMap<&str, &'a ReviewRef>) -> Self {
        // Repeated slide elements can otherwise dwarf the course itself. Never
        // merge across artifacts, material revisions or merely similar pixels.
        let mut occurrences = HashMap::new();
        for r in refs.values().copied() {
            if let Some(key) = figure(r) {
                occurrences
                    .entry(key)
                    .or_insert_with(HashSet::new)
                    .insert(r.page);
            }
        }
        let frequent = occurrences
            .into_iter()
            .filter_map(|(key, pages)| (pages.len() >= 4).then_some(key))
            .collect();
        Self {
            frequent,
            ..Default::default()
        }
    }
}

fn grouped_pages<'a>(
    keys: &[String],
    refs: &HashMap<&str, &'a ReviewRef>,
) -> Vec<Vec<&'a ReviewRef>> {
    let mut order = HashMap::new();
    let mut pages: Vec<Vec<&ReviewRef>> = Vec::new();
    for key in keys {
        let r = refs[key.as_str()];
        let i = order
            .entry((&r.material_id, &r.revision, r.page))
            .or_insert_with(|| {
                pages.push(Vec::new());
                pages.len() - 1
            });
        pages[*i].push(r);
    }
    pages
}

// Unreadable pages have coverage but no reference. Partial pages may also
// have no usable text, or their reference may not occur in the body.
fn append_gaps(
    markdown: &mut String,
    meta: &ReviewMeta,
    shown: &PublishedSources<'_>,
    include: bool,
    zh: bool,
) {
    let mut ordinals = HashMap::new();
    for part in &meta.parts {
        let n = ordinals.len() + 1;
        ordinals.entry(part.range.material_id.as_str()).or_insert(n);
    }
    for (state, label) in [
        (
            ReviewCoverageState::Partial,
            if zh {
                "图文待核对"
            } else {
                "Needs checking"
            },
        ),
        (
            ReviewCoverageState::Unreadable,
            if zh {
                "页面未识别"
            } else {
                "Unreadable page"
            },
        ),
    ] {
        let gaps = meta.coverage.iter().filter(|p| {
            p.state == state && !shown.pages.contains(&(p.material_id.as_str(), p.page))
        });
        if !include {
            let count = gaps.count();
            if count > 0 {
                markdown.push_str(&format!("\n\n{label} × {count}"));
            }
            continue;
        }
        for p in gaps {
            let id = p.material_id.as_str();
            let title = match shown.titles.get(id) {
                Some(name) => source_label(name, p.page, zh),
                None => {
                    let n = ordinals[id];
                    let fallback = if zh {
                        format!("资料 {n}")
                    } else {
                        format!("Source {n}")
                    };
                    source_label(&fallback, p.page, zh)
                }
            };
            markdown.push_str(&format!("\n\n{title} · {label}"));
        }
    }
}

fn source_text<'a>(
    state: &AppState,
    body: &str,
    refs: &HashMap<&str, &'a ReviewRef>,
    shown: &mut PublishedSources<'a>,
    include: bool,
    zh: bool,
    missing: &mut usize,
) -> String {
    let label = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let Some(block) = SourceBlock::read(body, refs) else {
        return label("来源不可用", "Source unavailable").into();
    };
    let mut lines = Vec::new();
    for group in grouped_pages(&block.keys, refs) {
        let first = group[0];
        shown.pages.insert((&first.material_id, first.page));
        shown
            .titles
            .insert(&first.material_id, &first.material_title);
        let mut caption = Vec::new();
        if include {
            caption.push(source_label(&first.material_title, first.page, zh));
        }
        if group.iter().any(|r| r.state == ReviewRefState::Unreadable) {
            caption.push(label("页面未识别", "Unreadable page").into());
        } else if group.iter().any(|r| r.state == ReviewRefState::Partial) {
            caption.push(label("图文待核对", "Needs checking").into());
        }

        if include
            && let Some(sheet) = shown.sheets.remove(&(
                first.material_id.as_str(),
                first.revision.as_str(),
                first.page,
            ))
        {
            lines.push(caption.join(" · "));
            let alt = label("课件原页", "Source page");
            lines.push(format!("![{alt}]({sheet})"));
            continue;
        }
        let mut seen = HashSet::new();
        let mut see = Vec::new();
        let mut images = Vec::new();
        for reference in group {
            let Some(key) = figure(reference) else {
                continue;
            };
            if !seen.insert(key) || shown.omitted.contains(&key) {
                continue;
            }
            if let Some(number) = shown.numbers.get(&key) {
                see.push(number.to_string());
                continue;
            }
            let repeated = shown.frequent.contains(&key);
            match original_image(state, reference, repeated) {
                Some(PrintFigure::Decoration) => {
                    shown.omitted.insert(key);
                }
                Some(PrintFigure::Illustration(uri)) => {
                    if repeated {
                        let number = shown.numbers.len() + 1;
                        shown.numbers.insert(key, number);
                        images.push(format!("{} {number}", label("图", "Figure")));
                    }
                    let alt = label("原图", "Figure");
                    images.push(format!("![{alt}]({uri})"));
                }
                None => {
                    *missing += 1;
                    images.push(label("原图缺失", "Figure unavailable").into());
                }
            }
        }
        if !see.is_empty() {
            let prefix = if see.len() > 1 {
                label("见图", "See figures")
            } else {
                label("见图", "See figure")
            };
            caption.push(format!("{prefix} {}", see.join(label("、", ", "))));
        }
        if !caption.is_empty() {
            lines.push(caption.join(" · "));
        }
        lines.extend(images);
    }
    lines.join("\n\n")
}

// Only inspect standalone root paragraphs. Code, blockquotes and examples stay intact.
fn root_paragraphs(markdown: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut depth = 0usize;
    Parser::new(markdown)
        .into_offset_iter()
        .filter_map(move |(event, range)| {
            match event {
                Event::Start(tag) => {
                    depth += 1;
                    if depth == 1 && matches!(tag, Tag::Paragraph) {
                        return Some(range);
                    }
                }
                Event::End(_) => depth -= 1,
                _ => {}
            }
            None
        })
}

// The legacy formatter can print answers. V1 publications pass only student-facing fields.
fn question(body: &str, number: &mut usize) -> String {
    let Ok(Value::Object(mut card)) = serde_json::from_str(body) else {
        return String::new();
    };
    if card.get("reserved") == Some(&Value::Bool(true))
        || card
            .get("stem")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        return String::new();
    }
    card.retain(|key, _| matches!(key.as_str(), "stem" | "options"));
    // Count only published cards. The reader restarts numbering with each guide,
    // including when several guides are combined into one export.
    *number += 1;
    card.insert("reviewNumber".to_owned(), Value::from(*number));
    format!(":::question\n{}\n:::", Value::Object(card))
}

fn directives(text: &str) -> impl Iterator<Item = (Range<usize>, &str, &str)> {
    let mut nesting = 0usize;
    let mut opener = 0;
    root_paragraphs(text).filter_map(move |range| {
        let paragraph = text[range.clone()].trim_end();
        if nesting == 0 {
            opener = range.start;
        }
        for line in paragraph.lines().map(str::trim) {
            if line == ":::" {
                nesting = nesting.saturating_sub(1);
            } else if line.starts_with(":::") {
                nesting += 1;
            }
        }
        if nesting != 0 || !paragraph.ends_with(":::") {
            return None;
        }
        let end = range.start + paragraph.len();
        let (kind, body) = text[opener..end - 3].split_once('\n')?;
        Some((opener..end, kind.trim_end(), body.trim()))
    })
}

// Distinguish a legacy artifact from a damaged review. Damaged publications
// still need the student-facing filter for answer and reservation blocks.
fn publication(art: &ArtifactDetail) -> Option<Option<ReviewMeta>> {
    if art.summary.output_type == "interactive_html" {
        return None;
    }
    let mut metadata: Value = serde_json::from_str(&art.metadata_json).ok()?;
    let publication = metadata.get_mut("reviewV1")?.take();
    let meta = serde_json::from_value::<ReviewMeta>(publication)
        .ok()
        .filter(|m| m.validate().is_ok());
    Some(meta)
}

pub(super) fn resolve(state: &AppState, art: &ArtifactDetail, include: bool) -> Option<Rendered> {
    let meta = publication(art)?;
    Some(render(state, art, include, meta.as_ref(), HashMap::new()))
}

pub(super) async fn resolve_export(
    state: &AppState,
    art: &ArtifactDetail,
    include: bool,
    budget: &mut Budget,
) -> Option<Rendered> {
    let meta = publication(art)?;
    let sheets = match meta.as_ref() {
        Some(m) if include => budget.prepare(state, art, m).await,
        _ => HashMap::new(),
    };
    Some(render(state, art, include, meta.as_ref(), sheets))
}

fn render<'a>(
    state: &AppState,
    art: &ArtifactDetail,
    include: bool,
    meta: Option<&'a ReviewMeta>,
    sheets: slides::Sheets<'a>,
) -> Rendered {
    let refs = meta
        .iter()
        .flat_map(|m| m.refs.iter())
        .map(|r| (r.key.as_str(), r))
        .collect();
    let zh = art.summary.out_lang.starts_with("zh");
    let text = &art.content_md;
    let mut markdown = String::with_capacity(text.len());
    let mut missing = 0;
    let mut shown = PublishedSources::new(&refs);
    shown.sheets = sheets;
    let mut offset = 0;
    let mut number = 0;
    for (range, kind, body) in directives(text) {
        let replacement = match kind {
            ":::review-source" => {
                source_text(state, body, &refs, &mut shown, include, zh, &mut missing)
            }
            ":::question" => question(body, &mut number),
            ":::answer" | ":::reserved" => String::new(),
            _ => continue,
        };
        markdown.push_str(&text[offset..range.start]);
        markdown.push_str(&replacement);
        offset = range.end;
    }
    markdown.push_str(&text[offset..]);
    if let Some(meta) = meta {
        append_gaps(&mut markdown, meta, &shown, include, zh);
    }
    Rendered { markdown, missing }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{make_state, seed_artifact};
    use super::super::{ExportArtifactRequest, ExportFormat, export_artifact, obsidian};
    use crate::state::AppState;
    use rusqlite::params;
    use tempfile::tempdir;

    #[test]
    fn student_exercises_keep_in_app_numbers_after_hiding_answers_and_reserved_items() {
        use super::super::preprocess::{PreprocessTarget, preprocess_knowstar_doc};
        let mut number = 0;
        let mut md = String::new();
        for data in [
            r#"{"stem":"First?","answer":"HIDDEN","reviewNumber":84}"#,
            r#"{"reserved":true,"stem":"HIDDEN"}"#,
            r#"{"stem":"   "}"#,
            r#"{"stem":"Next?","options":["A. X","B. Y"]}"#,
        ] {
            md.push_str(&super::question(data, &mut number));
            md.push_str("\n\n");
        }
        for target in [
            PreprocessTarget::Markdown,
            PreprocessTarget::MarkdownZip,
            PreprocessTarget::ObsidianMarkdown,
            PreprocessTarget::PandocTypst,
            PreprocessTarget::PandocDocx,
        ] {
            let out =
                preprocess_knowstar_doc(&md, &Default::default(), false, "zh-CN", target, None);
            assert!(out.markdown.contains("[练习题 1]** First?"));
            assert!(out.markdown.contains("[练习题 2]** Next?"));
            assert!(out.markdown.contains("A. X") && !out.markdown.contains("HIDDEN"));
            assert!(!out.markdown.contains("ks-answer-key"));
        }
    }

    #[test]
    fn export_page_groups_keep_the_strongest_warning_and_distinct_missing_figures() {
        use super::{PublishedSources, ReviewRef, ReviewRefState, source_text};
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        let make = |key: &str, page, image: Option<&str>, state| ReviewRef {
            key: key.into(),
            page,
            material_id: "different".into(),
            material_title: "First".into(),
            revision: "v".into(),
            chunk_id: image.is_none().then(|| "text".into()),
            image_id: image.map(str::to_owned),
            state,
        };
        let refs = [
            make("a", 1, None, ReviewRefState::Ready),
            make("b", 2, None, ReviewRefState::Partial),
            make("c", 1, Some("img"), ReviewRefState::Partial),
            make("d", 1, Some("img2"), ReviewRefState::Unreadable),
        ];
        let map = refs.iter().map(|r| (r.key.as_str(), r)).collect();
        let mut shown = PublishedSources::new(&map);
        let mut missing = 0;
        let s = source_text(
            &state,
            r#"{"keys":["a","b","c","d","c"]}"#,
            &map,
            &mut shown,
            true,
            true,
            &mut missing,
        );
        assert_eq!(s.matches("· 第 1 页").count(), 1, "{s}");
        assert_eq!(s.matches("· 第 2 页").count(), 1);
        assert_eq!(s.matches("页面未识别").count(), 1);
        assert_eq!(s.matches("图文待核对").count(), 1);
        assert_eq!(s.matches("原图缺失").count(), 2);
        assert_eq!(missing, 2);
        assert_eq!(shown.pages.len(), 2);
        assert!(s.find("页面未识别").unwrap() < s.find("第 2 页").unwrap());
    }

    #[test]
    fn review_illustrations_do_not_print_black_planes_or_repeated_page_furniture() {
        use super::is_page_decoration;
        use image::{DynamicImage, Rgba, RgbaImage};
        let solid =
            |w, h, color| DynamicImage::ImageRgba8(RgbaImage::from_pixel(w, h, Rgba(color)));
        let flat = solid(384, 54, [0, 0, 0, 255]);
        assert!(is_page_decoration(&flat, false));
        let mut wiring = RgbaImage::new(384, 54);
        assert!(is_page_decoration(
            &DynamicImage::ImageRgba8(wiring.clone()),
            true
        ));
        for x in 0..245 {
            wiring.put_pixel(x, 23, Rgba([0, 0, 0, 255]));
        }
        assert!(!is_page_decoration(&DynamicImage::ImageRgba8(wiring), true));
        let mut gradient =
            RgbaImage::from_fn(180, 20, |_, y| Rgba([120 + 5 * y as u8, 128, 255, 255]));
        assert!(is_page_decoration(
            &DynamicImage::ImageRgba8(gradient.clone()),
            false
        ));
        gradient.put_pixel(71, 4, Rgba([0, 0, 0, 255]));
        assert!(!is_page_decoration(
            &DynamicImage::ImageRgba8(gradient),
            true
        ));
        let line = RgbaImage::from_fn(180, 20, |_, y| {
            Rgba([if y == 7 { 0 } else { 120 + 5 * y as u8 }, 128, 255, 255])
        });
        assert!(!is_page_decoration(&DynamicImage::ImageRgba8(line), false));
        let band = solid(800, 35, [0, 160, 224, 255]);
        assert!(is_page_decoration(&band, true));
        assert!(!is_page_decoration(&band, false));
        let icon = solid(41, 39, [50, 60, 90, 255]);
        assert!(is_page_decoration(&icon, true));
        assert!(!is_page_decoration(&icon, false));
        assert!(!is_page_decoration(&solid(150, 220, [23, 7, 8, 255]), true));
    }

    #[test]
    fn export_collapses_frequent_images_only_within_the_same_revision_and_document() {
        use super::{PublishedSources, ReviewRef, ReviewRefState, source_text};
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        let image = seed_review_image(&state, "general", "Alpha", 30);
        let mut refs = (1..=6)
            .map(|p| ReviewRef {
                key: format!("r{p}"),
                page: p,
                material_id: "Alpha".into(),
                material_title: "Alpha".into(),
                revision: "v".into(),
                chunk_id: None,
                image_id: Some("figure".into()),
                state: ReviewRefState::Partial,
            })
            .collect::<Vec<_>>();
        refs[5].revision = "expired".into();
        let map = refs.iter().map(|r| (r.key.as_str(), r)).collect();
        for include in [true, false] {
            let mut shown = PublishedSources::new(&map);
            let mut missing = 0;
            let s = source_text(
                &state,
                r#"{"keys":["r1","r2","r3","r4","r5","r6"]}"#,
                &map,
                &mut shown,
                include,
                false,
                &mut missing,
            );
            assert_eq!(s.matches(&image).count(), 1);
            assert_eq!(s.matches("Needs checking").count(), 6);
            assert_eq!(s.matches("See figure 1").count(), 4);
            assert_eq!(s.matches("Figure unavailable").count(), 1);
            assert_eq!(missing, 1);
            assert_eq!(s.contains("Alpha"), include);
            assert_eq!(s.matches("· p. ").count(), if include { 6 } else { 0 });
        }
    }

    fn seed_review(state: &AppState, id: &str, title: &str, material: &str, personal: bool) {
        let content = format!(
            "Lesson {id}\n\n:::question\n{{\"cardKey\":\"q1\",\"stem\":\"Question {id}\",\"answer\":\"STANDARD_ANSWER_SENTINEL\",\"explanation\":\"ANSWER_DETAIL\"}}\n:::\n\n:::review-source\n{{\"keys\":[\"q1\"]}}\n:::\n\n**AI supplement**\n\nDerivation."
        );
        seed_artifact(state, id, title, &content);
        let metadata = serde_json::json!({
            "reviewV1":{
                "version":1, "digest":"d", "kind":if personal {"personal"}else{"general"},
                "baseArtifactId":if personal {Some("general")}else{None},
                "parts":[{"range":{"materialId":material,"revision":"v","startPage":1,"endPage":1},"style":"layered"}],
                "refs":[{"key":"q1","materialId":material,"materialTitle":material,"revision":"v","page":1,
                          "chunkId":null,"imageId":"figure","state":"partial"}],
                "coverage":[{"materialId":material,"page":1,"state":"partial"}]
            },
            "studentAnswer":"STUDENT_ANSWER_SENTINEL", "reserved":"RESERVED_QUESTION_SENTINEL"
        });
        state
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE artifact SET metadata_json=? WHERE id=?",
                params![metadata.to_string(), id],
            )
            .unwrap();
    }

    #[tokio::test]
    async fn review_resolves_each_document_before_merging_and_keeps_deficiencies_without_citations()
    {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        seed_review(&state, "personal", "Topic", "Beta", true);
        for (combined, cite, format, name) in [
            (false, true, ExportFormat::Markdown, "one.md"),
            (true, true, ExportFormat::Markdown, "all.md"),
            (true, false, ExportFormat::Html, "no-refs.html"),
        ] {
            let path = dir.path().join(name);
            let mut ids = vec!["general".into()];
            if combined {
                ids.push("personal".into());
            }
            let result = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: ids,
                    format,
                    output_path: path.to_string_lossy().into(),
                    include_citations: cite,
                    title: None,
                },
            )
            .await
            .unwrap();
            let out = std::fs::read_to_string(path).unwrap();
            assert!(!out.contains(":::review-source"));
            assert!(!out.contains("SENTINEL") && !out.contains("ANSWER_DETAIL"));
            assert_eq!(out.contains("Alpha"), cite);
            assert_eq!(out.contains("Beta"), combined && cite);
            assert_eq!(out.contains("Question personal"), combined);
            assert!(out.contains("Question general") && out.contains("AI supplement"));
            assert!(out.contains("Needs checking") && out.contains("Figure unavailable"));
            assert!(!out.contains(&*dir.path().to_string_lossy()));
            assert!(result.warnings.iter().any(|w| w.contains(&format!(
                "Missing figures: {}",
                if combined { 2 } else { 1 }
            ))));
            if combined && cite {
                let second = out.find("Lesson personal").unwrap();
                assert!(out.find("Alpha").unwrap() < second && out.find("Beta").unwrap() > second);
            }
        }
    }

    #[tokio::test]
    async fn coverage_gaps_without_source_blocks_survive_markdown_and_obsidian() {
        for (lang, partial, unreadable, page) in [
            ("en-US", "Needs checking", "Unreadable page", "p. 9"),
            ("zh-CN", "图文待核对", "页面未识别", "第 9 页"),
        ] {
            let dir = tempdir().unwrap();
            let state = make_state(dir.path());
            seed_artifact(
                &state,
                "guide",
                "Guide",
                "Lesson\n\n:::review-source\n{\"keys\":[\"r1\"]}\n:::",
            );
            // The publisher records every selected page, even if no text was
            // readable (9, 10) or no paragraph used an available reference (11).
            let metadata = serde_json::json!({"reviewV1":{
                "version":1,"kind":"general","digest":"d","baseArtifactId":null,
                "parts":[{"range":{"materialId":"private-id","revision":"v","startPage":8,"endPage":11},"style":"layered"}],
                "refs":[
                    {"key":"r1","materialId":"private-id","revision":"v","page":8,"materialTitle":"Lecture_A","state":"partial","chunkId":null,"imageId":null},
                    {"key":"r2","materialId":"private-id","revision":"v","page":11,"materialTitle":"Lecture_A","state":"partial","chunkId":null,"imageId":null}
                ],
                "coverage":[
                    {"materialId":"private-id","page":8,"state":"partial"},
                    {"materialId":"private-id","page":9,"state":"unreadable"},
                    {"materialId":"private-id","page":10,"state":"partial"},
                    {"materialId":"private-id","page":11,"state":"partial"}
                ]
            }});
            state
                .db
                .lock()
                .unwrap()
                .execute(
                    "UPDATE artifact SET out_lang=?1, metadata_json=?2 WHERE id='guide'",
                    params![lang, metadata.to_string()],
                )
                .unwrap();
            for cite in [false, true] {
                let path = dir.path().join("export.md");
                export_artifact(
                    &state,
                    ExportArtifactRequest {
                        artifact_ids: vec!["guide".into()],
                        format: ExportFormat::Markdown,
                        output_path: path.to_string_lossy().into(),
                        include_citations: cite,
                        title: None,
                    },
                )
                .await
                .unwrap();
                let note = obsidian::obsidian_push_artifacts(
                    &state,
                    obsidian::ObsidianPushRequest {
                        artifact_ids: vec!["guide".into()],
                        vault_path: Some(dir.path().to_string_lossy().into()),
                        include_citations: Some(cite),
                        ..Default::default()
                    },
                )
                .unwrap();
                for text in [
                    std::fs::read_to_string(&path).unwrap(),
                    std::fs::read_to_string(&note.note_paths[0]).unwrap(),
                ] {
                    assert_eq!(text.matches(unreadable).count(), 1, "{text}");
                    assert_eq!(
                        text.matches(partial).count(),
                        if cite { 3 } else { 2 },
                        "{text}"
                    );
                    assert_eq!(text.contains(page), cite, "{text}");
                    assert_eq!(text.contains("Lecture_A"), cite, "{text}");
                    assert!(!text.contains("private-id"));
                }
            }
        }
    }

    #[test]
    fn review_obsidian_idempotent_preserves_deficiencies_without_citations() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        let request = obsidian::ObsidianPushRequest {
            artifact_ids: vec!["general".into()],
            vault_path: Some(dir.path().to_string_lossy().into()),
            include_citations: Some(false),
            ..Default::default()
        };
        let first = obsidian::obsidian_push_artifacts(&state, request.clone()).unwrap();
        assert_eq!(first.created_count, 1);
        let note = std::fs::read_to_string(&first.note_paths[0]).unwrap();
        assert!(!note.contains(":::review-source") && !note.contains("Alpha"));
        assert!(!note.contains("SENTINEL") && !note.contains("ANSWER_DETAIL"));
        assert!(note.contains("Needs checking") && note.contains("Figure unavailable"));
        assert!(!note.contains(&*dir.path().to_string_lossy()));
        let next = obsidian::obsidian_push_artifacts(&state, request).unwrap();
        assert_eq!(next.updated_existing_count, 1);
        assert_eq!(next.created_count, 0);
        assert_eq!(next.note_paths, first.note_paths);
    }

    #[test]
    fn export_short_selection_detects_repeated_slide_decoration_from_its_revision() {
        use sha2::{Digest, Sha256};
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        seed_review_image(&state, "general", "Alpha", 30);
        let artifact = {
            let db = state.db.lock().unwrap();
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(41, 41, image::Rgb([0, 50, 200]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            let bytes = png.into_inner();
            let sha = format!("{:x}", Sha256::digest(&bytes));
            let rel: String = db
                .query_row("SELECT rel_path FROM rs_image", [], |r| r.get(0))
                .unwrap();
            let dest = std::path::Path::new(&rel).with_file_name(format!("{sha}.png"));
            std::fs::write(dir.path().join(&dest), &bytes).unwrap();
            db.execute(
                "UPDATE rs_image SET sha256=?1,rel_path=?2,byte_len=?3",
                params![
                    sha,
                    dest.to_string_lossy().replace('\\', "/"),
                    bytes.len() as i64
                ],
            )
            .unwrap();
            db.execute("UPDATE rs_source SET page_count=4", []).unwrap();
            crate::tasks::artifact_get(&db, "general").unwrap()
        };
        let single = super::resolve(&state, &artifact, true).unwrap();
        assert!(
            single.markdown.contains("data:image/png"),
            "single-use figure must survive"
        );
        {
            let db = state.db.lock().unwrap();
            for n in 2..=4 {
                db.execute("INSERT INTO rs_page VALUES('Alpha','v',?1,?1,'ready','local',NULL,'b','[]','[]')",[n]).unwrap();
                db.execute(
                    "INSERT INTO rs_page_image VALUES('Alpha','v',?1,0,'figure','embedded')",
                    [n],
                )
                .unwrap();
            }
        }
        let short = super::resolve(&state, &artifact, true).unwrap();
        assert_eq!(short.missing, 0);
        assert!(short.markdown.contains("Alpha") && !short.markdown.contains("data:image/png"));
        assert!(!short.markdown.contains("See figure"));
    }

    #[test]
    fn composed_pages_preserve_the_caption_without_reprinting_loose_components() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        let original = seed_review_image(&state, "general", "Alpha", 11);
        let artifact = crate::tasks::artifact_get(&state.db.lock().unwrap(), "general").unwrap();
        let meta = super::publication(&artifact).unwrap().unwrap();
        let id = ("Alpha", "v", 1);
        let page = "data:image/png;base64,composed";
        for include in [true, false] {
            let sheets = [(id, page.to_owned())].into_iter().collect();
            let out = super::render(&state, &artifact, include, Some(&meta), sheets);
            assert_eq!(out.missing, 0);
            assert_eq!(out.markdown.contains(page), include);
            assert_eq!(out.markdown.contains(&original), !include);
            assert_eq!(out.markdown.contains("Alpha"), include);
            assert!(out.markdown.contains("Needs checking"));
            assert!(!out.markdown.contains("SENTINEL"));
        }
    }

    #[test]
    fn slide_selection_is_bound_to_the_publication_and_the_visible_pdf_page() {
        use super::slides;
        let root = tempdir().unwrap();
        let state = make_state(root.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        seed_review_image(&state, "general", "Alpha", 11);
        let db = state.db.lock().unwrap();
        let mut art = crate::tasks::artifact_get(&db, "general").unwrap();
        let meta = super::publication(&art).unwrap().unwrap();
        let manifest = serde_json::json!({"refs":meta.refs,"pages":[{"materialId":"Alpha","revision":"v",
            "page":1,"readerPage":1,"pageDigest":"a","keys":["q1"]}]});
        let original = art.content_md.clone();
        db.execute(
            "INSERT INTO rs_review_version VALUES ('general',NULL,'general',NULL,'d',?1,1)",
            [manifest.to_string()],
        )
        .unwrap();
        db.execute("UPDATE rs_page SET recognition_text='decoded'", [])
            .unwrap();
        let sha = "1".repeat(64);
        db.execute(
            "UPDATE material SET file_path=?1,sha256=?2",
            params![format!("{}.pdf", uuid::Uuid::now_v7()), sha],
        )
        .unwrap();
        db.execute("UPDATE rs_source SET source_sha=?1", [&sha])
            .unwrap();
        let count =
            |art: &crate::tasks::ArtifactDetail| slides::plan(&db, art, &meta).unwrap().len();
        assert_eq!(count(&art), 1);
        art.content_md = format!("~~~md\n{original}\n~~~");
        assert_eq!(count(&art), 0);
        art.content_md = original.replace(r#"["q1"]"#, r#"["q1","invalid"]"#);
        assert_eq!(count(&art), 0);
        art.content_md = original;
        let course = art.summary.course_id.replace("unrelated".into());
        assert_eq!(count(&art), 0);
        art.summary.course_id = course;
        db.execute("UPDATE rs_page SET recognition_text=NULL", [])
            .unwrap();
        assert_eq!(count(&art), 0);
        db.execute(
            "UPDATE rs_page SET warnings_json='[\"image_mask\",\"vector_graphics\"]'",
            [],
        )
        .unwrap();
        assert_eq!(count(&art), 1);
        db.execute("UPDATE rs_page SET state='hidden',reader_page=NULL", [])
            .unwrap();
        assert_eq!(count(&art), 0);
        db.execute(
            "UPDATE rs_page SET state='ready',reader_page=1,page_digest='stale'",
            [],
        )
        .unwrap();
        assert_eq!(count(&art), 0);
        db.execute("UPDATE rs_page SET page_digest='a'", [])
            .unwrap();
        db.execute("UPDATE rs_source SET is_current=0", []).unwrap();
        assert_eq!(count(&art), 0);
        db.execute("UPDATE rs_source SET is_current=1", []).unwrap();
        db.execute("UPDATE rs_review_version SET digest='other'", [])
            .unwrap();
        assert_eq!(count(&art), 0);
    }

    fn seed_review_image(state: &AppState, id: &str, material: &str, color: u8) -> String {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(2, 2, image::Rgb([color, 0, 0]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let bytes = png.into_inner();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let dir = format!("materials/{}/figures/embedded", uuid::Uuid::now_v7());
        let rel = format!("{dir}/{sha}.png");
        std::fs::create_dir_all(state.data_dir.join(dir)).unwrap();
        std::fs::write(state.data_dir.join(&rel), &bytes).unwrap();
        let db = state.db.lock().unwrap();
        db.execute("INSERT INTO material(id,course_id,kind,title,file_path,sha256,parse_status,created_at,updated_at)
                SELECT ?1,course_id,'pdf',?1,?1,'source','ready',1,1 FROM artifact WHERE id=?2",
            params![material,id]).unwrap();
        db.execute(
            "INSERT INTO rs_source VALUES(?1,'v',NULL,'source','1',1,1,0)",
            [material],
        )
        .unwrap();
        db.execute(
            "INSERT INTO rs_page VALUES(?1,'v',1,1,'partial','local',NULL,'a','[]','[]')",
            [material],
        )
        .unwrap();
        db.execute(
            "INSERT INTO rs_image VALUES(?1,'figure',?2,?3,'image/png',?4)",
            params![material, sha, rel, bytes.len() as i64],
        )
        .unwrap();
        db.execute(
            "INSERT INTO rs_page_image VALUES(?1,'v',1,0,'figure','embedded')",
            [material],
        )
        .unwrap();
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[tokio::test]
    async fn review_images_are_local_to_each_artifact_even_when_both_use_q1() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        seed_review(&state, "general", "Topic", "Alpha", false);
        seed_review(&state, "personal", "Topic", "Beta", true);
        let alpha = seed_review_image(&state, "general", "Alpha", 30);
        let beta = seed_review_image(&state, "personal", "Beta", 150);
        for (format, name) in [
            (ExportFormat::Markdown, "images.md"),
            (ExportFormat::Html, "images.html"),
        ] {
            let path = dir.path().join(name);
            let req = ExportArtifactRequest {
                artifact_ids: vec!["general".into(), "personal".into()],
                format,
                output_path: path.to_string_lossy().into(),
                include_citations: false,
                title: None,
            };
            export_artifact(&state, req).await.unwrap();
            let doc = std::fs::read_to_string(&path).unwrap();
            let second = doc.find("Lesson personal").unwrap();
            assert!(doc[..second].contains(&alpha) && !doc[..second].contains(&beta));
            assert!(doc[second..].contains(&beta) && !doc[second..].contains(&alpha));
            assert!(!doc.contains("Alpha") && !doc.contains("Beta") && !doc.contains("SENTINEL"));
            assert!(!doc.contains("materials/") && !doc.contains(":::review-source"));
        }
        state
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE rs_image SET rel_path='../forged.png' WHERE material_id='Beta'",
                [],
            )
            .unwrap();
        let request = obsidian::ObsidianPushRequest {
            artifact_ids: vec!["general".into(), "personal".into()],
            vault_path: Some(dir.path().to_string_lossy().into()),
            include_citations: Some(false),
            ..Default::default()
        };
        let pushed = obsidian::obsidian_push_artifacts(&state, request.clone()).unwrap();
        assert_eq!(pushed.copied_assets_count, 1);
        let one = std::fs::read_to_string(&pushed.note_paths[0]).unwrap();
        let two = std::fs::read_to_string(&pushed.note_paths[1]).unwrap();
        assert!(one.contains("![[") && one.contains(".png]]") && !one.contains("Alpha"));
        assert!(two.contains("Figure unavailable") && two.contains("Needs checking"));
        for note in [one, two] {
            assert!(!note.contains("SENTINEL") && !note.contains(":::review-source"));
            assert!(
                !note.contains("forged.png")
                    && !note.contains("materials/")
                    && !note.contains(&*dir.path().to_string_lossy())
            );
        }
        let again = obsidian::obsidian_push_artifacts(&state, request).unwrap();
        assert_eq!(again.updated_existing_count, 2);
        assert_eq!(again.copied_assets_count, 0);
        assert_eq!(again.note_paths, pushed.note_paths);
    }

    #[tokio::test]
    async fn review_does_not_interpret_legacy_documents_or_examples_and_rejects_unknown_keys() {
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        let example = ":::review-source\n{\"keys\":[\"q1\"]}\n:::";
        seed_artifact(&state, "legacy", "Legacy", example);
        seed_review(&state, "general", "Review", "Alpha", false);
        let examples = format!(
            "~~~text\n{example}\n~~~\n\n:::review-source\n{{\"keys\":[\"q1\",\"bad\"]}}\n:::\n\n:::review-source\n{{\"keys\":[\"q1\"],\"path\":\"../private.png\"}}\n:::"
        );
        state
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE artifact SET content_md=?1 WHERE id='general'",
                [examples],
            )
            .unwrap();
        let path = dir.path().join("examples.md");
        export_artifact(
            &state,
            ExportArtifactRequest {
                artifact_ids: vec!["legacy".into(), "general".into()],
                format: ExportFormat::Markdown,
                output_path: path.to_string_lossy().into(),
                include_citations: true,
                title: None,
            },
        )
        .await
        .unwrap();
        let out = std::fs::read_to_string(path).unwrap();
        assert_eq!(out.matches(":::review-source").count(), 2);
        assert!(!out.contains("Alpha") && !out.contains("private.png"));
    }

    #[tokio::test]
    async fn review_binary_targets_embed_the_selected_figure_and_preserve_titles() {
        use std::io::Read;
        let dir = tempdir().unwrap();
        let state = make_state(dir.path());
        let title = "Chapter_1 [Intro]";
        seed_review(&state, "guide", "Topic", title, false);
        let figure = seed_review_image(&state, "guide", title, 126);
        for (format, name) in [
            (ExportFormat::MarkdownZip, "guide.zip"),
            (ExportFormat::Docx, "guide.docx"),
            (ExportFormat::Pdf, "guide.pdf"),
        ] {
            let path = dir.path().join(name);
            let result = export_artifact(
                &state,
                ExportArtifactRequest {
                    artifact_ids: vec!["guide".into()],
                    format,
                    output_path: path.to_string_lossy().into(),
                    include_citations: true,
                    title: None,
                },
            )
            .await
            .unwrap();
            assert!(
                !result
                    .warnings
                    .iter()
                    .any(|w| w.contains("skipped") || w.contains("Missing figures"))
            );
            if format == ExportFormat::Pdf {
                let bytes = std::fs::read(path).unwrap();
                assert!(bytes.starts_with(b"%PDF-"));
                assert!(bytes.windows(6).any(|chunk| chunk == b"/Image"));
                continue;
            }
            let mut archive = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
            let mut text = String::new();
            let entry = if format == ExportFormat::Docx {
                assert!(
                    archive
                        .file_names()
                        .any(|name| name.is_ok_and(|name| name.starts_with("word/media/")))
                );
                "word/document.xml"
            } else {
                "guide.md"
            };
            archive
                .by_name(entry)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            assert!(text.contains(title));
            assert!(!text.contains(":::review-source") && !text.contains("SENTINEL"));
            if format == ExportFormat::MarkdownZip {
                assert!(text.contains(&figure));
            }
        }
    }
}
