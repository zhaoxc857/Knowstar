use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tempfile::tempdir;
use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::settings::AppSettings;
use crate::tasks::ResolvedChunk;

use super::discovery::{apply_no_window, resolve_pandoc};
use super::preprocess::{PreprocessTarget, preprocess_knowstar_doc};
use super::{ExportFormat, ExportResult};

const REFERENCE_DOCX_BYTES: &[u8] = include_bytes!("../../assets/reference.docx");
const KNOWSTAR_DOCX_LUA: &str = include_str!("../../assets/pandoc/knowstar-docx.lua");
const PANDOC_FROM_FORMAT: &str =
    "markdown-citations-yaml_metadata_block-raw_attribute+tex_math_dollars+pipe_tables+strikeout+task_lists+fenced_divs";

#[allow(clippy::too_many_arguments)]
pub async fn export_docx(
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

    let preprocessed = preprocess_knowstar_doc(
        content_md,
        citations,
        include_citations,
        out_lang,
        PreprocessTarget::PandocDocx,
        allowed_asset_root,
    );

    let temp = tempdir()
        .map_err(|e| AppError::export_failed(format!("Failed to create temp directory: {e}")))?;
    let input_md = temp.path().join("input.md");
    let lua_filter = temp.path().join("knowstar-docx.lua");
    let ref_docx = temp.path().join("reference.docx");
    let temp_out = temp.path().join("output.docx");

    // Stage bounded local assets into temp/assets so Pandoc resolves them via relative paths.
    for asset in &preprocessed.assets {
        let dest = temp.path().join(&asset.archive_rel_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::export_failed(format!("Failed to stage DOCX asset dir: {e}"))
            })?;
        }
        if let Some(ref bytes) = asset.transcoded_bytes {
            std::fs::write(&dest, bytes).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to write transcoded asset {} for DOCX export: {e}",
                    asset.source_path.display()
                ))
            })?;
        } else {
            std::fs::copy(&asset.source_path, &dest).map_err(|e| {
                AppError::export_failed(format!(
                    "Failed to copy asset {} for DOCX export: {e}",
                    asset.source_path.display()
                ))
            })?;
        }
    }

    std::fs::write(&input_md, preprocessed.markdown.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write staging Markdown: {e}")))?;
    std::fs::write(&lua_filter, KNOWSTAR_DOCX_LUA.as_bytes())
        .map_err(|e| AppError::export_failed(format!("Failed to write DOCX Lua filter: {e}")))?;
    std::fs::write(&ref_docx, REFERENCE_DOCX_BYTES)
        .map_err(|e| AppError::export_failed(format!("Failed to write reference.docx: {e}")))?;

    let mut cmd = Command::new(&pandoc_bin);
    cmd.current_dir(temp.path())
        .arg(&input_md)
        .arg(format!("--from={PANDOC_FROM_FORMAT}"))
        .arg("--to=docx")
        .arg("--lua-filter")
        .arg(&lua_filter)
        .arg(format!("--reference-doc={}", ref_docx.display()))
        .arg("--resource-path")
        .arg(temp.path())
        .arg("--output")
        .arg(&temp_out);

    apply_no_window(&mut cmd);
    cmd.kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| AppError::export_failed("Pandoc DOCX export timed out after 120s"))?
        .map_err(|e| AppError::export_failed(format!("Failed to execute pandoc: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::export_failed(format!(
            "Pandoc DOCX conversion failed (exit {:?}): {}",
            output.status.code(),
            stderr.trim()
        )));
    }

    let mut warnings = preprocessed.warnings;
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    for line in stderr_str.lines() {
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

    std::fs::copy(&temp_out, output_path).map_err(|e| {
        AppError::export_failed(format!(
            "Failed to write DOCX output {}: {e}",
            output_path.display()
        ))
    })?;

    let bytes_written = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);

    Ok(ExportResult {
        output_path: output_path.to_string_lossy().into_owned(),
        format: ExportFormat::Docx,
        bytes_written,
        artifact_count,
        missing_citations: preprocessed.missing_citations,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use tempfile::tempdir;
    use zip::ZipArchive;

    use super::*;

    #[tokio::test]
    async fn export_docx_real_pandoc_produces_omml_callouts_and_cjk() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX export test");
        }

        let dir = tempdir().unwrap();
        let out_docx = dir.path().join("lecture_notes.docx");

        let mut citations = HashMap::new();
        citations.insert(
            "ck_uuid_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_uuid_1".to_string(),
                material_id: "mat_uuid_1".to_string(),
                material_title: "线性代数讲义".to_string(),
                section_id: "sec_1".to_string(),
                section_title: "特征值分解".to_string(),
                page_start: 12,
                page_end: 12,
                bbox_json: None,
                snippet: "特征值满足 det(A - lambda I) = 0。".to_string(),
            },
        );

        let md = concat!(
            "# 线性代数核心定理 (Linear Algebra)\n\n",
            "能量公式 $E = mc^2$ 与积分公式 [[cite:ck_uuid_1|p.12]]：\n\n",
            "$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$\n\n",
            "> [!NOTE] 重要提示\n",
            "> 这是一条中文提示框内容。\n\n",
            "| 概念 | 含义 |\n| --- | --- |\n| 特征值 | 缩放因子 |\n",
        );

        let res = export_docx(
            md,
            &citations,
            true,
            "zh-CN",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .unwrap();

        assert_eq!(res.format, ExportFormat::Docx);
        assert!(res.bytes_written > 1000);

        let f = std::fs::File::open(&out_docx).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();

        assert!(doc_xml.contains("<m:oMath"), "expected native OMML inline equation");
        assert!(doc_xml.contains("<m:oMathPara"), "expected native OMML display equation");
        assert!(doc_xml.contains("CalloutNote"), "expected CalloutNote custom style");
        assert!(doc_xml.contains("线性代数核心定理"));
        assert!(doc_xml.contains("Linear Algebra"));
        assert!(!doc_xml.contains("ck_uuid_1"), "must not leak raw chunk UUID");
    }

    #[tokio::test]
    async fn export_docx_embeds_local_png_from_data_dir() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX image test");
        }

        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let data_dir = tempdir().unwrap();
        let out_dir = tempdir().unwrap();
        let img_dir = data_dir.path().join("materials");
        std::fs::create_dir_all(&img_dir).unwrap();
        let img_path = img_dir.join("diagram.png");
        std::fs::write(&img_path, VALID_1X1_PNG).unwrap();

        let out_docx = out_dir.path().join("with_image.docx");
        let md = format!("# Image Test\n\n![LocalDiagram]({})\n", img_path.display());

        let res = export_docx(
            &md,
            &HashMap::new(),
            true,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            Some(data_dir.path()),
        )
        .await
        .unwrap();

        assert!(res.warnings.is_empty(), "unexpected warnings: {:?}", res.warnings);

        let f = std::fs::File::open(&out_docx).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();

        let mut has_media = false;
        for idx in 0..archive.len() {
            let entry = archive.by_index(idx).unwrap();
            if entry.name().is_ok_and(|n| n.starts_with("word/media/")) {
                has_media = true;
                break;
            }
        }
        assert!(has_media, "expected word/media/ entry in generated .docx");

        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();
        assert!(doc_xml.contains("<w:drawing"), "expected <w:drawing in word/document.xml");
        assert!(doc_xml.contains("r:embed"), "expected r:embed in word/document.xml");
        assert!(doc_xml.contains("a:blip"), "expected a:blip in word/document.xml");
    }

    #[tokio::test]
    async fn export_docx_handles_unescaped_at_identifiers_and_bracket_labels() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX export test");
        }

        let dir = tempdir().unwrap();
        let out_docx = dir.path().join("at_identifiers.docx");

        let mut citations = HashMap::new();
        citations.insert(
            "ck_docx_at_1".to_string(),
            ResolvedChunk {
                chunk_id: "ck_docx_at_1".to_string(),
                material_id: "mat_docx_at_1".to_string(),
                material_title: "OOP Reference".to_string(),
                section_id: "sec_docx_at_1".to_string(),
                section_title: "Annotations".to_string(),
                page_start: 5,
                page_end: 5,
                bbox_json: None,
                snippet: "Use @Override on overridden methods.".to_string(),
            },
        );

        let md = concat!(
            "# Annotations\n\n",
            "Use @dataclass, @property, and @Override [[cite:ck_docx_at_1|p.5]].\n\n",
            "Review note [@todo] and support@example.com with $x^2$.\n",
        );

        let res = export_docx(
            md,
            &citations,
            true,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_docx must succeed cleanly with unescaped @identifier and [@label]");

        assert_eq!(res.format, ExportFormat::Docx);
        assert!(res.bytes_written > 1000);
        let f = std::fs::File::open(&out_docx).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();
        assert!(doc_xml.contains("@dataclass"));
        assert!(doc_xml.contains("[@todo]"));
        assert!(doc_xml.contains("<m:oMath"));
    }

    #[tokio::test]
    async fn export_docx_handles_leading_thematic_break_without_yaml_metadata_error() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX export test");
        }

        let dir = tempdir().unwrap();
        let out_docx = dir.path().join("leading_hr.docx");
        let md = "---\nNote: Title: Subtitle\nRange: [0, 1)\n---\n\nBody paragraph.";

        let res = export_docx(
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_docx must not fail on leading --- divider with yaml-like prose");

        assert_eq!(res.format, ExportFormat::Docx);
        assert!(res.bytes_written > 1000);
        let f = std::fs::File::open(&out_docx).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();
        assert!(doc_xml.contains("Note: Title: Subtitle"));
        assert!(doc_xml.contains("Range: [0, 1)"));
        assert!(doc_xml.contains("Body paragraph."));
    }

    #[tokio::test]
    async fn export_docx_treats_raw_openxml_attribute_blocks_as_literal_code() {
        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX export test");
        }

        let dir = tempdir().unwrap();
        let out_docx = dir.path().join("raw_openxml_literal.docx");
        let md = concat!(
            "# Raw OpenXML Literal Test\n\n",
            "```{=openxml}\n<w:p><unclosed_tag></w:p>\n```\n\n",
            "Inline raw attempt: `<w:bad/>`{=openxml}\n",
        );

        let res = export_docx(
            md,
            &HashMap::new(),
            false,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_docx must treat {=openxml} blocks as literal code");

        assert_eq!(res.format, ExportFormat::Docx);
        assert!(res.bytes_written > 1000);

        let f = std::fs::File::open(&out_docx).unwrap();
        let mut archive = ZipArchive::new(f).unwrap();
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();

        assert!(
            !doc_xml.contains("<unclosed_tag>"),
            "word/document.xml must not contain unescaped <unclosed_tag>"
        );
        assert!(
            !doc_xml.contains("<w:bad/>"),
            "word/document.xml must not contain unescaped <w:bad/>"
        );
        assert!(
            doc_xml.contains("&lt;unclosed_tag&gt;") && doc_xml.contains("&lt;w:bad/&gt;"),
            "word/document.xml must contain escaped literal XML text, got: {doc_xml}"
        );
        assert_xml_tags_balanced(&doc_xml);
    }

    #[tokio::test]
    async fn export_docx_blocks_outbound_http_and_anchor_images() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX SSRF test");
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                if let Ok((_stream, _addr)) = listener.accept() {
                    hits_bg.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        let dir = tempdir().unwrap();
        let out_docx = dir.path().join("no_ssrf.docx");
        let md = format!(
            concat!(
                "# Remote Image Guard\n\n",
                "See ![probe](http://127.0.0.1:{port}/ssrf-probe.png)\n\n",
                "Ref ![refprobe][r]\n\n",
                "HTML <img src=\"http://127.0.0.1:{port}/html-probe.png\" alt=\"h\">\n\n",
                "Anchor ![pic](#anchor)\n\n",
                "[r]: http://127.0.0.1:{port}/ref-probe.png\n",
            ),
            port = port
        );

        let res = export_docx(
            &md,
            &HashMap::new(),
            false,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            None,
        )
        .await
        .expect("export_docx must succeed without outbound HTTP fetches");

        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();

        assert_eq!(hits.load(Ordering::SeqCst), 0, "Pandoc made outbound HTTP request(s)");
        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        assert_eq!(res.format, ExportFormat::Docx);
        assert!(res.bytes_written > 1000);
    }

    fn assert_xml_tags_balanced(xml: &str) {
        let mut stack: Vec<String> = Vec::new();
        let bytes = xml.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'<' {
                i += 1;
                continue;
            }
            if xml[i..].starts_with("<?") {
                let end = xml[i..]
                    .find("?>")
                    .expect("unterminated XML processing instruction");
                i += end + 2;
                continue;
            }
            if xml[i..].starts_with("<!--") {
                let end = xml[i..].find("-->").expect("unterminated XML comment");
                i += end + 3;
                continue;
            }
            let close = xml[i..].find('>').expect("unterminated XML tag");
            let tag_inner = xml[i + 1..i + close].trim();
            i += close + 1;
            if let Some(name_part) = tag_inner.strip_prefix('/') {
                let name = name_part.split_whitespace().next().unwrap_or("");
                let popped = stack.pop().unwrap_or_else(|| {
                    panic!("unexpected closing XML tag </{name}> with empty stack")
                });
                assert_eq!(
                    popped, name,
                    "mismatched XML tag: expected </{popped}>, got </{name}>"
                );
            } else if !tag_inner.ends_with('/') {
                let name = tag_inner.split_whitespace().next().unwrap_or("");
                assert!(!name.is_empty(), "empty XML tag name");
                stack.push(name.to_string());
            }
        }
        assert!(stack.is_empty(), "unclosed XML tags remaining: {stack:?}");
    }

    #[tokio::test]
    async fn export_docx_blocks_non_image_data_dir_files_and_bad_data_uris() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let settings = AppSettings::default();
        if resolve_pandoc(&settings, None).is_err() {
            if std::env::var_os("CI").is_some() {
                return;
            }
            panic!("pandoc must be available locally to run real DOCX asset-guard test");
        }

        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
            0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let data_dir = tempdir().unwrap();
        let out_dir = tempdir().unwrap();

        let db_file = data_dir.path().join("ks.db");
        std::fs::write(&db_file, b"SQLite format 3\x00SECRET_DB_PAYLOAD").unwrap();
        let bad_png = data_dir.path().join("corrupt.png");
        std::fs::write(&bad_png, b"not-a-real-png").unwrap();
        let good_png = data_dir.path().join("ok.png");
        std::fs::write(&good_png, VALID_1X1_PNG).unwrap();

        let bad_svg_b64 =
            STANDARD.encode(br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1/ssrf.png"/></svg>"#);
        let good_png_b64 = STANDARD.encode(VALID_1X1_PNG);

        let md = format!(
            concat!(
                "# Asset Guard DOCX\n\n",
                "LeakDB: ![DbLeak]({})\n\n",
                "BadLocal: ![BadLocal]({})\n\n",
                "BadData: ![BadData](data:image/png;base64,AAAA)\n\n",
                "BadSvgData: ![BadSvg](data:image/svg+xml;base64,{})\n\n",
                "GoodLocal: ![GoodLocal]({})\n\n",
                "GoodData: ![GoodData](data:image/png;base64,{})\n",
            ),
            db_file.display(),
            bad_png.display(),
            bad_svg_b64,
            good_png.display(),
            good_png_b64,
        );

        let out_docx = out_dir.path().join("guarded.docx");
        let res = export_docx(
            &md,
            &HashMap::new(),
            false,
            "en-US",
            &out_docx,
            1,
            &settings,
            None,
            Some(data_dir.path()),
        )
        .await
        .expect("export_docx must succeed while skipping ks.db and corrupt images");

        assert!(res.warnings.contains(&"asset_skipped".to_string()));
        let mut archive = ZipArchive::new(std::fs::File::open(&out_docx).unwrap()).unwrap();
        let mut media_names = Vec::new();
        for idx in 0..archive.len() {
            let mut entry = archive.by_index(idx).unwrap();
            let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
            if name.starts_with("word/media/") {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                assert!(
                    !bytes.windows(17).any(|w| w == b"SECRET_DB_PAYLOAD"),
                    "ks.db payload must never be embedded into DOCX archive"
                );
                media_names.push(name);
            }
        }
        assert_eq!(media_names.len(), 2, "expected only GoodLocal and GoodData media in DOCX: {media_names:?}");
        assert!(
            media_names.iter().all(|n| n.ends_with(".png")),
            "unexpected non-PNG media entry in DOCX: {media_names:?}"
        );
    }
}
