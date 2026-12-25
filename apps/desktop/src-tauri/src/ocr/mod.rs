//! Neutral cross-platform OS Native OCR & Vision LLM fallback engine.
//!
//! Platform backends:
//! - Windows: WinRT `Windows::Media::Ocr::OcrEngine` (`windows 0.62`, zero extra binary size)
//! - macOS: Apple `Vision` (`VNRecognizeTextRequest` Accurate via `objc2` + `CoreGraphics`)
//! - Linux: `tesseract` CLI TSV (`chi_sim+eng` / `eng`) when installed on `PATH`
//! - Universal fallback: multimodal Vision LLM transcription closure when OS native OCR
//!   is unavailable or lacks installed recognizer language packs.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::fmt;
use std::future::Future;
use std::path::Path;

use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{AppError, AppResult};

#[cfg(any(target_os = "windows", test))]
pub(crate) const MISSING_WINDOWS_OCR_PACK_MESSAGE: &str = "Windows OCR language pack is not installed. Install Chinese/English OCR under Windows Settings → Time & language → Language & region (or configure a Vision LLM in Settings → Models).";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLineBlock {
    pub text: String,
    /// `[x0, y0, x1, y1]` in top-left image pixel coordinates.
    pub bbox: [f64; 4],
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrPageOutput {
    pub page: u32,
    pub text: String,
    pub blocks: Vec<OcrLineBlock>,
    /// `"windows_winrt"` | `"macos_vision"` | `"linux_tesseract"` | `"vision_llm"`
    pub backend: &'static str,
}

impl OcrPageOutput {
    /// Builds a structured `OcrPageOutput` from verbatim Vision LLM transcription text.
    pub fn from_vision_text(
        page: u32,
        text: String,
        image_width: u32,
        image_height: u32,
    ) -> Self {
        let w = (image_width.max(1)) as f64;
        let h = (image_height.max(1)) as f64;
        let lines: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|ln| !ln.is_empty())
            .map(ToOwned::to_owned)
            .collect();

        let line_count = lines.len().max(1) as f64;
        let band_h = (h / line_count).max(1.0);
        let blocks: Vec<OcrLineBlock> = lines
            .iter()
            .enumerate()
            .map(|(idx, ln)| {
                let y0 = ((idx as f64) * band_h).clamp(0.0, h);
                let y1 = (((idx + 1) as f64) * band_h)
                    .clamp(0.0, h)
                    .max((y0 + 1.0).min(h));
                OcrLineBlock {
                    text: ln.clone(),
                    bbox: [0.0, y0, w, y1],
                    confidence: 0.85,
                }
            })
            .collect();

        let normalized_text = lines.join("\n");
        Self {
            page,
            text: normalized_text,
            blocks,
            backend: "vision_llm",
        }
    }
}

/// Metadata emitted by `sidecar/ks_sidecar/parsers.py` in `pending_ocr_pages`
/// for scanned or garbled PDF pages staged as 150-DPI PNGs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingOcrPage {
    pub page: u32,
    pub image_path: String,
    pub page_width_pt: f64,
    pub page_height_pt: f64,
    pub pix_width: u32,
    pub pix_height: u32,
    #[serde(default)]
    pub replace_native_garbled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeOcrError {
    FileNotFound(String),
    MissingLanguagePack(String),
    BackendUnavailable(String),
    DecodeFailed(String),
    EngineFailed(String),
}

impl NativeOcrError {
    /// Returns `true` when OS native OCR cannot run due to missing language packs
    /// or absent OS OCR runtime (triggering Vision LLM fallback when configured).
    pub fn is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::MissingLanguagePack(_) | Self::BackendUnavailable(_)
        )
    }

    pub fn into_app_error(self) -> AppError {
        match self {
            Self::FileNotFound(path) => AppError::file_not_found(&path),
            Self::MissingLanguagePack(msg)
            | Self::BackendUnavailable(msg)
            | Self::DecodeFailed(msg)
            | Self::EngineFailed(msg) => AppError::ocr_failed(msg),
        }
    }
}

impl fmt::Display for NativeOcrError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileNotFound(p) => write!(f, "File not found: {p}"),
            Self::MissingLanguagePack(msg)
            | Self::BackendUnavailable(msg)
            | Self::DecodeFailed(msg)
            | Self::EngineFailed(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for NativeOcrError {}

impl From<NativeOcrError> for AppError {
    fn from(err: NativeOcrError) -> Self {
        err.into_app_error()
    }
}

pub(crate) struct DecodedOcrImage {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub rgba_bytes: Vec<u8>,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub width: u32,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    pub height: u32,
    pub orig_width: u32,
    pub orig_height: u32,
    #[cfg(target_os = "windows")]
    pub scale_back_x: f64,
    #[cfg(target_os = "windows")]
    pub scale_back_y: f64,
}

/// Decodes an image via the Rust `image` crate into opaque white-composited RGBA8 bytes,
/// proportionally downscaling when `max(orig_width, orig_height) > max_dim` and returning
/// `(scale_back_x, scale_back_y)` so OCR bounding boxes map back to original image pixels.
pub(crate) fn decode_image_rgba_for_ocr(
    path: &Path,
    max_dim: Option<u32>,
) -> Result<DecodedOcrImage, NativeOcrError> {
    if !path.is_file() {
        return Err(NativeOcrError::FileNotFound(path.display().to_string()));
    }

    let dyn_img = image::open(path).map_err(|e| {
        NativeOcrError::DecodeFailed(format!("Failed to decode image '{}': {e}", path.display()))
    })?;
    let orig_width = dyn_img.width();
    let orig_height = dyn_img.height();
    if orig_width == 0 || orig_height == 0 {
        return Err(NativeOcrError::DecodeFailed(format!(
            "Image '{}' has zero width or height ({orig_width}x{orig_height})",
            path.display()
        )));
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (max_dim, FilterType::Triangle);
        Ok(DecodedOcrImage {
            orig_width,
            orig_height,
        })
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        let (working_img, scale_back_x, scale_back_y) = match max_dim {
            Some(limit) if limit > 0 && orig_width.max(orig_height) > limit => {
                let scale = (limit as f64) / (orig_width.max(orig_height) as f64);
                let new_w = ((orig_width as f64 * scale).floor() as u32).clamp(1, limit);
                let new_h = ((orig_height as f64 * scale).floor() as u32).clamp(1, limit);
                let resized = dyn_img.resize_exact(new_w, new_h, FilterType::Triangle);
                (
                    resized,
                    (orig_width as f64) / (new_w as f64),
                    (orig_height as f64) / (new_h as f64),
                )
            }
            _ if orig_width.min(orig_height) < 300 && orig_width.max(orig_height) <= 1200 => {
                let new_w = orig_width.saturating_mul(2);
                let new_h = orig_height.saturating_mul(2);
                let upscaled = dyn_img.resize_exact(new_w, new_h, FilterType::Triangle);
                (upscaled, 0.5, 0.5)
            }
            _ => (dyn_img, 1.0, 1.0),
        };

        let mut rgba = working_img.to_rgba8();
        let width = rgba.width();
        let height = rgba.height();

        // Composite translucent pixels onto white so dark text on transparent PNG screenshots
        // maintains high contrast instead of turning black-on-black under premultiplied alpha.
        for px in rgba.chunks_exact_mut(4) {
            let a = u16::from(px[3]);
            if a < 255 {
                let inv_a = 255 - a;
                px[0] = ((u16::from(px[0]) * a + 255 * inv_a + 127) / 255) as u8;
                px[1] = ((u16::from(px[1]) * a + 255 * inv_a + 127) / 255) as u8;
                px[2] = ((u16::from(px[2]) * a + 255 * inv_a + 127) / 255) as u8;
                px[3] = 255;
            }
        }

        #[cfg(not(target_os = "windows"))]
        let _ = (scale_back_x, scale_back_y);

        Ok(DecodedOcrImage {
            rgba_bytes: rgba.into_raw(),
            width,
            height,
            orig_width,
            orig_height,
            #[cfg(target_os = "windows")]
            scale_back_x,
            #[cfg(target_os = "windows")]
            scale_back_y,
        })
    }
}

fn is_cjk_no_space_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x2FFF // CJK Radicals / Kangxi
        | 0x3000..=0x303F // CJK Symbols & Punctuation
        | 0x3040..=0x30FF // Hiragana & Katakana
        | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xF900..=0xFAFF // CJK Compatibility Ideographs
        | 0xFE30..=0xFE4F // CJK Compatibility Forms
        | 0xFF00..=0xFFEF // Halfwidth and Fullwidth Forms
        | 0x20000..=0x2FA1F // CJK Extensions B..F & Supplement
    )
}

/// Joins OCR word tokens into a single line, omitting artificial spaces between adjacent
/// CJK characters while preserving single spaces around ASCII/Latin words.
pub(crate) fn join_ocr_words(words: &[&str]) -> String {
    let mut out = String::new();
    let mut prev_last: Option<char> = None;

    for raw in words {
        let word = raw.trim();
        if word.is_empty() {
            continue;
        }
        let Some(first_ch) = word.chars().next() else {
            continue;
        };

        if let Some(prev_ch) = prev_last {
            let omit_space = (is_cjk_no_space_char(prev_ch) && is_cjk_no_space_char(first_ch))
                || matches!(first_ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')
                || matches!(prev_ch, '(' | '[');
            if !omit_space {
                out.push(' ');
            }
        }

        out.push_str(word);
        prev_last = word.chars().last();
    }

    out
}

/// Parses Tesseract CLI `tsv` output (`level == 4` line bboxes + `level == 5` words or
/// direct `level == 4` text) into top-left pixel `OcrLineBlock`s.
#[allow(dead_code)]
pub(crate) fn parse_tesseract_tsv(
    tsv: &str,
    max_width: f64,
    max_height: f64,
) -> Vec<OcrLineBlock> {
    #[derive(Default)]
    struct LineAcc {
        key: (i32, i32, i32, i32),
        line_bbox: Option<[f64; 4]>,
        direct_line_text: String,
        words: Vec<String>,
        word_min_x: f64,
        word_min_y: f64,
        word_max_x: f64,
        word_max_y: f64,
        has_word_bbox: bool,
        conf_sum: f64,
        conf_count: usize,
    }

    let mut lines: Vec<LineAcc> = Vec::new();
    let w_bound = max_width.max(1.0);
    let h_bound = max_height.max(1.0);

    for (row_idx, raw_line) in tsv.lines().enumerate() {
        if row_idx == 0 && raw_line.starts_with("level\t") {
            continue;
        }
        let cols: Vec<&str> = raw_line.splitn(12, '\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let Ok(level) = cols[0].trim().parse::<i32>() else {
            continue;
        };
        if level != 4 && level != 5 {
            continue;
        }

        let page_num = cols[1].trim().parse::<i32>().unwrap_or(1);
        let block_num = cols[2].trim().parse::<i32>().unwrap_or(0);
        let par_num = cols[3].trim().parse::<i32>().unwrap_or(0);
        let line_num = cols[4].trim().parse::<i32>().unwrap_or(0);
        let key = (page_num, block_num, par_num, line_num);

        let left = cols[6].trim().parse::<f64>().unwrap_or(0.0);
        let top = cols[7].trim().parse::<f64>().unwrap_or(0.0);
        let width = cols[8].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
        let height = cols[9].trim().parse::<f64>().unwrap_or(0.0).max(0.0);
        let conf_raw = cols[10].trim().parse::<f64>().unwrap_or(-1.0);
        let text = cols[11].trim();

        let acc = if let Some(existing) = lines.iter_mut().find(|entry| entry.key == key) {
            existing
        } else {
            lines.push(LineAcc {
                key,
                word_min_x: f64::INFINITY,
                word_min_y: f64::INFINITY,
                word_max_x: f64::NEG_INFINITY,
                word_max_y: f64::NEG_INFINITY,
                ..LineAcc::default()
            });
            lines.last_mut().expect("just pushed LineAcc")
        };

        if level == 4 {
            if width > 0.0 && height > 0.0 {
                acc.line_bbox = Some([left, top, left + width, top + height]);
            }
            if !text.is_empty() {
                acc.direct_line_text = text.to_string();
                if conf_raw >= 0.0 {
                    let norm_c = if conf_raw > 1.0 {
                        (conf_raw / 100.0).clamp(0.0, 1.0)
                    } else {
                        conf_raw.clamp(0.0, 1.0)
                    };
                    acc.conf_sum += norm_c;
                    acc.conf_count += 1;
                }
            }
        } else if level == 5 && !text.is_empty() {
            acc.words.push(text.to_string());
            if width > 0.0 && height > 0.0 {
                acc.word_min_x = acc.word_min_x.min(left);
                acc.word_min_y = acc.word_min_y.min(top);
                acc.word_max_x = acc.word_max_x.max(left + width);
                acc.word_max_y = acc.word_max_y.max(top + height);
                acc.has_word_bbox = true;
            }
            if conf_raw >= 0.0 {
                let norm_c = if conf_raw > 1.0 {
                    (conf_raw / 100.0).clamp(0.0, 1.0)
                } else {
                    conf_raw.clamp(0.0, 1.0)
                };
                acc.conf_sum += norm_c;
                acc.conf_count += 1;
            }
        }
    }

    let mut out = Vec::with_capacity(lines.len());
    for acc in lines {
        let joined = if !acc.words.is_empty() {
            let refs: Vec<&str> = acc.words.iter().map(String::as_str).collect();
            join_ocr_words(&refs)
        } else {
            acc.direct_line_text.trim().to_string()
        };
        if joined.is_empty() {
            continue;
        }

        let raw_bbox = if let Some(lb) = acc.line_bbox {
            lb
        } else if acc.has_word_bbox {
            [
                acc.word_min_x,
                acc.word_min_y,
                acc.word_max_x,
                acc.word_max_y,
            ]
        } else {
            [0.0, 0.0, w_bound, h_bound]
        };

        let x0 = raw_bbox[0].clamp(0.0, w_bound);
        let y0 = raw_bbox[1].clamp(0.0, h_bound);
        let x1 = raw_bbox[2]
            .clamp(0.0, w_bound)
            .max((x0 + 1.0).min(w_bound));
        let y1 = raw_bbox[3]
            .clamp(0.0, h_bound)
            .max((y0 + 1.0).min(h_bound));

        let confidence = if acc.conf_count > 0 {
            let mean = (acc.conf_sum / (acc.conf_count as f64)).clamp(0.01, 1.0);
            (mean * 1000.0).round() / 1000.0
        } else {
            0.85
        };

        out.push(OcrLineBlock {
            text: joined,
            bbox: [x0, y0, x1, y1],
            confidence,
        });
    }

    out
}

/// Returns `true` when the current OS has a ready native local OCR engine
/// (Windows WinRT OCR pack installed, macOS Vision framework, or Linux `tesseract` on `PATH`).
pub fn is_native_ocr_available() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::is_native_ocr_available()
    }
    #[cfg(target_os = "macos")]
    {
        macos::is_native_ocr_available()
    }
    #[cfg(target_os = "linux")]
    {
        linux::is_native_ocr_available()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// Runs synchronous OS native OCR on `path` (call directly on a blocking worker or via
/// [`recognize_image_native_async`] / [`recognize_image_with_vision_fallback`]).
pub fn recognize_image_native(path: &Path, page: u32) -> Result<OcrPageOutput, NativeOcrError> {
    #[cfg(target_os = "windows")]
    {
        windows::recognize_image_native(path, page)
    }
    #[cfg(target_os = "macos")]
    {
        macos::recognize_image_native(path, page)
    }
    #[cfg(target_os = "linux")]
    {
        linux::recognize_image_native(path, page)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (path, page);
        Err(NativeOcrError::BackendUnavailable(
            "Native OS OCR is not supported on this target platform".to_string(),
        ))
    }
}

/// Runs [`recognize_image_native`] on Tokio's blocking thread pool.
#[allow(dead_code)]
pub async fn recognize_image_native_async(
    path: &Path,
    page: u32,
) -> Result<OcrPageOutput, NativeOcrError> {
    let path_buf = path.to_path_buf();
    tokio::task::spawn_blocking(move || recognize_image_native(&path_buf, page))
        .await
        .map_err(|join_err| {
            NativeOcrError::EngineFailed(format!("Native OCR blocking task panicked: {join_err}"))
        })?
}

/// Coordinates native OS OCR with an async Vision LLM fallback closure.
///
/// - When native OCR succeeds, returns the native [`OcrPageOutput`] immediately without invoking
///   `vision_fallback`.
/// - When native OCR fails with an unavailability error (`MissingLanguagePack` or
///   `BackendUnavailable`), invokes `vision_fallback()`:
///   - `Ok(Some(output))` -> returns `output` with `backend = "vision_llm"` and `page = page`;
///   - `Ok(None)` (no Vision LLM configured) -> returns the actionable native `AppError`;
///   - `Err(vision_err)` -> propagates `cancelled` directly or combines both errors into
///     `AppError::ocr_failed`.
/// - When native OCR fails due to missing/corrupt input (`FileNotFound`, `DecodeFailed`), returns
///   the structured `AppError` immediately without invoking `vision_fallback`.
pub async fn recognize_image_with_vision_fallback<F, Fut>(
    path: &Path,
    page: u32,
    vision_fallback: F,
) -> AppResult<OcrPageOutput>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<Option<OcrPageOutput>>>,
{
    recognize_with_native_and_vision_fallback(path, page, recognize_image_native, vision_fallback)
        .await
}

/// Testable coordinator accepting a custom synchronous native OCR function alongside the async
/// Vision LLM fallback closure.
pub async fn recognize_with_native_and_vision_fallback<N, F, Fut>(
    path: &Path,
    page: u32,
    native_fn: N,
    vision_fallback: F,
) -> AppResult<OcrPageOutput>
where
    N: FnOnce(&Path, u32) -> Result<OcrPageOutput, NativeOcrError> + Send + 'static,
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<Option<OcrPageOutput>>>,
{
    let path_buf = path.to_path_buf();
    let native_res = tokio::task::spawn_blocking(move || native_fn(&path_buf, page))
        .await
        .map_err(|join_err| {
            AppError::ocr_failed(format!("Native OCR blocking task failed: {join_err}"))
        })?;

    match native_res {
        Ok(output) => Ok(output),
        Err(native_err) if native_err.is_unavailable() => match vision_fallback().await {
            Ok(Some(mut vision_out)) => {
                vision_out.page = page;
                vision_out.backend = "vision_llm";
                Ok(vision_out)
            }
            Ok(None) => Err(native_err.into_app_error()),
            Err(vision_err) if vision_err.code == "cancelled" => Err(vision_err),
            Err(vision_err) => Err(AppError::ocr_failed(format!(
                "{native_err}; Vision LLM fallback failed: {}",
                vision_err.message
            ))),
        },
        Err(other_err) => Err(other_err.into_app_error()),
    }
}

/// Returns `true` when either OS native OCR or a configured multimodal Vision LLM is ready.
pub fn is_ocr_ready(state: &crate::state::AppState) -> bool {
    is_native_ocr_available()
        || crate::llm::vision_bridge::has_configured_vision_model(&state.db, state.secrets.as_ref())
}

/// Recognizes text on `path` for `state` using OS native OCR first and seamlessly falling back
/// to the configured multimodal Vision LLM when native OS OCR is unavailable.
pub async fn recognize_image_for_state(
    state: &crate::state::AppState,
    path: &Path,
    page: u32,
) -> AppResult<OcrPageOutput> {
    recognize_import_page(state, path, page, true).await
}

/// Scanned PDF pages follow the same explicit opt-in as image enrichment.
pub async fn recognize_import_page(
    state: &crate::state::AppState,
    path: &Path,
    page: u32,
    allow_vision: bool,
) -> AppResult<OcrPageOutput> {
    recognize_image_with_vision_fallback(path, page, || {
        vision_if_enabled(allow_vision, || {
            crate::llm::vision_bridge::transcribe_image_ocr(
                &state.llm,
                &state.db,
                state.secrets.as_ref(),
                path,
                page,
            )
        })
    })
    .await
}

async fn vision_if_enabled<F, Fut>(
    allow_vision: bool,
    fallback: F,
) -> AppResult<Option<OcrPageOutput>>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<Option<OcrPageOutput>>>,
{
    if allow_vision {
        fallback().await
    } else {
        Ok(None)
    }
}

fn round2(val: f64) -> f64 {
    (val * 100.0).round() / 100.0
}

fn scale_pixel_bbox_to_pdf_points(bbox: [f64; 4], pending: &PendingOcrPage) -> [f64; 4] {
    let pw_pt = pending.page_width_pt.max(1.0);
    let ph_pt = pending.page_height_pt.max(1.0);
    let pix_w = (pending.pix_width.max(1)) as f64;
    let pix_h = (pending.pix_height.max(1)) as f64;

    let sx = pw_pt / pix_w;
    let sy = ph_pt / pix_h;

    let x0 = round2((bbox[0] * sx).clamp(0.0, pw_pt));
    let y0 = round2((bbox[1] * sy).clamp(0.0, ph_pt));
    let x1 = round2((bbox[2] * sx).clamp(0.0, pw_pt)).max(x0);
    let y1 = round2((bbox[3] * sy).clamp(0.0, ph_pt)).max(y0);
    [x0, y0, x1, y1]
}

fn is_promotable_ocr_heading(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let char_count = collapsed.chars().count();
    if !(2..80).contains(&char_count) {
        return None;
    }
    if collapsed.starts_with(['•', '·', '-', '—', '*']) {
        return None;
    }
    let meaningful = collapsed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || ('\u{4E00}'..='\u{9FFF}').contains(c))
        .count();
    if meaningful < 2 {
        return None;
    }
    // Reject lines composed purely of digits, punctuation, and whitespace (e.g. page numbers / dates).
    let has_letter_or_cjk = collapsed
        .chars()
        .any(|c| c.is_ascii_alphabetic() || ('\u{4E00}'..='\u{9FFF}').contains(&c));
    if !has_letter_or_cjk {
        return None;
    }
    Some(collapsed)
}

fn section_contains_block_for_page(sec: &Value, target_page: i64) -> bool {
    sec.get("blocks")
        .and_then(Value::as_array)
        .is_some_and(|blks| {
            blks.iter()
                .any(|b| b.get("page").and_then(Value::as_i64) == Some(target_page))
        })
}

fn find_existing_page_path(sections: &[Value], target_page: i64, prefix: &mut Vec<usize>) -> bool {
    for (idx, sec) in sections.iter().enumerate() {
        prefix.push(idx);
        if let Some(children) = sec.get("children").and_then(Value::as_array)
            && find_existing_page_path(children, target_page, prefix)
        {
            return true;
        }
        if section_contains_block_for_page(sec, target_page) {
            return true;
        }
        prefix.pop();
    }
    false
}

fn deepest_matching_depth(sections: &[Value], target_page: i64, depth: usize) -> Option<usize> {
    let mut best: Option<usize> = None;
    for sec in sections {
        let p_start = sec.get("page_start").and_then(Value::as_i64).unwrap_or(1);
        let p_end = sec
            .get("page_end")
            .and_then(Value::as_i64)
            .unwrap_or(p_start);
        if p_start <= target_page && target_page <= p_end {
            best = Some(best.map_or(depth, |cur| cur.max(depth)));
        }
        if let Some(children) = sec.get("children").and_then(Value::as_array)
            && let Some(child_best) = deepest_matching_depth(children, target_page, depth + 1)
        {
            best = Some(best.map_or(child_best, |cur| cur.max(child_best)));
        }
    }
    best
}

fn find_section_path_at_depth(
    sections: &[Value],
    target_page: i64,
    cur_depth: usize,
    want_depth: usize,
    prefix: &mut Vec<usize>,
) -> bool {
    // Reverse scan picks the last matching TOC entry at `want_depth` when two sibling
    // sections start on the same PDF page (matching `_build_pdf_sections_from_toc`).
    for (idx, sec) in sections.iter().enumerate().rev() {
        prefix.push(idx);
        if cur_depth < want_depth
            && let Some(children) = sec.get("children").and_then(Value::as_array)
            && find_section_path_at_depth(children, target_page, cur_depth + 1, want_depth, prefix)
        {
            return true;
        }
        if cur_depth == want_depth {
            let p_start = sec.get("page_start").and_then(Value::as_i64).unwrap_or(1);
            let p_end = sec
                .get("page_end")
                .and_then(Value::as_i64)
                .unwrap_or(p_start);
            if p_start <= target_page && target_page <= p_end {
                return true;
            }
        }
        prefix.pop();
    }
    false
}

fn get_section_by_path_mut<'a>(sections: &'a mut [Value], path: &[usize]) -> Option<&'a mut Value> {
    let (&first, rest) = path.split_first()?;
    let mut cur = sections.get_mut(first)?;
    for &idx in rest {
        let children = cur.get_mut("children")?.as_array_mut()?;
        cur = children.get_mut(idx)?;
    }
    Some(cur)
}

fn find_target_pdf_section_mut(
    sections: &mut [Value],
    target_page: i64,
) -> Option<&mut Value> {
    let mut path = Vec::new();
    if find_existing_page_path(sections, target_page, &mut path) {
        return get_section_by_path_mut(sections, &path);
    }
    path.clear();
    if let Some(max_depth) = deepest_matching_depth(sections, target_page, 0)
        && find_section_path_at_depth(sections, target_page, 0, max_depth, &mut path)
    {
        return get_section_by_path_mut(sections, &path);
    }
    sections.last_mut()
}

fn collect_doctree_text(sections: &[Value], out: &mut String) {
    for sec in sections {
        if let Some(t) = sec.get("title").and_then(Value::as_str)
            && !t.is_empty()
        {
            out.push_str(t);
            out.push('\n');
        }
        if let Some(blocks) = sec.get("blocks").and_then(Value::as_array) {
            for blk in blocks {
                if let Some(t) = blk.get("text").and_then(Value::as_str)
                    && !t.is_empty()
                {
                    out.push_str(t);
                    out.push('\n');
                }
            }
        }
        if let Some(children) = sec.get("children").and_then(Value::as_array) {
            collect_doctree_text(children, out);
        }
    }
}

fn detect_pdf_doctree_lang(text: &str) -> Option<&'static str> {
    let mut cjk_count = 0usize;
    let mut latin_count = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            cjk_count += 1;
        } else if ch.is_ascii_alphabetic() {
            latin_count += 1;
        }
    }
    if cjk_count + latin_count == 0 {
        return None;
    }
    if cjk_count >= 5 && latin_count >= 15 {
        Some("zh-en")
    } else if cjk_count >= latin_count {
        Some("zh")
    } else {
        Some("en")
    }
}

/// Injects recognized OCR blocks for staged scanned/garbled PDF pages back into a `DocTree` JSON
/// value, scaling pixel bounding boxes back to PDF point coordinates, replacing garbled native
/// text layers when `replace_native_garbled` is set, and promoting generic `"Page N"` section
/// titles to the first clean `< 80` character OCR heading line.
pub fn inject_pdf_ocr_pages(doctree: &mut Value, pages: &[(PendingOcrPage, OcrPageOutput)]) {
    if pages.is_empty() {
        return;
    }

    if let Some(sections) = doctree.get_mut("sections").and_then(Value::as_array_mut) {
        for (pending, ocr_out) in pages {
            let page_i64 = i64::from(pending.page);
            let has_ocr_content = ocr_out.blocks.iter().any(|b| !b.text.trim().is_empty())
                || !ocr_out.text.trim().is_empty();
            if !has_ocr_content {
                continue;
            }

            if sections.is_empty() {
                sections.push(json!({
                    "title": format!("Page {}", pending.page),
                    "level": 1,
                    "page_start": pending.page,
                    "page_end": pending.page,
                    "blocks": [],
                    "children": [],
                }));
            }

            let Some(target_sec) = find_target_pdf_section_mut(sections, page_i64) else {
                continue;
            };

            if let Some(sec_obj) = target_sec.as_object_mut() {
                if !sec_obj.contains_key("blocks") || !sec_obj["blocks"].is_array() {
                    sec_obj.insert("blocks".to_string(), Value::Array(Vec::new()));
                }
                if let Some(blocks_arr) = sec_obj.get_mut("blocks").and_then(Value::as_array_mut) {
                    if pending.replace_native_garbled {
                        blocks_arr.retain(|blk| {
                            !(blk.get("page").and_then(Value::as_i64) == Some(page_i64)
                                && blk.get("type").and_then(Value::as_str) == Some("text")
                                && blk.get("source").and_then(Value::as_str) == Some("native"))
                        });
                    }

                    let mut injected_any = false;
                    for blk in &ocr_out.blocks {
                        let clean_text = blk.text.trim();
                        if clean_text.is_empty() {
                            continue;
                        }
                        let scaled = scale_pixel_bbox_to_pdf_points(blk.bbox, pending);
                        blocks_arr.push(json!({
                            "type": "text",
                            "text": clean_text,
                            "page": pending.page,
                            "bbox": scaled,
                            "source": "ocr",
                            "image_path": Value::Null,
                            "slide_image_path": Value::Null,
                        }));
                        injected_any = true;
                    }

                    if !injected_any {
                        let fallback_txt = ocr_out.text.trim();
                        if !fallback_txt.is_empty() {
                            blocks_arr.push(json!({
                                "type": "text",
                                "text": fallback_txt,
                                "page": pending.page,
                                "bbox": Value::Null,
                                "source": "ocr",
                                "image_path": Value::Null,
                                "slide_image_path": Value::Null,
                            }));
                        }
                    }
                }

                let generic_title = format!("Page {}", pending.page);
                let is_generic = sec_obj
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.trim() == generic_title);
                if is_generic {
                    let promoted = ocr_out
                        .blocks
                        .iter()
                        .find_map(|b| is_promotable_ocr_heading(&b.text))
                        .or_else(|| ocr_out.text.lines().find_map(is_promotable_ocr_heading));
                    if let Some(new_title) = promoted {
                        sec_obj.insert("title".to_string(), Value::String(new_title));
                    }
                }
            }
        }
    }

    // Refresh `lang` over full DocTree text so scanned PDFs gain accurate language metadata.
    let mut gathered = String::new();
    if let Some(sections) = doctree.get("sections").and_then(Value::as_array) {
        collect_doctree_text(sections, &mut gathered);
    }
    if let Some(detected) = detect_pdf_doctree_lang(&gathered)
        && let Some(root_obj) = doctree.as_object_mut()
    {
        root_obj.insert("lang".to_string(), Value::String(detected.to_string()));
    }

    if let Some(root_obj) = doctree.as_object_mut() {
        root_obj.remove("pending_ocr_pages");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba, RgbaImage};
    #[cfg(target_os = "windows")]
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[cfg(target_os = "windows")]
    fn sidecar_ocr_fixture_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../sidecar/tests/fixtures/ocr_sample.png")
    }

    #[test]
    fn smart_cjk_ascii_word_spacing_preserves_english_and_compacts_cjk() {
        assert_eq!(
            join_ocr_words(&["机", "器", "学", "习", "与", "向", "量", "检", "索"]),
            "机器学习与向量检索"
        );
        assert_eq!(
            join_ocr_words(&["KnowStar", "OCR", "Verification"]),
            "KnowStar OCR Verification"
        );
        assert_eq!(
            join_ocr_words(&["Chapter", "2", "机", "器", "学", "习", "BGE-M3", "模", "型"]),
            "Chapter 2 机器学习 BGE-M3 模型"
        );
    }

    #[test]
    fn tesseract_tsv_parser_handles_level4_bboxes_and_level5_words() {
        let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t800\t400\t-1\t
4\t1\t1\t1\t1\t0\t48\t60\t420\t36\t-1\t
5\t1\t1\t1\t1\t1\t48\t62\t180\t32\t96.5\tKnowStar
5\t1\t1\t1\t1\t2\t240\t62\t95\t32\t94.0\tOCR
4\t1\t1\t1\t2\t0\t50\t120\t360\t34\t-1\t
5\t1\t1\t1\t2\t1\t50\t120\t90\t34\t92.0\t机器
5\t1\t1\t1\t2\t2\t145\t120\t90\t34\t93.0\t学习
";
        let blocks = parse_tesseract_tsv(tsv, 800.0, 400.0);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "KnowStar OCR");
        assert_eq!(blocks[0].bbox, [48.0, 60.0, 468.0, 96.0]);
        assert!(blocks[0].confidence > 0.90 && blocks[0].confidence <= 1.0);
        assert_eq!(blocks[1].text, "机器学习");
        assert_eq!(blocks[1].bbox, [50.0, 120.0, 410.0, 154.0]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_language_priority_prefers_cjk_over_english() {
        let tags = ["en-US", "fr-FR", "zh-Hant-TW", "zh-Hans-CN"];
        assert_eq!(
            windows::select_cjk_preferred_language_index(&tags),
            Some(3),
            "zh-Hans-CN must take top priority for bilingual CJK+English recognition"
        );
        let hant_only = ["en-US", "zh-TW"];
        assert_eq!(
            windows::select_cjk_preferred_language_index(&hant_only),
            Some(1)
        );
        let latin_only = ["de-DE", "en-GB"];
        assert_eq!(windows::select_cjk_preferred_language_index(&latin_only), None);
        assert_eq!(windows::select_fallback_language_index(&latin_only), Some(1));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_native_ocr_recognizes_real_fixture_and_blank_images() {
        assert!(
            is_native_ocr_available(),
            "Expected WinRT OcrEngine recognizer pack to be available on Windows host"
        );

        let fixture = sidecar_ocr_fixture_path();
        assert!(
            fixture.is_file(),
            "Expected real OCR fixture at {}",
            fixture.display()
        );

        let out = recognize_image_native(&fixture, 1)
            .expect("WinRT native OCR should recognize ocr_sample.png");
        assert_eq!(out.page, 1);
        assert_eq!(out.backend, "windows_winrt");
        let upper = out.text.to_ascii_uppercase();
        assert!(
            upper.contains("KNOWSTAR") || upper.contains("OCR") || upper.contains("VERIFICATION"),
            "Expected English line from ocr_sample.png, got: {:?}",
            out.text
        );
        if windows::OcrEngineHasCjkPackForTest() {
            assert!(
                out.text.contains("机器学习") || out.text.contains("向量") || out.text.contains("检索"),
                "Expected Chinese line from ocr_sample.png with zh* pack installed, got: {:?}",
                out.text
            );
        }
        assert!(
            !out.blocks.is_empty(),
            "Expected non-empty OCR blocks with real bounding boxes"
        );
        for blk in &out.blocks {
            assert!(!blk.text.trim().is_empty());
            assert!(
                blk.bbox[2] > blk.bbox[0] && blk.bbox[3] > blk.bbox[1],
                "Invalid OCR block bbox: {:?}",
                blk.bbox
            );
            assert!(blk.confidence > 0.0 && blk.confidence <= 1.0);
        }

        // Blank image must return empty text and 0 blocks cleanly without error.
        let tmp = tempfile::tempdir().expect("tempdir");
        let blank_path = tmp.path().join("blank.png");
        let blank: RgbaImage = ImageBuffer::from_pixel(640, 320, Rgba([255, 255, 255, 255]));
        blank.save(&blank_path).expect("save blank png");

        let blank_out =
            recognize_image_native(&blank_path, 2).expect("blank image OCR should succeed");
        assert_eq!(blank_out.page, 2);
        assert!(blank_out.text.is_empty(), "expected empty text on blank image");
        assert!(blank_out.blocks.is_empty(), "expected 0 blocks on blank image");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_native_ocr_downscales_oversized_above_4096px_and_rescales_bbox() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let oversized_path = tmp.path().join("oversized_5000px.png");

        // 5000x900 exceeds WinRT OcrEngine::MaxImageDimension (4096).
        // Overlay a 1000px-wide render of `ocr_sample.png` near the right edge (x = 3900..4900)
        // so any valid recognized bbox MUST have x0 >= 3850 and x1 > 4150 in original pixel space
        // (impossible without 1/scale bbox rescaling because the downscaled bitmap width is <= 4096!).
        let fixture_img = image::open(sidecar_ocr_fixture_path())
            .expect("open ocr_sample.png")
            .thumbnail(1000, 600)
            .to_rgba8();
        let mut canvas: RgbaImage = ImageBuffer::from_pixel(5000, 900, Rgba([255, 255, 255, 255]));
        image::imageops::overlay(&mut canvas, &fixture_img, 3900, 180);
        canvas.save(&oversized_path).expect("save oversized png");

        let out = recognize_image_native(&oversized_path, 1)
            .expect("oversized >4096px image must be downscaled and recognized cleanly");
        let upper = out.text.to_ascii_uppercase();
        assert!(
            upper.contains("KNOWSTAR") || upper.contains("OCR") || upper.contains("VERIFICATION"),
            "Expected bilingual fixture text from 5000px image, got: {:?}",
            out.text
        );
        assert!(!out.blocks.is_empty());
        let min_x0 = out
            .blocks
            .iter()
            .map(|b| b.bbox[0])
            .fold(f64::INFINITY, f64::min);
        let max_x1 = out
            .blocks
            .iter()
            .map(|b| b.bbox[2])
            .fold(0.0_f64, f64::max);
        assert!(
            min_x0 >= 3850.0 && max_x1 > 4150.0 && max_x1 <= 5000.0,
            "Expected rescaled bbox in [3850..=5000] with x1 > 4150 in original 5000px coordinate space, got min_x0={min_x0}, max_x1={max_x1} (blocks={:?})",
            out.blocks
        );
    }

    #[test]
    fn missing_and_corrupt_files_return_structured_native_ocr_errors() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = tmp.path().join("does_not_exist.png");
        let err_missing = recognize_image_native(&missing, 1).unwrap_err();
        assert!(matches!(err_missing, NativeOcrError::FileNotFound(_)));
        assert!(!err_missing.is_unavailable());
        assert_eq!(err_missing.into_app_error().code, "file_not_found");

        let corrupt = tmp.path().join("corrupt.png");
        std::fs::write(&corrupt, b"not-a-valid-png-image").expect("write corrupt file");
        let err_corrupt = recognize_image_native(&corrupt, 1).unwrap_err();
        assert!(matches!(err_corrupt, NativeOcrError::DecodeFailed(_)));
        assert!(!err_corrupt.is_unavailable());
        assert_eq!(err_corrupt.into_app_error().code, "ocr_failed");
    }

    #[tokio::test]
    async fn vision_fallback_activates_only_on_native_unavailable() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let img_path = tmp.path().join("sample.png");
        let img: RgbaImage = ImageBuffer::from_pixel(320, 160, Rgba([255, 255, 255, 255]));
        img.save(&img_path).expect("save sample png");

        // 1. MissingLanguagePack + configured Vision LLM -> returns vision_llm output.
        let fallback_called = AtomicBool::new(false);
        let res = recognize_with_native_and_vision_fallback(
            &img_path,
            3,
            |_p, _pg| {
                Err(NativeOcrError::MissingLanguagePack(
                    MISSING_WINDOWS_OCR_PACK_MESSAGE.to_string(),
                ))
            },
            || {
                fallback_called.store(true, Ordering::SeqCst);
                async {
                    Ok(Some(OcrPageOutput::from_vision_text(
                        3,
                        "第一章 线性代数\nEigenvalue Decomposition".to_string(),
                        320,
                        160,
                    )))
                }
            },
        )
        .await
        .expect("Vision fallback should recover when native OCR pack is missing");

        assert!(fallback_called.load(Ordering::SeqCst));
        assert_eq!(res.page, 3);
        assert_eq!(res.backend, "vision_llm");
        assert_eq!(res.blocks.len(), 2);
        assert!(res.text.contains("线性代数"));
        assert!(res.text.contains("Eigenvalue Decomposition"));

        let blocked = recognize_with_native_and_vision_fallback(
            &img_path,
            3,
            |_p, _pg| Err(NativeOcrError::MissingLanguagePack("unavailable".into())),
            || {
                vision_if_enabled(false, || async {
                    panic!("disabled OCR must not invoke the model")
                })
            },
        )
        .await;
        assert!(blocked.is_err());

        // 2. BackendUnavailable + NO Vision LLM configured (Ok(None)) -> preserves actionable native error.
        let unconfigured_err = recognize_with_native_and_vision_fallback(
            &img_path,
            1,
            |_p, _pg| {
                Err(NativeOcrError::MissingLanguagePack(
                    MISSING_WINDOWS_OCR_PACK_MESSAGE.to_string(),
                ))
            },
            || async { Ok(None) },
        )
        .await
        .unwrap_err();
        assert_eq!(unconfigured_err.code, "ocr_failed");
        assert!(unconfigured_err.message.contains("Windows Settings"));

        // 3. FileNotFound -> Vision fallback must NOT be called.
        let called_on_missing = AtomicBool::new(false);
        let missing_err = recognize_with_native_and_vision_fallback(
            &tmp.path().join("missing.png"),
            1,
            recognize_image_native,
            || {
                called_on_missing.store(true, Ordering::SeqCst);
                async { Ok(None) }
            },
        )
        .await
        .unwrap_err();
        assert_eq!(missing_err.code, "file_not_found");
        assert!(!called_on_missing.load(Ordering::SeqCst));

        // 4. Real native OCR success on Windows -> Vision fallback must NOT be called.
        #[cfg(target_os = "windows")]
        {
            let fixture = sidecar_ocr_fixture_path();
            let called_on_native_ok = AtomicBool::new(false);
            let real_out = recognize_image_with_vision_fallback(&fixture, 1, || {
                called_on_native_ok.store(true, Ordering::SeqCst);
                async { Ok(None) }
            })
            .await
            .expect("real native WinRT OCR should succeed without fallback");
            assert_eq!(real_out.backend, "windows_winrt");
            assert!(!called_on_native_ok.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn inject_pdf_ocr_pages_scales_bboxes_replaces_garbled_and_promotes_titles() {
        let mut doctree = json!({
            "title": "Scanned Textbook",
            "kind": "pdf",
            "lang": Value::Null,
            "page_count": 2,
            "sections": [
                {
                    "title": "Page 1",
                    "level": 1,
                    "page_start": 1,
                    "page_end": 1,
                    "blocks": [],
                    "children": []
                },
                {
                    "title": "Page 2",
                    "level": 1,
                    "page_start": 2,
                    "page_end": 2,
                    "blocks": [
                        {
                            "type": "text",
                            "text": "ÐÅÏ¢ÂÛÃû³Æ ÄÚÈÝ¸ÅÊö",
                            "page": 2,
                            "bbox": Value::Null,
                            "source": "native"
                        },
                        {
                            "type": "image",
                            "text": Value::Null,
                            "page": 2,
                            "bbox": [20.0, 40.0, 200.0, 180.0],
                            "source": "native",
                            "image_path": "/tmp/fig.png"
                        }
                    ],
                    "children": []
                }
            ],
            "warnings": ["garbled_pdf_text_ocr_fallback"],
            "pending_ocr_pages": [{"page": 1}, {"page": 2}]
        });

        let pages = vec![
            (
                PendingOcrPage {
                    page: 1,
                    image_path: "/tmp/ocr_page_1.png".to_string(),
                    page_width_pt: 600.0,
                    page_height_pt: 800.0,
                    pix_width: 1200,
                    pix_height: 1600,
                    replace_native_garbled: false,
                },
                OcrPageOutput {
                    page: 1,
                    text: "Chapter 1 Gradient Descent\nGradient descent minimizes convex loss functions.".to_string(),
                    blocks: vec![
                        OcrLineBlock {
                            text: "Chapter 1 Gradient Descent".to_string(),
                            bbox: [100.0, 120.0, 600.0, 180.0],
                            confidence: 0.96,
                        },
                        OcrLineBlock {
                            text: "Gradient descent minimizes convex loss functions.".to_string(),
                            bbox: [100.0, 220.0, 900.0, 270.0],
                            confidence: 0.95,
                        },
                    ],
                    backend: "windows_winrt",
                },
            ),
            (
                PendingOcrPage {
                    page: 2,
                    image_path: "/tmp/ocr_page_2.png".to_string(),
                    page_width_pt: 595.28,
                    page_height_pt: 841.89,
                    pix_width: 1240,
                    pix_height: 1754,
                    replace_native_garbled: true,
                },
                OcrPageOutput {
                    page: 2,
                    text: "第二章 特征值与特征向量\n设矩阵 A 满足特征方程 Av = λv。".to_string(),
                    blocks: vec![
                        OcrLineBlock {
                            text: "第二章 特征值与特征向量".to_string(),
                            bbox: [124.0, 175.4, 620.0, 263.1],
                            confidence: 0.97,
                        },
                        OcrLineBlock {
                            text: "设矩阵 A 满足特征方程 Av = λv。".to_string(),
                            bbox: [124.0, 350.8, 930.0, 420.9],
                            confidence: 0.95,
                        },
                    ],
                    backend: "windows_winrt",
                },
            ),
        ];

        inject_pdf_ocr_pages(&mut doctree, &pages);

        assert!(doctree.get("pending_ocr_pages").is_none());
        assert_eq!(doctree["lang"], "zh-en");

        // Page 1: generic "Page 1" promoted, pixel bbox [100,120,600,180] scaled by 0.5 -> [50,60,300,90]
        let sec1 = &doctree["sections"][0];
        assert_eq!(sec1["title"], "Chapter 1 Gradient Descent");
        let sec1_blocks = sec1["blocks"].as_array().unwrap();
        assert_eq!(sec1_blocks.len(), 2);
        assert_eq!(sec1_blocks[0]["source"], "ocr");
        assert_eq!(sec1_blocks[0]["bbox"], json!([50.0, 60.0, 300.0, 90.0]));

        // Page 2: garbled native text block removed, figure image block preserved, title promoted!
        let sec2 = &doctree["sections"][1];
        assert_eq!(sec2["title"], "第二章 特征值与特征向量");
        let sec2_blocks = sec2["blocks"].as_array().unwrap();
        assert_eq!(sec2_blocks.len(), 3);
        assert_eq!(sec2_blocks[0]["type"], "image");
        assert_eq!(sec2_blocks[1]["source"], "ocr");
        assert_eq!(sec2_blocks[1]["text"], "第二章 特征值与特征向量");
        let b1 = sec2_blocks[1]["bbox"].as_array().unwrap();
        assert!((b1[0].as_f64().unwrap() - 59.53).abs() < 0.1);
        assert!((b1[1].as_f64().unwrap() - 84.19).abs() < 0.1);
        assert!(
            !sec2_blocks
                .iter()
                .any(|b| b["text"].as_str().unwrap_or("").contains("ÐÅÏ¢ÂÛ"))
        );
    }
}
