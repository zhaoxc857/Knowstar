use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tempfile::tempdir;
use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::research::bibtex::AcademicBibliography;
use crate::settings::AppSettings;
use crate::tasks::ResolvedChunk;

use super::discovery::{
    apply_no_window, bundled_font_dirs, resolve_pandoc_with_data_dir, resolve_typst_with_data_dir,
};
use super::preprocess::{
    PreprocessTarget, materialize_data_uri_images_for_pandoc,
    preprocess_knowstar_doc_with_options,
};
use super::{AcademicVenue, ExportFormat, ExportResult, atomic_copy_file};

const KNOWSTAR_TYP: &str = include_str!("../../assets/typst/knowstar.typ");
const KNOWSTAR_TYPST_LUA: &str = include_str!("../../assets/pandoc/knowstar-typst.lua");
const PANDOC_FROM_FORMAT_NO_CITATIONS: &str =
    "markdown-citations-yaml_metadata_block-raw_attribute+tex_math_dollars+pipe_tables+strikeout+task_lists+fenced_divs";
const PANDOC_FROM_FORMAT_WITH_CITATIONS: &str =
    "markdown+citations-yaml_metadata_block-raw_attribute+tex_math_dollars+pipe_tables+strikeout+task_lists+fenced_divs";
const MAX_TYPST_MATH_RECOVERY_PASSES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TypstMathSpan {
    start: usize,
    end: usize,
    is_block: bool,
}

fn skip_typst_block_comment(src: &str, start_after_open: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = start_after_open;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if src[i..].starts_with("/*") {
            depth += 1;
            i += 2;
        } else if src[i..].starts_with("*/") {
            depth -= 1;
            i += 2;
        } else {
            i += src[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    i
}

fn skip_typst_string_literal(src: &str, start_after_quote: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = start_after_quote;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_len = src[i + 1..].chars().next().map(char::len_utf8).unwrap_or(1);
            i += 1 + next_len;
            continue;
        }
        if bytes[i] == b'"' {
            return i + 1;
        }
        i += src[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    bytes.len()
}

fn scan_typst_math_spans(src: &str) -> Vec<TypstMathSpan> {
    let bytes = src.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if src[i..].starts_with("//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if src[i..].starts_with("/*") {
            i = skip_typst_block_comment(src, i + 2);
            continue;
        }
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if ticks == 2 {
                // Empty inline raw literal `` in Typst
                i += 2;
                continue;
            }
            let mut k = i + ticks;
            let mut closed_at = None;
            while k < bytes.len() {
                if bytes[k] == b'`' {
                    let mut run = 0usize;
                    while k + run < bytes.len() && bytes[k + run] == b'`' {
                        run += 1;
                    }
                    if run == ticks {
                        closed_at = Some(k + run);
                        break;
                    }
                    k += run;
                } else {
                    k += 1;
                }
            }
            i = closed_at.unwrap_or(bytes.len());
            continue;
        }
        if bytes[i] == b'"' {
            i = skip_typst_string_literal(src, i + 1);
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_len = src[i + 1..].chars().next().map(char::len_utf8).unwrap_or(1);
            i += 1 + next_len;
            continue;
        }
        if bytes[i] == b'$' {
            let start = i;
            i += 1;
            let mut closed_end = None;
            while i < bytes.len() {
                if src[i..].starts_with("//") {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                if src[i..].starts_with("/*") {
                    i = skip_typst_block_comment(src, i + 2);
                    continue;
                }
                if bytes[i] == b'"' {
                    i = skip_typst_string_literal(src, i + 1);
                    continue;
                }
                if bytes[i] == b'\\' && i + 1 < bytes.len() && !bytes[i + 1].is_ascii_alphanumeric()
                {
                    let next_len = src[i + 1..].chars().next().map(char::len_utf8).unwrap_or(1);
                    i += 1 + next_len;
                    continue;
                }
                if bytes[i] == b'$' {
                    closed_end = Some(i + 1);
                    i += 1;
                    break;
                }
                i += src[i..].chars().next().map(char::len_utf8).unwrap_or(1);
            }
            if let Some(end) = closed_end {
                let inner = &src[start + 1..end - 1];
                let is_block = inner.len() >= 2
                    && inner.starts_with(char::is_whitespace)
                    && inner.ends_with(char::is_whitespace);
                spans.push(TypstMathSpan {
                    start,
                    end,
                    is_block,
                });
            }
            continue;
        }
        i += src[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }

    spans
}

fn sanitize_single_typst_math_inner(inner: &str) -> String {
    let bytes = inner.as_bytes();
    let mut out = String::with_capacity(inner.len() + 8);
    let mut i = 0usize;

    while i < bytes.len() {
        if inner[i..].starts_with("//") {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&inner[start..i]);
            continue;
        }
        if inner[i..].starts_with("/*") {
            let end = skip_typst_block_comment(inner, i + 2);
            out.push_str(&inner[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'"' {
            let end = skip_typst_string_literal(inner, i + 1);
            out.push_str(&inner[i..end]);
            i = end;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() && !bytes[i + 1].is_ascii_alphanumeric() {
            let next_len = inner[i + 1..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            out.push_str(&inner[i..i + 1 + next_len]);
            i += 1 + next_len;
            continue;
        }
        if (bytes[i] == b'^' || bytes[i] == b'_')
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_alphabetic()
            && bytes[i + 2].is_ascii_digit()
        {
            out.push(bytes[i] as char);
            out.push('(');
            out.push(bytes[i + 1] as char);
            out.push_str(") ");
            i += 2;
            continue;
        }
        let ch = inner[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

/// Post-Pandoc `.typ` math token separator pass (`R9-02`):
/// separates residual `^<letter><digit>` / `_<letter><digit>` inside Typst `$...$` math spans
/// while ignoring comments, raw blocks, and `"..."` string literals.
pub(crate) fn sanitize_typst_math_body(typst_src: &str) -> String {
    let spans = scan_typst_math_spans(typst_src);
    if spans.is_empty() {
        return typst_src.to_string();
    }
    let mut out = String::with_capacity(typst_src.len() + 16);
    let mut cursor = 0usize;
    for span in spans {
        out.push_str(&typst_src[cursor..span.start + 1]);
        let inner = &typst_src[span.start + 1..span.end - 1];
        out.push_str(&sanitize_single_typst_math_inner(inner));
        out.push('$');
        cursor = span.end;
    }
    out.push_str(&typst_src[cursor..]);
    out
}

fn escape_typst_raw_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => {}
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_typst_diagnostic_locations(stderr: &str, target_filenames: &[&str]) -> Vec<(usize, usize)> {
    let mut locs = Vec::new();
    for line in stderr.lines() {
        for fname in target_filenames {
            let needle = format!("{fname}:");
            let Some(pos) = line.rfind(&needle) else {
                continue;
            };
            if pos > 0 {
                let prev_ch = line[..pos].chars().next_back();
                if !matches!(prev_ch, Some('/' | '\\' | ' ' | '\t' | '─')) {
                    continue;
                }
            }
            let after = &line[pos + needle.len()..];
            let line_digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
            if line_digits == 0 || after.as_bytes().get(line_digits) != Some(&b':') {
                continue;
            }
            let after_colon = &after[line_digits + 1..];
            let col_digits = after_colon
                .bytes()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if col_digits == 0 {
                continue;
            }
            if let (Ok(line_no), Ok(col_no)) = (
                after[..line_digits].parse::<usize>(),
                after_colon[..col_digits].parse::<usize>(),
            ) && line_no >= 1
                && col_no >= 1
            {
                locs.push((line_no, col_no));
            }
        }
    }
    locs
}

fn line_col_to_byte_offset(src: &str, line_1based: usize, col_1based: usize) -> Option<usize> {
    if line_1based == 0 || col_1based == 0 {
        return None;
    }
    let mut line_start = 0usize;
    for (idx, raw_line) in src.split('\n').enumerate() {
        if idx + 1 == line_1based {
            let clean_line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let rel_byte = clean_line
                .char_indices()
                .nth(col_1based - 1)
                .map(|(b, _)| b)
                .unwrap_or(clean_line.len());
            return Some(line_start + rel_byte);
        }
        line_start += raw_line.len() + 1;
    }
    None
}

pub(crate) fn degrade_broken_typst_math_once(
    typst_src: &str,
    stderr: &str,
    target_filenames: &[&str],
) -> Option<String> {
    let locs = parse_typst_diagnostic_locations(stderr, target_filenames);
    if locs.is_empty() {
        return None;
    }
    let spans = scan_typst_math_spans(typst_src);
    if spans.is_empty() {
        return None;
    }

    for (line_no, col_no) in locs {
        let Some(byte_offset) = line_col_to_byte_offset(typst_src, line_no, col_no) else {
            continue;
        };
        if let Some(span) = spans
            .iter()
            .find(|s| s.start <= byte_offset && byte_offset <= s.end)
        {
            let raw_span = &typst_src[span.start..span.end];
            let inner = &typst_src[span.start + 1..span.end - 1];
            let display_str = if span.is_block { inner.trim() } else { raw_span };
            let replacement = format!(
                "#raw(block: {}, \"{}\");",
                if span.is_block { "true" } else { "false" },
                escape_typst_raw_literal(display_str)
            );
            let mut out = String::with_capacity(typst_src.len() + replacement.len());
            out.push_str(&typst_src[..span.start]);
            out.push_str(&replacement);
            out.push_str(&typst_src[span.end..]);
            return Some(out);
        }
    }

    None
}

fn escape_typst_string(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
        .replace('\n', " ")
}

/// Rewrite bare Typst `@citekey` (without `[supplement]`) to `#cite(<citekey>)`
/// outside raw spans/blocks so adjacent CJK text cannot merge into the Typst label.
fn protect_typst_bare_citations(body: &str, citekeys: &[String]) -> String {
    if citekeys.is_empty() || !body.contains('@') {
        return body.to_string();
    }
    let mut sorted_keys: Vec<&str> = citekeys.iter().map(String::as_str).collect();
    sorted_keys.sort_by_key(|b| std::cmp::Reverse(b.len()));

    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len() + 64);
    let mut i = 0usize;
    let mut in_raw_ticks: Option<usize> = None;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            match in_raw_ticks {
                Some(open) if ticks == open => in_raw_ticks = None,
                None => in_raw_ticks = Some(ticks),
                _ => {}
            }
            out.push_str(&body[i..i + ticks]);
            i += ticks;
            continue;
        }

        if in_raw_ticks.is_none() && bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next_len = body[i + 1..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
            out.push_str(&body[i..i + 1 + next_len]);
            i += 1 + next_len;
            continue;
        }

        if in_raw_ticks.is_none() && bytes[i] == b'@' {
            let rest = &body[i + 1..];
            let matched = sorted_keys.iter().copied().find(|key| {
                if let Some(after) = rest.strip_prefix(key) {
                    let next_char = after.chars().next();
                    // Keep `@key[supplement]` as-is because `[` terminates the Typst label cleanly.
                    // Ensure we didn't match a prefix of a longer ASCII identifier.
                    !matches!(next_char, Some('['))
                        && next_char
                            .is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
                } else {
                    false
                }
            });
            if let Some(key) = matched {
                out.push_str(&format!("#cite(<{key}>)"));
                i += 1 + key.len();
                continue;
            }
        }

        let ch = body[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

#[allow(clippy::too_many_arguments)]
pub async fn export_pdf(
    doc_title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    export_pdf_with_bibliography(
        doc_title,
        content_md,
        citations,
        None,
        None,
        include_citations,
        out_lang,
        output_path,
        artifact_count,
        settings,
        resource_dir,
        allowed_asset_root,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn export_pdf_with_bibliography(
    doc_title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    venue: Option<AcademicVenue>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    export_pdf_with_options(
        doc_title,
        content_md,
        citations,
        bibliography,
        venue,
        include_citations,
        out_lang,
        output_path,
        artifact_count,
        settings,
        resource_dir,
        allowed_asset_root,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn export_pdf_with_options(
    doc_title: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    venue: Option<AcademicVenue>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    settings: &AppSettings,
    resource_dir: Option<&Path>,
    allowed_asset_root: Option<&Path>,
    mermaid_images: Option<&HashMap<String, String>>,
) -> AppResult<ExportResult> {
    let pandoc_bin = resolve_pandoc_with_data_dir(settings, resource_dir, allowed_asset_root)?;
    let typst_bin = resolve_typst_with_data_dir(settings, resource_dir, allowed_asset_root)?;

    let preprocessed = preprocess_knowstar_doc_with_options(
        content_md,
        citations,
        bibliography,
        include_citations,
        out_lang,
        PreprocessTarget::PandocTypst,
        allowed_asset_root,
        mermaid_images,
    );

    let use_academic_bib = include_citations
        && bibliography.is_some_and(|b| !b.is_empty())
        && !preprocessed.used_academic_citekeys.is_empty();

    let temp = tempdir()
        .map_err(|e| AppError::export_failed(format!("Failed to create temp directory: {e}")))?;
    let input_md = temp.path().join("input.md");
    let lua_filter = temp.path().join("knowstar-typst.lua");
    let template_typ = temp.path().join("knowstar.typ");
    let body_typ = temp.path().join("body.typ");
    let main_typ = temp.path().join("main.typ");
    let temp_pdf = temp.path().join("output.pdf");
    let references_bib = temp.path().join("references.bib");

    let (staged_md, extra_data_assets, any_data_skipped) =
        materialize_data_uri_images_for_pandoc(&preprocessed.markdown, preprocessed.assets.len());

    // Copy any bounded local and materialized data-URI assets into temp/assets so Pandoc and typst --root temp_dir can resolve them safely.
    for asset in preprocessed.assets.iter().chain(extra_data_assets.iter()) {
        let dest = temp.path().join(&asset.archive_rel_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::export_failed(format!("Failed to stage PDF asset dir: {e}"))
            })?;
        }
        if let Some(ref bytes) = asset.transcoded_bytes {
            std::fs::write(&dest, bytes).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to write transcoded asset {} for PDF export: {e}",
                    asset.source_path.display()
                ))
            })?;
        } else {
            std::fs::copy(&asset.source_path, &dest).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to copy asset {} for PDF export: {e}",
                    asset.source_path.display()
                ))
            })?;
        }
    }

    std::fs::write(&input_md, staged_md.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write staging Markdown: {e}")))?;
    std::fs::write(&lua_filter, KNOWSTAR_TYPST_LUA.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write Pandoc Lua filter: {e}")))?;
    std::fs::write(&template_typ, KNOWSTAR_TYP.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write knowstar.typ: {e}")))?;

    if use_academic_bib
        && let Some(bib) = bibliography
    {
        std::fs::write(&references_bib, bib.bibtex_content.as_bytes()).map_err(|e| {
            AppError::export_failed(format!("Failed to write staging references.bib: {e}"))
        })?;
    }

    // Step 1: Pandoc Markdown -> Typst fragment
    let from_format = if use_academic_bib {
        PANDOC_FROM_FORMAT_WITH_CITATIONS
    } else {
        PANDOC_FROM_FORMAT_NO_CITATIONS
    };

    let mut pandoc_cmd = Command::new(&pandoc_bin);
    pandoc_cmd
        .current_dir(temp.path())
        .arg(&input_md)
        .arg(format!("--from={from_format}"))
        .arg("--to=typst")
        .arg("--lua-filter")
        .arg(&lua_filter)
        .arg("--resource-path")
        .arg(temp.path());

    if use_academic_bib {
        pandoc_cmd.arg("--bibliography").arg(&references_bib);
    }

    pandoc_cmd.arg("--output").arg(&body_typ);

    apply_no_window(&mut pandoc_cmd);
    pandoc_cmd.kill_on_drop(true);

    let pandoc_out = tokio::time::timeout(Duration::from_secs(120), pandoc_cmd.output())
        .await
        .map_err(|_| AppError::export_failed("Pandoc Typst generation timed out after 120s"))?
        .map_err(|e| AppError::export_failed(format!("Failed to execute pandoc: {e}")))?;

    if !pandoc_out.status.success() {
        let stderr = String::from_utf8_lossy(&pandoc_out.stderr);
        return Err(AppError::export_failed(format!(
            "Pandoc Typst conversion failed (exit {:?}): {}",
            pandoc_out.status.code(),
            stderr.trim()
        )));
    }

    let mut warnings = preprocessed.warnings;
    if any_data_skipped && !warnings.iter().any(|w| w == "asset_skipped") {
        warnings.push("asset_skipped".to_string());
    }
    let pandoc_stderr = String::from_utf8_lossy(&pandoc_out.stderr);
    for line in pandoc_stderr.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[WARNING]") {
            let msg = if rest.trim() == "asset_skipped" {
                "asset_skipped"
            } else {
                trimmed
            };
            if !warnings.iter().any(|w| w == msg) {
                warnings.push(msg.to_string());
            }
        }
    }

    let raw_body_content = std::fs::read_to_string(&body_typ)
        .map_err(|e| AppError::export_failed(format!("Failed to read generated Typst body: {e}")))?;

    let body_with_cites = if use_academic_bib {
        protect_typst_bare_citations(&raw_body_content, &preprocessed.used_academic_citekeys)
    } else {
        raw_body_content
    };
    let body_content = sanitize_typst_math_body(&body_with_cites);
    std::fs::write(&body_typ, body_content.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write sanitized body.typ: {e}")))?;

    let bib_footer = if use_academic_bib {
        let style = venue.unwrap_or_default().typst_bib_style(out_lang);
        format!("\n#bibliography(\"references.bib\", style: \"{style}\")\n")
    } else {
        String::new()
    };

    let mut main_content = format!(
        "#import \"knowstar.typ\": knowstar_doc, ks_callout\n\n#show: knowstar_doc.with(\n  title: \"{}\",\n  lang: \"{}\",\n)\n\n{}\n{}",
        escape_typst_string(doc_title),
        escape_typst_string(out_lang),
        body_content,
        bib_footer,
    );
    std::fs::write(&main_typ, main_content.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write main.typ: {e}")))?;

    // Step 2: Typst compile -> PDF (with bounded per-formula graceful degradation, R9-03)
    for pass in 0..=MAX_TYPST_MATH_RECOVERY_PASSES {
        let mut typst_cmd = Command::new(&typst_bin);
        typst_cmd
            .arg("compile")
            .arg("--root")
            .arg(temp.path())
            .arg(&main_typ)
            .arg(&temp_pdf);

        for font_dir in bundled_font_dirs(resource_dir) {
            typst_cmd.arg("--font-path").arg(font_dir);
        }

        apply_no_window(&mut typst_cmd);
        typst_cmd.kill_on_drop(true);

        let typst_out = tokio::time::timeout(Duration::from_secs(120), typst_cmd.output())
            .await
            .map_err(|_| AppError::export_failed("Typst PDF compilation timed out after 120s"))?
            .map_err(|e| AppError::export_failed(format!("Failed to execute typst: {e}")))?;

        if typst_out.status.success() {
            break;
        }

        let stderr = String::from_utf8_lossy(&typst_out.stderr);
        if pass < MAX_TYPST_MATH_RECOVERY_PASSES
            && let Some(degraded_main) =
                degrade_broken_typst_math_once(&main_content, &stderr, &["main.typ", "body.typ"])
            && degraded_main != main_content
        {
            main_content = degraded_main;
            std::fs::write(&main_typ, main_content.as_bytes()).map_err(|e| {
                AppError::export_failed(format!("Failed to rewrite main.typ during math recovery: {e}"))
            })?;
            if !warnings.iter().any(|w| w == "typst_math_degraded") {
                warnings.push("typst_math_degraded".to_string());
            }
            continue;
        }

        return Err(AppError::export_failed(format!(
            "Typst PDF compilation failed (exit {:?}): {}",
            typst_out.status.code(),
            stderr.trim()
        )));
    }

    let bytes_written = atomic_copy_file(&temp_pdf, output_path)?;

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Pdf,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::super::discovery::{resolve_pandoc, resolve_typst};
    use super::*;

    #[tokio::test]
    async fn export_pdf_real_pandoc_and_typst_produces_valid_cjk_pdf() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("lecture_notes.pdf");

        let mut citations = HashMap::new();
        citations.insert(
            "ck_pdf_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_pdf_1".to_string(),
                material_id: "mat_pdf_1".to_string(),
                material_title: "Linear Algebra".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Eigenvalues".to_string(),
                page_start: 7,
                page_end: 8,
                bbox_json: None,
                snippet: "An eigenvector scales by lambda under A.".to_string(),
            },
        );

        let md = concat!(
            "# 特征值与特征向量 Eigenvalues\n\n",
            "核心关系 $A v = \\lambda v$ [[cite:ck_pdf_1|p.7]]。\n\n",
            "$$\n\\det(A - \\lambda I) = 0\n$$\n\n",
            "> [!TIP] 解题技巧\n",
            "> 先求特征多项式根，再解齐次线性方程组。\n\n",
            "| 符号 | 含义 |\n| --- | --- |\n| $\\lambda$ | 特征值 |\n",
        );

        let res = export_pdf(
            "特征值讲义",
            md,
            &citations,
            true,
            "zh-CN",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.bytes_written > 2000);

        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_degrades_missing_traversal_and_directory_images_gracefully() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let md = format!(
            concat!(
                "# Broken Asset Fallback Test\n\n",
                "Missing Windows: ![Missing](C:\\nonexistent\\missing.png)\n\n",
                "Missing POSIX: ![MissingFwd](C:/nonexistent/missing.png)\n\n",
                "Relative Traversal: ![Rel](../outside/secret.png)\n\n",
                "Relative Win: ![RelWin](..\\outside\\secret.png)\n\n",
                "Directory: ![Dir]({})\n",
            ),
            data_dir.display()
        );

        for (idx, root) in [Some(data_dir.as_path()), None].into_iter().enumerate() {
            let out_pdf = dir.path().join(format!("fallback_{idx}.pdf"));
            let res = export_pdf(
                "Broken Asset Fallback",
                &md,
                &HashMap::new(),
                false,
                "en-US",
                &out_pdf,
                1,
                &settings,
                None,
                root,
            )
            .await
            .expect("export_pdf must degrade skipped images instead of crashing Typst");

            assert_eq!(res.format, ExportFormat::Pdf);
            assert!(res.warnings.contains(&"asset_skipped".to_string()));
            assert!(res.bytes_written > 1000);

            let bytes = std::fs::read(&out_pdf).unwrap();
            assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
            let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
            assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
        }
    }

    #[tokio::test]
    async fn export_pdf_handles_unescaped_at_identifiers_and_bracket_labels() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("at_identifiers.pdf");

        let mut citations = HashMap::new();
        citations.insert(
            "ck_at_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_at_1".to_string(),
                material_id: "mat_at_1".to_string(),
                material_title: "Python & Java Notes".to_string(),
                section_id: "sec_at_1".to_string(),
                section_title: "Decorators".to_string(),
                page_start: 3,
                page_end: 3,
                bbox_json: None,
                snippet: "Use @dataclass and @property cleanly.".to_string(),
            },
        );

        let md = concat!(
            "# Python & Java Annotations\n\n",
            "Use @dataclass and @property in Python, or @Override in Java [[cite:ck_at_1|p.3]].\n\n",
            "Review note [@todo] before exam and email support@example.com.\n\n",
            "Inline math remains intact: $x^2 + y^2 = z^2$.\n",
        );

        let res = export_pdf(
            "Annotations & Citations",
            md,
            &citations,
            true,
            "en-US",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must not treat @identifier or [@label] as Typst citations");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.bytes_written > 2000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_handles_leading_thematic_break_without_yaml_metadata_error() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("leading_hr.pdf");
        let md = "---\nNote: Title: Subtitle\nRange: [0, 1)\n---\n\nBody paragraph.";

        let res = export_pdf(
            "Leading Divider",
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must not fail on leading --- divider with yaml-like prose");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.bytes_written > 1000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_treats_raw_typst_attribute_blocks_as_literal_code() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("raw_typst_literal.pdf");
        let md = concat!(
            "# Raw Typst Literal Test\n\n",
            "```{=typst}\n#panic(\"boom\")\n```\n\n",
            "Inline raw attempt: `#eval(\"1+1\")`{=typst}\n",
        );

        let res = export_pdf(
            "Raw Typst Literal",
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must treat {=typst} blocks as literal code without executing Typst directives");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.bytes_written > 1000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_transcodes_bmp_tiff_and_degrades_corrupt_and_remote_images() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let bmp_bytes = super::super::image_util::test_helpers::sample_2x2_bmp();
        let tiff_bytes = super::super::image_util::test_helpers::sample_2x2_tiff();
        let bmp_path = data_dir.join("photo.bmp");
        let tiff_path = data_dir.join("scan.tiff");
        let bad_png_path = data_dir.join("corrupt.png");
        std::fs::write(&bmp_path, &bmp_bytes).unwrap();
        std::fs::write(&tiff_path, &tiff_bytes).unwrap();
        std::fs::write(&bad_png_path, b"not-a-valid-png-payload").unwrap();

        let data_bmp = format!("data:image/bmp;base64,{}", STANDARD.encode(&bmp_bytes));
        let data_tiff = format!("data:image/tiff;base64,{}", STANDARD.encode(&tiff_bytes));

        let md = format!(
            concat!(
                "# Mixed Image Formats\n\n",
                "Local BMP: ![LocalBmp]({})\n\n",
                "Local TIFF: ![LocalTiff]({})\n\n",
                "Corrupt PNG: ![BadPng]({})\n\n",
                "Inline BMP: ![DataBmp]({})\n\n",
                "Inline TIFF: ![DataTiff]({})\n\n",
                "Remote HTTP: ![RemotePic](https://example.com/a.png)\n\n",
                "Anchor: ![AnchorPic](#anchor)\n\n",
                "Ref Remote: ![RefPic][extref]\n\n",
                "[extref]: https://example.com/ref.png\n",
            ),
            bmp_path.display(),
            tiff_path.display(),
            bad_png_path.display(),
            data_bmp,
            data_tiff,
        );

        let out_pdf = dir.path().join("mixed_images.pdf");
        let res = export_pdf(
            "Mixed Images",
            &md,
            &HashMap::new(),
            false,
            "en-US",
            &out_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must transcode BMP/TIFF and degrade corrupt/remote/anchor images");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        assert!(res.bytes_written > 1000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_supports_animated_webp_and_degrades_unsafe_svg_ref_images_and_corrupt_bitstreams() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        // 1. Valid animated WebP (VP8X + ANIM + ANMF) must compile cleanly without asset_skipped
        let anim_webp_bytes = STANDARD
            .decode("UklGRsoAAABXRUJQVlA4WAoAAAACAAAAAwAAAwAAQU5JTQYAAAAAAAAAAABBTk1GSgAAAAAAAAAAAAMAAAMAAGQAAAJWUDggMgAAADABAJ0BKgQABAABQCYloAADcAD+8ut///mwP/bz/wR6Af//0uD//pcH//S4P/SkAAAAQU5NRkwAAAAAAAAAAAADAAADAABkAAAAVlA4IDQAAAA0AQCdASoEAAQAAAAmJaAAA3AA/ukiH//3nz//ufP/+58/6M///yn7//I4//8jj/5QIAAA")
            .unwrap();
        let anim_webp_path = data_dir.join("anim.webp");
        std::fs::write(&anim_webp_path, &anim_webp_bytes).unwrap();

        let anim_pdf = dir.path().join("anim_webp.pdf");
        let anim_md = format!("# Animated WebP\n\n![Anim]({})\n", anim_webp_path.display());
        let anim_res = export_pdf(
            "Animated WebP",
            &anim_md,
            &HashMap::new(),
            false,
            "en-US",
            &anim_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must compile valid animated WebP");
        assert!(
            !anim_res.warnings.contains(&"asset_skipped".to_string()),
            "valid animated WebP must not be skipped: {:?}",
            anim_res.warnings
        );
        let anim_out_bytes = std::fs::read(&anim_pdf).unwrap();
        assert!(anim_out_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&anim_out_bytes[anim_out_bytes.len().saturating_sub(64)..]).contains("%%EOF"));

        // 2. Unsafe SVGs, reference-style bypasses, HTML missing asset, and header-valid corrupt JPEG/GIF/WebP
        let svg_http = data_dir.join("http_ref.svg");
        let svg_xlink = data_dir.join("xlink_ref.svg");
        let svg_fe = data_dir.join("fe_ref.svg");
        let svg_style = data_dir.join("style_url.svg");
        std::fs::write(&svg_http, br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1/x.png"/></svg>"#).unwrap();
        std::fs::write(&svg_xlink, br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="missing.png"/></svg>"#).unwrap();
        std::fs::write(&svg_fe, br#"<svg xmlns="http://www.w3.org/2000/svg"><filter id="f"><feImage href="missing.png"/></filter></svg>"#).unwrap();
        std::fs::write(&svg_style, br#"<svg xmlns="http://www.w3.org/2000/svg"><style>rect{fill:url(http://x/y)}</style><rect width="10" height="10"/></svg>"#).unwrap();

        let corrupt_jpg = data_dir.join("corrupt.jpg");
        let corrupt_gif = data_dir.join("corrupt.gif");
        let corrupt_webp = data_dir.join("corrupt.webp");
        std::fs::write(
            &corrupt_jpg,
            [
                0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 8, 0, 2, 0, 2, 1, 1, 0x11, 0,
                0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0, 0x12, 0x34, 0x56, 0x78,
                0xFF, 0xD9,
            ],
        )
        .unwrap();
        std::fs::write(
            &corrupt_gif,
            [
                b'G', b'I', b'F', b'8', b'9', b'a', 2, 0, 2, 0, 0x00, 0, 0,
                0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0x00, 0x02, 0x02, 0xFF, 0xFF, 0x00, 0x3B,
            ],
        )
        .unwrap();
        let mut corrupt_webp_bytes = Vec::new();
        corrupt_webp_bytes.extend_from_slice(b"RIFF");
        corrupt_webp_bytes.extend_from_slice(&20u32.to_le_bytes());
        corrupt_webp_bytes.extend_from_slice(b"WEBP");
        corrupt_webp_bytes.extend_from_slice(b"VP8L");
        corrupt_webp_bytes.extend_from_slice(&8u32.to_le_bytes());
        corrupt_webp_bytes.extend_from_slice(&[0x2F, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF]);
        std::fs::write(&corrupt_webp, &corrupt_webp_bytes).unwrap();

        let evil_ref_svg_b64 = STANDARD.encode(
            br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1:9/x.png"/></svg>"#,
        );

        let hardened_md = format!(
            concat!(
                "# Hardened Export Regression\n\n",
                "SVG HTTP: ![SvgHttp]({})\n\n",
                "SVG XLink: ![SvgXlink]({})\n\n",
                "SVG FeImage: ![SvgFe]({})\n\n",
                "SVG Style: ![SvgStyle]({})\n\n",
                "Corrupt JPG: ![BadJpg]({})\n\n",
                "Corrupt GIF: ![BadGif]({})\n\n",
                "Corrupt WebP: ![BadWebp]({})\n\n",
                "Ref Missing Asset: ![RefMiss][r]\n\n",
                "Ref Malicious SVG: ![RefSvg][s]\n\n",
                "HTML Missing Asset: <img src=\"assets/nonexistent.png\" alt=\"HtmlMiss\"/>\n\n",
                "[r]: assets/nonexistent.png\n",
                "[s]: data:image/svg+xml;base64,{}\n",
            ),
            svg_http.display(),
            svg_xlink.display(),
            svg_fe.display(),
            svg_style.display(),
            corrupt_jpg.display(),
            corrupt_gif.display(),
            corrupt_webp.display(),
            evil_ref_svg_b64,
        );

        let hardened_pdf = dir.path().join("hardened.pdf");
        let res = export_pdf(
            "Hardened Export",
            &hardened_md,
            &HashMap::new(),
            false,
            "en-US",
            &hardened_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must degrade unsafe SVGs, ref-style bypasses, and corrupt bitstreams cleanly");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        let bytes = std::fs::read(&hardened_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"), "PDF must start with %PDF-");
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"), "PDF must end with %%EOF");
    }

    #[tokio::test]
    async fn export_pdf_degrades_non_dct_jpegs_corrupt_vp8_and_dtd_svg_and_compiles_valid_vp8_doctype() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        // 1. Valid noisy VP8 WebP + plain PUBLIC DOCTYPE SVG must compile cleanly with zero asset_skipped
        let valid_vp8 = STANDARD
            .decode("UklGRjgBAABXRUJQVlA4ICwBAABQBgCdASoQABAAAQAcJbACdEyZ2LH7AH7QfsB7MxS1fEF8jewB/HP6H/sesB+oHsV/oAZfRk5jG3vTgAD++Kne3z5ehkB6z/SR/Vm3PkAEZj7Uf/3x89PKzd0y+NYGz6INP4a7Eh4O3+d+HFHf4juPJDkfnu2sOWQgfJyUDivj+/6AHj+TWqF9c9DuPf5NuQfR88kzgQehb6Uu47oNBMiY07/7rf0XOPzPihmm250//gx0uCqeH4pq/59P9KWpZvbo/QGHP3YQL80qj+fjPWdvYLHxy1NDdethXgn//9UtN/01Cszc+en/yv/fv7dfqIjr58epGEwBcD3xd7NbwtjzO+DXHj8LhrPlYx1/2Hfv5DE2BXjcE51eRILbqyZyYcQdjyOiu9OAZCIZAAA=")
            .unwrap();
        let valid_vp8_path = data_dir.join("valid_vp8.webp");
        std::fs::write(&valid_vp8_path, &valid_vp8).unwrap();

        let valid_doctype_svg = br#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="blue"/><text x="2" y="15">A &amp; B</text></svg>"#;
        let valid_svg_path = data_dir.join("valid_doctype.svg");
        std::fs::write(&valid_svg_path, valid_doctype_svg).unwrap();

        let ok_pdf = dir.path().join("valid_vp8_doctype.pdf");
        let ok_md = format!(
            "# Valid Assets\n\n![VP8]({})\n\n![SvgDoc]({})\n",
            valid_vp8_path.display(),
            valid_svg_path.display()
        );
        let ok_res = export_pdf(
            "Valid VP8 & DOCTYPE SVG",
            &ok_md,
            &HashMap::new(),
            false,
            "en-US",
            &ok_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must compile valid noisy VP8 WebP and plain PUBLIC DOCTYPE SVG");
        assert!(
            !ok_res.warnings.contains(&"asset_skipped".to_string()),
            "valid VP8 / plain DOCTYPE SVG must not be skipped: {:?}",
            ok_res.warnings
        );
        assert!(std::fs::read(&ok_pdf).unwrap().starts_with(b"%PDF-"));

        // 2. Non-DCT JPEG SOF3 / SOF5 / SOF9, corrupt-token VP8 WebP, and DTD+&x; SVG (local + data URI)
        let make_non_dct_jpg = |marker: u8| -> Vec<u8> {
            vec![
                0xFF, 0xD8, 0xFF, marker, 0x00, 0x0B, 8, 0, 2, 0, 2, 1, 1, 0x11, 0,
                0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0, 0x00, 0xFF, 0xD9,
            ]
        };
        let sof3_path = data_dir.join("sof3.jpg");
        let sof5_path = data_dir.join("sof5.jpg");
        let sof9_path = data_dir.join("sof9.jpg");
        std::fs::write(&sof3_path, make_non_dct_jpg(0xC3)).unwrap();
        std::fs::write(&sof5_path, make_non_dct_jpg(0xC5)).unwrap();
        std::fs::write(&sof9_path, make_non_dct_jpg(0xC9)).unwrap();

        let mut bad_vp8 = Vec::new();
        let chunk_len = 10u32 + 32 + 4;
        let riff_len = 4 + 8 + chunk_len;
        bad_vp8.extend_from_slice(b"RIFF");
        bad_vp8.extend_from_slice(&riff_len.to_le_bytes());
        bad_vp8.extend_from_slice(b"WEBP");
        bad_vp8.extend_from_slice(b"VP8 ");
        bad_vp8.extend_from_slice(&chunk_len.to_le_bytes());
        let frame_tag: u32 = (32u32 << 5) | 0x10;
        bad_vp8.extend_from_slice(&frame_tag.to_le_bytes()[..3]);
        bad_vp8.extend_from_slice(&[0x9D, 0x01, 0x2A]);
        bad_vp8.extend_from_slice(&16u16.to_le_bytes());
        bad_vp8.extend_from_slice(&16u16.to_le_bytes());
        bad_vp8.extend_from_slice(&[0u8; 32]);
        bad_vp8.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        let bad_vp8_path = data_dir.join("bad_vp8.webp");
        std::fs::write(&bad_vp8_path, &bad_vp8).unwrap();

        let xxe_svg = br#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY x SYSTEM "file:///C:/Windows/win.ini">]><svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&x;</text></svg>"#;
        let xxe_svg_path = data_dir.join("xxe.svg");
        std::fs::write(&xxe_svg_path, xxe_svg).unwrap();

        let bad_md = format!(
            concat!(
                "# Tier5 R9 Adversarial PDF Regression\n\n",
                "SOF3: ![JpgSof3]({})\n\n",
                "SOF5: ![JpgSof5]({})\n\n",
                "SOF9: ![JpgSof9]({})\n\n",
                "DataSOF3: ![DataSof3](data:image/jpeg;base64,{})\n\n",
                "BadVP8: ![BadVp8]({})\n\n",
                "DataBadVP8: ![DataBadVp8](data:image/webp;base64,{})\n\n",
                "XxeSvg: ![XxeSvg]({})\n\n",
                "DataXxeSvg: ![DataXxeSvg](data:image/svg+xml;base64,{})\n",
            ),
            sof3_path.display(),
            sof5_path.display(),
            sof9_path.display(),
            STANDARD.encode(make_non_dct_jpg(0xC3)),
            bad_vp8_path.display(),
            STANDARD.encode(&bad_vp8),
            xxe_svg_path.display(),
            STANDARD.encode(xxe_svg),
        );

        let degraded_pdf = dir.path().join("degraded_r9.pdf");
        let res = export_pdf(
            "Degraded R9",
            &bad_md,
            &HashMap::new(),
            false,
            "en-US",
            &degraded_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must degrade non-DCT JPEGs, corrupt VP8, and DTD+entity SVGs cleanly");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        let bytes = std::fs::read(&degraded_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]);
        assert!(tail.contains("%%EOF"));
    }

    #[tokio::test]
    async fn export_pdf_accepts_solid_pillow_vp8_and_valid_char_ref_svg_and_degrades_xml10_ctrl_svg() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        // 1. Valid Pillow solid 32x32, 48x48, 64x64 VP8 WebPs + valid &#9;/&#10;/&#13; SVG must compile cleanly with zero asset_skipped
        let solid32 = STANDARD
            .decode("UklGRjIAAABXRUJQVlA4ICYAAADQAgCdASogACAAPm00lkekIyIhKAgAgA2JaQAAPaOgAP77nMAAAA==")
            .unwrap();
        let solid48 = STANDARD
            .decode("UklGRjYAAABXRUJQVlA4ICoAAAAwAwCdASowADAAPm02mEikIyKhI4gAgA2JaQAAG4G9Pg4AAP77nMAAAAA=")
            .unwrap();
        let solid64 = STANDARD
            .decode("UklGRjoAAABXRUJQVlA4IC4AAACQAwCdASpAAEAAPm02mEkkIyKhIggAgA2JaQAAEDdTUAV4hbkAAP77nMAAAAAA")
            .unwrap();
        let solid32_path = data_dir.join("solid32.webp");
        let solid48_path = data_dir.join("solid48.webp");
        let solid64_path = data_dir.join("solid64.webp");
        std::fs::write(&solid32_path, &solid32).unwrap();
        std::fs::write(&solid48_path, &solid48).unwrap();
        std::fs::write(&solid64_path, &solid64).unwrap();

        let tab_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="green"/><text x="2" y="15">&#9;OK&#10;&#13;</text></svg>"#;
        let tab_svg_path = data_dir.join("tab_ok.svg");
        std::fs::write(&tab_svg_path, tab_svg).unwrap();

        let ok_pdf = dir.path().join("solid_vp8_and_tab_svg.pdf");
        let ok_md = format!(
            "# Solid VP8 & Tab SVG\n\n![S32]({})\n\n![S48]({})\n\n![S64]({})\n\n![TabSvg]({})\n",
            solid32_path.display(),
            solid48_path.display(),
            solid64_path.display(),
            tab_svg_path.display(),
        );
        let ok_res = export_pdf(
            "Solid VP8 & Tab SVG",
            &ok_md,
            &HashMap::new(),
            false,
            "en-US",
            &ok_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must compile solid 32x32/48x48/64x64 VP8 WebPs and valid &#9; SVG");
        assert!(
            !ok_res.warnings.contains(&"asset_skipped".to_string()),
            "valid solid VP8 WebPs and &#9; SVG must not be skipped: {:?}",
            ok_res.warnings
        );
        let ok_bytes = std::fs::read(&ok_pdf).unwrap();
        assert!(ok_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&ok_bytes[ok_bytes.len().saturating_sub(64)..]).contains("%%EOF"));

        // 2. XML 1.0 disallowed control char refs (&#1;, &#x1F;, attribute &#1;) must degrade cleanly to asset_skipped
        let ctrl1_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#1;</text></svg>"#;
        let ctrl1f_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#x1F;</text></svg>"#;
        let ctrl_attr_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" data-x="&#1;"/></svg>"#;
        let ctrl1_path = data_dir.join("ctrl1.svg");
        let ctrl1f_path = data_dir.join("ctrl1f.svg");
        let ctrl_attr_path = data_dir.join("ctrl_attr.svg");
        std::fs::write(&ctrl1_path, ctrl1_svg).unwrap();
        std::fs::write(&ctrl1f_path, ctrl1f_svg).unwrap();
        std::fs::write(&ctrl_attr_path, ctrl_attr_svg).unwrap();

        let bad_md = format!(
            concat!(
                "# Disallowed XML 1.0 SVG Control Char Refs\n\n",
                "Ctrl1: ![Ctrl1]({})\n\n",
                "Ctrl1F: ![Ctrl1F]({})\n\n",
                "CtrlAttr: ![CtrlAttr]({})\n\n",
                "DataCtrl1: ![DataCtrl1](data:image/svg+xml;base64,{})\n",
            ),
            ctrl1_path.display(),
            ctrl1f_path.display(),
            ctrl_attr_path.display(),
            STANDARD.encode(ctrl1_svg),
        );
        let bad_pdf = dir.path().join("ctrl_svg_degraded.pdf");
        let bad_res = export_pdf(
            "Ctrl SVG Degraded",
            &bad_md,
            &HashMap::new(),
            false,
            "en-US",
            &bad_pdf,
            1,
            &settings,
            None,
            Some(&data_dir),
        )
        .await
        .expect("export_pdf must degrade SVGs with XML 1.0 control char refs cleanly");
        assert!(bad_res.warnings.contains(&"asset_skipped".to_string()));
        let bad_bytes = std::fs::read(&bad_pdf).unwrap();
        assert!(bad_bytes.starts_with(b"%PDF-"));
        assert!(String::from_utf8_lossy(&bad_bytes[bad_bytes.len().saturating_sub(64)..]).contains("%%EOF"));
    }

    #[test]
    fn protect_typst_bare_citations_rewrites_bare_keys_without_touching_raw_or_supplements() {
        let keys = vec![
            "vaswani2017attention".to_string(),
            "vaswani2017attention2".to_string(),
        ];
        let typ = "如@vaswani2017attention所述，另见@vaswani2017attention[p.~3]、@vaswani2017attention2及`@vaswani2017attention`和\\@vaswani2017attention。";
        let out = protect_typst_bare_citations(typ, &keys);
        assert_eq!(
            out,
            "如#cite(<vaswani2017attention>)所述，另见@vaswani2017attention[p.~3]、#cite(<vaswani2017attention2>)及`@vaswani2017attention`和\\@vaswani2017attention。"
        );
    }

    #[tokio::test]
    async fn export_pdf_renders_academic_bib_citations_and_preserves_non_citation_at_tokens() {
        use crate::research::bibtex::build_academic_bibliography;
        use crate::research::types::PaperCreateInput;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let conn = crate::db::open_memory().unwrap();
        let mut p1 = crate::research::research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Attention Is All You Need".to_string(),
                authors: Some(vec![
                    "Ashish Vaswani".to_string(),
                    "Noam Shazeer".to_string(),
                ]),
                year: Some(2017),
                venue: Some("NeurIPS".to_string()),
                ..Default::default()
            },
        )
        .unwrap();
        p1.material_id = Some("mat_tr_1".to_string());
        let bib = build_academic_bibliography(&[p1]);

        let mut citations = HashMap::new();
        citations.insert(
            "ck_tr_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_tr_1".to_string(),
                material_id: "mat_tr_1".to_string(),
                material_title: "Attention Is All You Need".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Architecture".to_string(),
                page_start: 3,
                page_end: 3,
                bbox_json: None,
                snippet: "Scaled dot-product attention.".to_string(),
            },
        );

        let md = concat!(
            "# Transformer 综述\n\n",
            "核心架构提出自注意力机制 [[cite:ck_tr_1|p.3]]，且如[@vaswani2017attention]所述与@vaswani2017attention提出了多头机制。\n\n",
            "同时保留非引用标识符 @dataclass、[@todo] 以及邮箱 support@example.com。\n",
        );

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("academic_citations.pdf");
        let res = export_pdf_with_bibliography(
            "Transformer 综述",
            md,
            &citations,
            Some(&bib),
            Some(AcademicVenue::Neurips),
            true,
            "zh-CN",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf_with_bibliography must compile academic citations + CJK + unrelated @tokens cleanly");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert_eq!(res.missing_citations, 0);
        assert!(res.bytes_written > 2000);
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(
            String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]).contains("%%EOF")
        );
    }

    #[test]
    fn sanitize_typst_math_body_separates_script_letter_digit_tokens_outside_raw_and_strings() {
        let src = concat!(
            "正文 $x_k = frac(\\(- 1\\)^k2^k, k) + a_i0 + \"a^k2\"$，",
            "行内代码 `$x^k2$` 与转义 \\$x^k2\\$，\n",
            "// $x^k2$\n",
            "```typst\n$x^k2$\n```\n",
        );
        let sanitized = sanitize_typst_math_body(src);
        assert!(sanitized.contains("$x_k = frac(\\(- 1\\)^(k) 2^k, k) + a_(i) 0 + \"a^k2\"$"));
        assert!(sanitized.contains("`$x^k2$`"));
        assert!(sanitized.contains("\\$x^k2\\$"));
        assert!(sanitized.contains("// $x^k2$\n"));
        assert!(sanitized.contains("```typst\n$x^k2$\n```"));
    }

    #[tokio::test]
    async fn export_pdf_compiles_grouped_script_concatenations_bm_mathbbm_and_chebyshev_cleanly() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("r9_math_clean.pdf");
        let md = concat!(
            "# 概率论与级数推导\n\n",
            "级数项：$x_k = \\frac{(-1)^k 2^k}{k},\\quad p_k = 1 / 2^k$。\n\n",
            "复合幂次：$(-1)^{k} 2^k + (-1)^n n^2 + (-1)^k \\alpha_k + f(x)_i y_i + (-1)^2 2^k$。\n\n",
            "粗体与指示函数：$\\bm{w}^T \\mathbbm{1}$。\n\n",
            "$$\n",
            "P\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2} $$ 证明思路是利用切比雪夫不等式的变形 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$。\n",
        );

        let res = export_pdf(
            "概率论讲义",
            md,
            &HashMap::new(),
            false,
            "zh-CN",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must compile grouped-base scripts, bm/mathbbm, and Chebyshev math without errors");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert!(
            res.warnings.is_empty(),
            "expected zero warnings for valid normalized formulas, got: {:?}",
            res.warnings
        );
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(
            String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]).contains("%%EOF")
        );
    }

    #[tokio::test]
    async fn export_pdf_gracefully_degrades_broken_math_formula_to_raw_with_warning() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("r9_math_degraded.pdf");
        let md = concat!(
            "# 容错导出测试\n\n",
            "前置有效公式：$E = mc^2$ 与 $x_k = \\frac{(-1)^k 2^k}{k}$。\n\n",
            "包含残缺分母的损坏公式：$\\frac{1}{}$(注记)[1] 以及块级损坏公式：\n\n",
            "$$\n\\sqrt[]{x}\n$$\n\n",
            "## 后续章节依然完整导出\n\n",
            "后续有效公式：$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$。\n",
        );

        let res = export_pdf(
            "容错导出讲义",
            md,
            &HashMap::new(),
            false,
            "zh-CN",
            &out_pdf,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_pdf must degrade individual malformed math formulas instead of failing export");

        assert_eq!(res.format, ExportFormat::Pdf);
        assert_eq!(
            res.warnings
                .iter()
                .filter(|w| w.as_str() == "typst_math_degraded")
                .count(),
            1,
            "expected typst_math_degraded warning once, got: {:?}",
            res.warnings
        );
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        assert!(
            String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(64)..]).contains("%%EOF")
        );
    }

    #[tokio::test]
    async fn export_pdf_breaks_long_booktabs_tables_across_pages_and_embeds_rendered_mermaid() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() || resolve_typst(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("both pandoc and typst must be available locally to run real PDF export test");
        }

        const VALID_1X1_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

        let dir = tempdir().unwrap();
        let out_pdf = dir.path().join("paper_tables_and_mermaid.pdf");

        let mermaid_ok = "flowchart TD\n  A[\"概率论\"] --> B[\"数理统计\"]";
        let mermaid_bad_img = "flowchart LR\n  X --> Y";

        let mut rows = String::new();
        for idx in 1..=40 {
            rows.push_str(&format!(
                "| 定理 {idx} | $P(B_i \\mid A) = \\frac{{P(A \\mid B_i)P(B_i)}}{{\\sum_j P(A \\mid B_j)P(B_j)}}$ | 有限测度区域、均匀分布；第 {idx} 条划分条件须满足 $P(A)>0$ 且分母全概率展开 | [p.{idx}] |\n"
            ));
        }

        let md = format!(
            "# 概率论学术笔记\n\n## 全局知识脉络\n\n```mermaid\n{mermaid_ok}\n```\n\n## 恶意图表回退测试\n\n```mermaid\n{mermaid_bad_img}\n```\n\n## 核心公式汇总表\n\n| 概念 | 核心公式 | 使用条件 | 页码 |\n| --- | --- | --- | --- |\n{rows}"
        );

        let mut mermaid_images = HashMap::new();
        mermaid_images.insert(
            mermaid_ok.to_string(),
            format!("data:image/png;base64,{VALID_1X1_PNG_B64}"),
        );
        // Unsafe SVG with <script> must be rejected and gracefully fall back to source
        mermaid_images.insert(
            mermaid_bad_img.to_string(),
            "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjxzY3JpcHQ+YWxlcnQoMSk8L3NjcmlwdD48L3N2Zz4=".to_string(),
        );

        let res = export_pdf_with_options(
            "概率论学术笔记",
            &md,
            &HashMap::new(),
            None,
            None,
            false,
            "zh-CN",
            &out_pdf,
            1,
            &settings,
            None,
            None,
            Some(&mermaid_images),
        )
        .await
        .expect("export_pdf_with_options must compile multi-page table and staged mermaid diagram");

        // Unsafe SVG triggered fallback warning for the second diagram, while the first compiled cleanly
        assert!(
            res.warnings.iter().any(|w| w == "mermaid_kept_as_source"),
            "expected fallback warning for rejected unsafe mermaid SVG: {:?}",
            res.warnings
        );
        let bytes = std::fs::read(&out_pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));

        // Verify multi-page table actually spanned >= 2 pages instead of crushing onto 1 page
        let pdf_lossy = String::from_utf8_lossy(&bytes);
        let page_count = pdf_lossy.matches("/Type /Page\n").count()
            + pdf_lossy.matches("/Type /Page ").count()
            + pdf_lossy.matches("/Type/Page").count();
        assert!(
            page_count >= 2,
            "expected 40-row table PDF to span at least 2 pages, detected {page_count} page objects"
        );

        // Also verify zero warnings when all mermaid diagrams have valid pre-rendered PNGs
        let out_clean = dir.path().join("clean_mermaid.pdf");
        let md_clean = format!("# 脉络图\n\n```mermaid\n{mermaid_ok}\n```\n");
        let res_clean = export_pdf_with_options(
            "脉络图",
            &md_clean,
            &HashMap::new(),
            None,
            None,
            false,
            "zh-CN",
            &out_clean,
            1,
            &settings,
            None,
            None,
            Some(&mermaid_images),
        )
        .await
        .expect("clean mermaid PDF export must succeed");
        assert!(
            res_clean.warnings.is_empty(),
            "expected zero warnings when mermaid diagram is validly pre-rendered, got: {:?}",
            res_clean.warnings
        );
    }
}
