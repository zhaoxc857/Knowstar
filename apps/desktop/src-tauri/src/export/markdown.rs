use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use zip::CompressionMethod;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::error::{AppError, AppResult};
use crate::export::bibliography::AcademicBibliography;
use crate::tasks::ResolvedChunk;

use super::image_util::read_bounded_local_image;
use super::preprocess::{PreprocessTarget, preprocess_knowstar_doc_with_bib};
use super::{ExportFormat, ExportResult, atomic_write_bytes, atomic_write_file};

pub fn export_markdown(
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    export_markdown_with_bibliography(
        content_md,
        citations,
        None,
        include_citations,
        out_lang,
        output_path,
        artifact_count,
        allowed_asset_root,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_with_bibliography(
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    let preprocessed = preprocess_knowstar_doc_with_bib(
        content_md,
        citations,
        bibliography,
        include_citations,
        out_lang,
        PreprocessTarget::Markdown,
        allowed_asset_root,
    );

    let bytes_written = atomic_write_bytes(output_path, preprocessed.markdown.as_bytes())?;

    Ok(ExportResult {
        pdf_engine: None,
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Markdown,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings: preprocessed.warnings,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_zip(
    doc_stem: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    export_markdown_zip_with_bibliography(
        doc_stem,
        content_md,
        citations,
        None,
        include_citations,
        out_lang,
        output_path,
        artifact_count,
        allowed_asset_root,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn export_markdown_zip_with_bibliography(
    doc_stem: &str,
    content_md: &str,
    citations: &HashMap<String, ResolvedChunk>,
    bibliography: Option<&AcademicBibliography>,
    include_citations: bool,
    out_lang: &str,
    output_path: &Path,
    artifact_count: usize,
    allowed_asset_root: Option<&Path>,
) -> AppResult<ExportResult> {
    let preprocessed = preprocess_knowstar_doc_with_bib(
        content_md,
        citations,
        bibliography,
        include_citations,
        out_lang,
        PreprocessTarget::MarkdownZip,
        allowed_asset_root,
    );

    let safe_stem: String = doc_stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    let md_entry = if safe_stem.is_empty() {
        "export.md".to_string()
    } else {
        format!("{safe_stem}.md")
    };

    let mut prepared_assets: Vec<(&str, Vec<u8>)> = Vec::with_capacity(preprocessed.assets.len());
    for asset in &preprocessed.assets {
        let bytes = if let Some(ref transcoded) = asset.transcoded_bytes {
            transcoded.clone()
        } else {
            read_bounded_local_image(&asset.source_path).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to read asset {}: {e}",
                    asset.source_path.display()
                ))
            })?
        };
        prepared_assets.push((&asset.archive_rel_path, bytes));
    }

    let bytes_written = atomic_write_file(output_path, |file| {
        let mut zip = ZipWriter::new(&mut *file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file(&md_entry, options)
            .map_err(|e| AppError::export_failed(format!("ZIP start_file failed: {e}")))?;
        zip.write_all(preprocessed.markdown.as_bytes())
            .map_err(|e| AppError::export_failed(format!("ZIP write failed: {e}")))?;

        for (rel_path, bytes) in &prepared_assets {
            zip.start_file(*rel_path, options).map_err(|e| {
                AppError::export_failed(format!("ZIP asset start_file failed: {e}"))
            })?;
            zip.write_all(bytes)
                .map_err(|e| AppError::export_failed(format!("ZIP asset write failed: {e}")))?;
        }

        zip.finish()
            .map_err(|e| AppError::export_failed(format!("Failed to finalize ZIP archive: {e}")))?;
        Ok(())
    })?;

    Ok(ExportResult {
        pdf_engine: None,
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::MarkdownZip,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings: preprocessed.warnings,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use tempfile::tempdir;
    use zip::ZipArchive;

    use super::*;

    #[test]
    fn export_markdown_zip_bundles_local_images_and_blocks_traversal() {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];
        let data_dir = tempdir().unwrap();
        let outside_dir = tempdir().unwrap();
        let out_dir = tempdir().unwrap();

        let img_inside = data_dir.path().join("diagram.png");
        let img_outside = outside_dir.path().join("leak.png");
        std::fs::write(&img_inside, VALID_1X1_PNG).unwrap();
        std::fs::write(&img_outside, VALID_1X1_PNG).unwrap();

        let mut citations = HashMap::new();
        citations.insert(
            "ck_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_1".to_string(),
                material_id: "mat_1".to_string(),
                material_title: "Physics".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "Kinematics".to_string(),
                page_start: 3,
                page_end: 3,
                bbox_json: None,
                snippet: "Velocity is the derivative of position.".to_string(),
            },
        );

        let md = format!(
            "# Notes\n\nSee [[cite:ck_1|p.3]].\n\n![ok]({})\n\n![bad]({})\n",
            img_inside.display(),
            img_outside.display()
        );

        let zip_path = out_dir.path().join("bundle.zip");
        let res = export_markdown_zip(
            "lecture",
            &md,
            &citations,
            true,
            "en-US",
            &zip_path,
            1,
            Some(data_dir.path()),
        )
        .unwrap();

        assert_eq!(res.format, ExportFormat::MarkdownZip);
        assert!(res.bytes_written > 0);
        assert!(res.warnings.contains(&"asset_skipped".to_string()));

        let file = std::fs::File::open(&zip_path).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        assert_eq!(archive.len(), 2);

        let mut md_text = String::new();
        archive
            .by_name("lecture.md")
            .unwrap()
            .read_to_string(&mut md_text)
            .unwrap();
        assert!(md_text.contains("[p.3][1]"));
        assert!(md_text.contains("![ok](assets/1_diagram.png)"));
        assert!(!md_text.contains("ck_1"));
        assert!(!md_text.contains("OUTSIDE_SECRET"));

        let mut img_bytes = Vec::new();
        archive
            .by_name("assets/1_diagram.png")
            .unwrap()
            .read_to_end(&mut img_bytes)
            .unwrap();
        assert_eq!(img_bytes, VALID_1X1_PNG);
    }
}
