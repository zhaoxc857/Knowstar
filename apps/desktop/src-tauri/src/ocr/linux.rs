//! Linux native OCR backend powered by `tesseract` CLI (`chi_sim+eng` / `eng` TSV output).
//!
//! When `tesseract` is not installed on `PATH`, returns `NativeOcrError::BackendUnavailable`
//! so `recognize_image_with_vision_fallback` seamlessly activates multimodal Vision LLM OCR.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{
    NativeOcrError, OcrPageOutput, decode_image_rgba_for_ocr, parse_tesseract_tsv,
};

fn find_tesseract_binary() -> Option<PathBuf> {
    if let Some(path_os) = env::var_os("PATH") {
        for dir in env::split_paths(&path_os) {
            let candidate = dir.join("tesseract");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for fallback in ["/usr/bin/tesseract", "/usr/local/bin/tesseract"] {
        let p = PathBuf::from(fallback);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub(super) fn is_native_ocr_available() -> bool {
    find_tesseract_binary().is_some()
}

fn run_tesseract_tsv(bin: &Path, img_path: &Path, lang: &str) -> Result<String, String> {
    let output = Command::new(bin)
        .arg(img_path)
        .arg("stdout")
        .arg("-l")
        .arg(lang)
        .arg("quiet")
        .arg("tsv")
        .output()
        .map_err(|e| format!("Failed to spawn tesseract ({lang}): {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "tesseract ({lang}) exited with status {}: {stderr}",
            output.status
        ));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn recognize_image_native(
    path: &Path,
    page: u32,
) -> Result<OcrPageOutput, NativeOcrError> {
    // Validate file existence and image integrity consistently across platforms.
    let decoded = decode_image_rgba_for_ocr(path, None)?;

    let Some(tesseract_bin) = find_tesseract_binary() else {
        return Err(NativeOcrError::BackendUnavailable(
            "Tesseract OCR (`tesseract`) is not installed on PATH. Install `tesseract-ocr` \
             (`tesseract-ocr-chi-sim` + `tesseract-ocr-eng`) or configure a Vision LLM in Settings → Models."
                .to_string(),
        ));
    };

    let tsv = match run_tesseract_tsv(&tesseract_bin, path, "chi_sim+eng") {
        Ok(out) => out,
        Err(primary_err) => run_tesseract_tsv(&tesseract_bin, path, "eng").map_err(|fb_err| {
            NativeOcrError::EngineFailed(format!(
                "Tesseract OCR failed (`chi_sim+eng`: {primary_err}; `eng`: {fb_err})"
            ))
        })?,
    };

    let blocks = parse_tesseract_tsv(
        &tsv,
        decoded.orig_width as f64,
        decoded.orig_height as f64,
    );
    let full_text = blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    Ok(OcrPageOutput {
        page,
        text: full_text,
        blocks,
        backend: "linux_tesseract",
    })
}
