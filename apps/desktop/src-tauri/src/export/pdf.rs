use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tempfile::tempdir;
use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::settings::AppSettings;
use crate::tasks::ResolvedChunk;

use super::discovery::{apply_no_window, bundled_font_dirs, resolve_pandoc, resolve_typst};
use super::preprocess::{PreprocessTarget, preprocess_knowstar_doc};
use super::{ExportFormat, ExportResult};

const KNOWSTAR_TYP: &str = include_str!("../../assets/typst/knowstar.typ");
const KNOWSTAR_TYPST_LUA: &str = include_str!("../../assets/pandoc/knowstar-typst.lua");
const PANDOC_FROM_FORMAT: &str =
    "markdown-citations-yaml_metadata_block-raw_attribute+tex_math_dollars+pipe_tables+strikeout+task_lists+fenced_divs";

fn escape_typst_string(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
        .replace('\n', " ")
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
    let pandoc_bin = resolve_pandoc(settings, resource_dir)?;
    let typst_bin = resolve_typst(settings, resource_dir)?;

    let preprocessed = preprocess_knowstar_doc(
        content_md,
        citations,
        include_citations,
        out_lang,
        PreprocessTarget::PandocTypst,
        allowed_asset_root,
    );

    let temp = tempdir()
        .map_err(|e| AppError::export_failed(format!("Failed to create temp directory: {e}")))?;
    let input_md = temp.path().join("input.md");
    let lua_filter = temp.path().join("knowstar-typst.lua");
    let template_typ = temp.path().join("knowstar.typ");
    let body_typ = temp.path().join("body.typ");
    let main_typ = temp.path().join("main.typ");
    let temp_pdf = temp.path().join("output.pdf");

    // Copy any bounded local assets into temp/assets so Pandoc and typst --root temp_dir can resolve them safely.
    for asset in &preprocessed.assets {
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

    std::fs::write(&input_md, preprocessed.markdown.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write staging Markdown: {e}")))?;
    std::fs::write(&lua_filter, KNOWSTAR_TYPST_LUA.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write Pandoc Lua filter: {e}")))?;
    std::fs::write(&template_typ, KNOWSTAR_TYP.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write knowstar.typ: {e}")))?;

    // Step 1: Pandoc Markdown -> Typst fragment
    let mut pandoc_cmd = Command::new(&pandoc_bin);
    pandoc_cmd
        .current_dir(temp.path())
        .arg(&input_md)
        .arg(format!("--from={PANDOC_FROM_FORMAT}"))
        .arg("--to=typst")
        .arg("--lua-filter")
        .arg(&lua_filter)
        .arg("--resource-path")
        .arg(temp.path())
        .arg("--output")
        .arg(&body_typ);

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

    let body_content = std::fs::read_to_string(&body_typ)
        .map_err(|e| AppError::export_failed(format!("Failed to read generated Typst body: {e}")))?;

    let main_content = format!(
        "#import \"knowstar.typ\": knowstar_doc, ks_callout\n\n#show: knowstar_doc.with(\n  title: \"{}\",\n  lang: \"{}\",\n)\n\n{}\n",
        escape_typst_string(doc_title),
        escape_typst_string(out_lang),
        body_content
    );
    std::fs::write(&main_typ, main_content.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write main.typ: {e}")))?;

    // Step 2: Typst compile -> PDF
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

    if !typst_out.status.success() {
        let stderr = String::from_utf8_lossy(&typst_out.stderr);
        return Err(AppError::export_failed(format!(
            "Typst PDF compilation failed (exit {:?}): {}",
            typst_out.status.code(),
            stderr.trim()
        )));
    }

    std::fs::copy(&temp_pdf, output_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to write PDF output {}: {e}",
            output_path.display()
        ))
    })?;

    let bytes_written = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);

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
}
