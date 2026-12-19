//! Windows native OCR backend powered by WinRT `Windows::Media::Ocr::OcrEngine`.

use std::path::Path;

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use super::{
    MISSING_WINDOWS_OCR_PACK_MESSAGE, NativeOcrError, OcrLineBlock, OcrPageOutput,
    decode_image_rgba_for_ocr, join_ocr_words,
};

/// Selects the best recognizer language index from BCP-47 tags for bilingual CJK + Latin text.
///
/// WinRT `zh-Hans*` / `zh-CN` / `zh*` recognizers natively recognize both Chinese characters
/// and English/Latin words, digits, and inline formulas, whereas `en-*` drops CJK characters.
///
/// Returns:
/// - `Some(idx)` for an explicit `zh*` override (highest priority before user profile fallback), or
/// - `None` when caller should try `TryCreateFromUserProfileLanguages()` next and then fall back
///   to `select_fallback_language_index`.
pub(crate) fn select_cjk_preferred_language_index(tags: &[&str]) -> Option<usize> {
    if let Some(idx) = tags.iter().position(|tag| {
        let lower = tag.trim().to_ascii_lowercase();
        lower.starts_with("zh-hans") || lower == "zh-cn" || lower.starts_with("zh-cn-")
    }) {
        return Some(idx);
    }
    tags.iter().position(|tag| {
        let lower = tag.trim().to_ascii_lowercase();
        lower == "zh" || lower.starts_with("zh-")
    })
}

/// Selects fallback recognizer language index (`en*` first, then any available pack)
/// when no `zh*` pack is installed and user profile languages could not initialize an engine.
pub(crate) fn select_fallback_language_index(tags: &[&str]) -> Option<usize> {
    if tags.is_empty() {
        return None;
    }
    if let Some(idx) = tags.iter().position(|tag| {
        let lower = tag.trim().to_ascii_lowercase();
        lower == "en" || lower.starts_with("en-")
    }) {
        return Some(idx);
    }
    Some(0)
}

fn collect_available_languages() -> Result<Vec<(String, Language)>, NativeOcrError> {
    let langs = OcrEngine::AvailableRecognizerLanguages().map_err(|e| {
        NativeOcrError::BackendUnavailable(format!(
            "Failed to query WinRT OcrEngine::AvailableRecognizerLanguages: {e}"
        ))
    })?;
    let count = langs.Size().map_err(|e| {
        NativeOcrError::BackendUnavailable(format!(
            "Failed to read WinRT AvailableRecognizerLanguages count: {e}"
        ))
    })?;
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if let Ok(lang) = langs.GetAt(idx) {
            let tag = lang
                .LanguageTag()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            out.push((tag, lang));
        }
    }
    Ok(out)
}

fn create_preferred_ocr_engine() -> Result<OcrEngine, NativeOcrError> {
    let available = collect_available_languages()?;
    if available.is_empty() {
        if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
            return Ok(engine);
        }
        return Err(NativeOcrError::MissingLanguagePack(
            MISSING_WINDOWS_OCR_PACK_MESSAGE.to_string(),
        ));
    }

    let tag_refs: Vec<&str> = available.iter().map(|(t, _)| t.as_str()).collect();

    // 1. Prefer zh-Hans* / zh-CN, then any zh* pack (bilingual CJK + English support).
    if let Some(cjk_idx) = select_cjk_preferred_language_index(&tag_refs)
        && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&available[cjk_idx].1)
    {
        return Ok(engine);
    }
    for (tag, lang) in &available {
        let lower = tag.trim().to_ascii_lowercase();
        if (lower == "zh" || lower.starts_with("zh-"))
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang)
        {
            return Ok(engine);
        }
    }

    // 2. User profile languages.
    if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
        return Ok(engine);
    }

    // 3. First available en* recognizer.
    if let Some(fb_idx) = select_fallback_language_index(&tag_refs)
        && let Ok(engine) = OcrEngine::TryCreateFromLanguage(&available[fb_idx].1)
    {
        return Ok(engine);
    }

    // 4. Any installed recognizer language.
    for (_, lang) in &available {
        if let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang) {
            return Ok(engine);
        }
    }

    Err(NativeOcrError::MissingLanguagePack(
        MISSING_WINDOWS_OCR_PACK_MESSAGE.to_string(),
    ))
}

fn try_create_english_ocr_engine() -> Option<OcrEngine> {
    let available = collect_available_languages().ok()?;
    for (tag, lang) in &available {
        let lower = tag.trim().to_ascii_lowercase();
        if (lower == "en" || lower.starts_with("en-"))
            && let Ok(engine) = OcrEngine::TryCreateFromLanguage(lang)
        {
            return Some(engine);
        }
    }
    None
}

fn count_cjk_and_ascii(text: &str) -> (usize, usize) {
    let mut cjk = 0usize;
    let mut ascii_alnum = 0usize;
    for ch in text.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
            cjk += 1;
        } else if ch.is_ascii_alphanumeric() {
            ascii_alnum += 1;
        }
    }
    (cjk, ascii_alnum)
}

pub(super) fn is_native_ocr_available() -> bool {
    match collect_available_languages() {
        Ok(langs) if !langs.is_empty() => true,
        _ => OcrEngine::TryCreateFromUserProfileLanguages().is_ok(),
    }
}

#[cfg(test)]
#[allow(non_snake_case)]
pub(super) fn OcrEngineHasCjkPackForTest() -> bool {
    collect_available_languages().is_ok_and(|langs| {
        let refs: Vec<&str> = langs.iter().map(|(t, _)| t.as_str()).collect();
        select_cjk_preferred_language_index(&refs).is_some()
    })
}

pub(super) fn recognize_image_native(
    path: &Path,
    page: u32,
) -> Result<OcrPageOutput, NativeOcrError> {
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096).max(64);
    // Validate file existence and image decoding before initializing bitmap resources.
    let decoded = decode_image_rgba_for_ocr(path, Some(max_dim))?;
    let engine = create_preferred_ocr_engine()?;

    let writer = DataWriter::new().map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT DataWriter::new failed: {e}"))
    })?;
    writer.WriteBytes(&decoded.rgba_bytes).map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT DataWriter::WriteBytes failed: {e}"))
    })?;
    let ibuffer = writer.DetachBuffer().map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT DataWriter::DetachBuffer failed: {e}"))
    })?;
    let _ = writer.Close();

    let width_i32 = i32::try_from(decoded.width).map_err(|_| {
        NativeOcrError::DecodeFailed(format!("Image width {} overflows i32", decoded.width))
    })?;
    let height_i32 = i32::try_from(decoded.height).map_err(|_| {
        NativeOcrError::DecodeFailed(format!("Image height {} overflows i32", decoded.height))
    })?;

    let rgba_bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &ibuffer,
        BitmapPixelFormat::Rgba8,
        width_i32,
        height_i32,
    )
    .map_err(|e| {
        NativeOcrError::EngineFailed(format!(
            "WinRT SoftwareBitmap::CreateCopyFromBuffer failed: {e}"
        ))
    })?;

    let bgra_bitmap = SoftwareBitmap::ConvertWithAlpha(
        &rgba_bitmap,
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Premultiplied,
    )
    .map_err(|e| {
        NativeOcrError::EngineFailed(format!(
            "WinRT SoftwareBitmap::ConvertWithAlpha(Bgra8) failed: {e}"
        ))
    })?;

    let primary_out = run_winrt_engine(&engine, &bgra_bitmap, &decoded, page)?;
    let (primary_cjk, primary_ascii) = count_cjk_and_ascii(&primary_out.text);

    // When the image contains no real CJK words (<= 1 isolated CJK glyph hallucinated from
    // thin Latin/math strokes), re-run with the dedicated English WinRT recognizer if available
    // so Latin words, digits, and equations (`2x + 5 = 17`) are recognized with native precision.
    if primary_cjk <= 1
        && let Some(en_engine) = try_create_english_ocr_engine()
        && let Ok(en_out) = run_winrt_engine(&en_engine, &bgra_bitmap, &decoded, page)
    {
        let (_, en_ascii) = count_cjk_and_ascii(&en_out.text);
        if en_ascii >= primary_ascii && !en_out.text.trim().is_empty() {
            return Ok(en_out);
        }
    }

    Ok(primary_out)
}

fn run_winrt_engine(
    engine: &OcrEngine,
    bgra_bitmap: &SoftwareBitmap,
    decoded: &super::DecodedOcrImage,
    page: u32,
) -> Result<OcrPageOutput, NativeOcrError> {
    let async_op = engine.RecognizeAsync(bgra_bitmap).map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT OcrEngine::RecognizeAsync failed: {e}"))
    })?;
    let ocr_result = async_op.join().map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT OcrEngine::RecognizeAsync join failed: {e}"))
    })?;

    let lines = ocr_result.Lines().map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT OcrResult::Lines failed: {e}"))
    })?;
    let line_count = lines.Size().map_err(|e| {
        NativeOcrError::EngineFailed(format!("WinRT OcrResult::Lines::Size failed: {e}"))
    })?;

    let orig_w = decoded.orig_width as f64;
    let orig_h = decoded.orig_height as f64;
    let mut blocks = Vec::with_capacity(line_count as usize);

    for line_idx in 0..line_count {
        let line = lines.GetAt(line_idx).map_err(|e| {
            NativeOcrError::EngineFailed(format!("WinRT OcrResult::Lines::GetAt failed: {e}"))
        })?;
        let words = line.Words().map_err(|e| {
            NativeOcrError::EngineFailed(format!("WinRT OcrLine::Words failed: {e}"))
        })?;
        let word_count = words.Size().map_err(|e| {
            NativeOcrError::EngineFailed(format!("WinRT OcrLine::Words::Size failed: {e}"))
        })?;

        let mut word_strings: Vec<String> = Vec::with_capacity(word_count as usize);
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;

        for word_idx in 0..word_count {
            let word = words.GetAt(word_idx).map_err(|e| {
                NativeOcrError::EngineFailed(format!("WinRT OcrLine::Words::GetAt failed: {e}"))
            })?;
            let w_text = word
                .Text()
                .map(|h| h.to_string_lossy())
                .unwrap_or_default();
            let trimmed = w_text.trim();
            if !trimmed.is_empty() {
                word_strings.push(trimmed.to_string());
            }
            if let Ok(rect) = word.BoundingRect() {
                let rx0 = f64::from(rect.X);
                let ry0 = f64::from(rect.Y);
                let rx1 = rx0 + f64::from(rect.Width).max(0.0);
                let ry1 = ry0 + f64::from(rect.Height).max(0.0);
                if rx0.is_finite() && ry0.is_finite() && rx1.is_finite() && ry1.is_finite() {
                    min_x = min_x.min(rx0);
                    min_y = min_y.min(ry0);
                    max_x = max_x.max(rx1);
                    max_y = max_y.max(ry1);
                }
            }
        }

        let line_text = if !word_strings.is_empty() {
            let refs: Vec<&str> = word_strings.iter().map(String::as_str).collect();
            join_ocr_words(&refs)
        } else {
            line.Text()
                .map(|h| h.to_string_lossy().trim().to_string())
                .unwrap_or_default()
        };

        if line_text.is_empty() {
            continue;
        }

        let bbox = if min_x.is_finite() && min_y.is_finite() && max_x > min_x && max_y > min_y {
            let sx0 = (min_x * decoded.scale_back_x).clamp(0.0, orig_w);
            let sy0 = (min_y * decoded.scale_back_y).clamp(0.0, orig_h);
            let sx1 = (max_x * decoded.scale_back_x)
                .clamp(0.0, orig_w)
                .max((sx0 + 1.0).min(orig_w));
            let sy1 = (max_y * decoded.scale_back_y)
                .clamp(0.0, orig_h)
                .max((sy0 + 1.0).min(orig_h));
            [sx0, sy0, sx1, sy1]
        } else {
            [0.0, 0.0, orig_w, orig_h]
        };

        blocks.push(OcrLineBlock {
            text: line_text,
            bbox,
            confidence: 0.95,
        });
    }

    let full_text = blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    Ok(OcrPageOutput {
        page,
        text: full_text,
        blocks,
        backend: "windows_winrt",
    })
}
