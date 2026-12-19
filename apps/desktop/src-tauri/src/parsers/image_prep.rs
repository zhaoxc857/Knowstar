use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{AppError, AppResult};

pub const MAX_VISION_INPUT_FILE_BYTES: u64 = 25 * 1024 * 1024;
const FAST_PATH_MAX_BYTES: usize = 250_000;
const VISION_LRU_CAPACITY: usize = 32;
const MAX_DECODE_PIXELS: u64 = 64_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedVisionImage {
    pub data_base64: String,
    pub mime: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub downscaled: bool,
}

type VisionCacheKey = ([u8; 32], u32);

struct VisionLruCache {
    entries: VecDeque<(VisionCacheKey, PreparedVisionImage)>,
}

impl VisionLruCache {
    fn new() -> Self {
        Self {
            entries: VecDeque::with_capacity(VISION_LRU_CAPACITY),
        }
    }

    fn get(&mut self, key: &VisionCacheKey) -> Option<PreparedVisionImage> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let pair = self.entries.remove(pos)?;
        let cloned = pair.1.clone();
        self.entries.push_back(pair);
        Some(cloned)
    }

    fn insert(&mut self, key: VisionCacheKey, value: PreparedVisionImage) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= VISION_LRU_CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }

    fn clear(&mut self) {
        self.entries.clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

static VISION_CACHE: OnceLock<Mutex<VisionLruCache>> = OnceLock::new();

fn vision_cache() -> &'static Mutex<VisionLruCache> {
    VISION_CACHE.get_or_init(|| Mutex::new(VisionLruCache::new()))
}

#[allow(dead_code)]
pub fn clear_vision_image_cache() {
    if let Ok(mut guard) = vision_cache().lock() {
        guard.clear();
    }
}

fn read_u16_endian(buf: &[u8], little_endian: bool) -> Option<u16> {
    let arr: [u8; 2] = buf.get(..2)?.try_into().ok()?;
    Some(if little_endian {
        u16::from_le_bytes(arr)
    } else {
        u16::from_be_bytes(arr)
    })
}

fn read_u32_endian(buf: &[u8], little_endian: bool) -> Option<u32> {
    let arr: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    Some(if little_endian {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    })
}

/// Inspects JPEG APP1 EXIF IFD0 tag `0x0112` (Orientation `1..=8`).
/// Returns `1` when not a JPEG or when no valid orientation tag is present.
pub fn read_jpeg_exif_orientation(bytes: &[u8]) -> u16 {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return 1;
    }
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xFF {
            break;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;

        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        if marker == 0xE1 && payload.len() >= 14 && payload.starts_with(b"Exif\0\0") {
            let tiff = &payload[6..];
            let little_endian = match tiff.get(..2) {
                Some(b"II") => true,
                Some(b"MM") => false,
                _ => continue,
            };
            if read_u16_endian(tiff.get(2..4).unwrap_or(&[]), little_endian) != Some(0x002A) {
                continue;
            }
            let Some(ifd_off_u32) = read_u32_endian(tiff.get(4..8).unwrap_or(&[]), little_endian)
            else {
                continue;
            };
            let ifd_off = ifd_off_u32 as usize;
            let Some(entry_count) =
                read_u16_endian(tiff.get(ifd_off..ifd_off + 2).unwrap_or(&[]), little_endian)
            else {
                continue;
            };
            let entries_base = ifd_off + 2;
            for i in 0..(entry_count as usize) {
                let off = entries_base.saturating_add(i.saturating_mul(12));
                let Some(entry) = tiff.get(off..off + 12) else {
                    break;
                };
                let Some(tag) = read_u16_endian(&entry[0..2], little_endian) else {
                    continue;
                };
                if tag != 0x0112 {
                    continue;
                }
                let field_type = read_u16_endian(&entry[2..4], little_endian).unwrap_or(0);
                let count = read_u32_endian(&entry[4..8], little_endian).unwrap_or(0);
                if count == 0 {
                    continue;
                }
                let val = match field_type {
                    3 => read_u16_endian(&entry[8..10], little_endian),
                    4 => read_u32_endian(&entry[8..12], little_endian).map(|v| v as u16),
                    _ => None,
                };
                if let Some(v) = val
                    && (1..=8).contains(&v)
                {
                    return v;
                }
            }
        }
    }
    1
}

/// Applies EXIF TIFF orientation `1..=8` so the returned image is visually upright (`orientation == 1`).
pub fn apply_exif_orientation(img: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.fliph().rotate270(),
        6 => img.rotate90(),
        7 => img.fliph().rotate90(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn encode_jpeg_rgb(img: &DynamicImage, quality: u8) -> AppResult<Vec<u8>> {
    let rgb = img.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder
        .encode(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(|e| AppError::parse_failed(format!("Failed to encode JPEG image: {e}")))?;
    Ok(out)
}

fn persist_upright_image_atomically(target_path: &Path, upright_bytes: &[u8]) {
    let Some(parent) = target_path.parent() else {
        return;
    };
    let name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image");
    let Ok(mut tmp) = tempfile::Builder::new()
        .prefix(&format!(".{name}."))
        .suffix(".exif.tmp")
        .tempfile_in(parent)
    else {
        return;
    };
    if std::io::Write::write_all(tmp.as_file_mut(), upright_bytes).is_ok()
        && std::io::Write::flush(tmp.as_file_mut()).is_ok()
    {
        let _ = tmp.into_temp_path().persist(target_path);
    }
}

/// Prepares an on-disk image for Vision LLM ingestion:
/// - Enforces a strict 25 MiB file-size ceiling
/// - Corrects JPEG EXIF orientation (`1..=8`) and atomically persists the upright image on disk
/// - Uses a zero-recompression base64 fast path for upright PNG/JPEG/WEBP `<= max_dim` and `<= 250 KB`
/// - Resizes larger images with `FilterType::Lanczos3` and encodes RGB JPEG (`quality = 84`)
/// - Caches results in a bounded 32-entry content-SHA256 LRU cache
pub fn prepare_vision_image(path: &Path, max_dim: u32) -> AppResult<PreparedVisionImage> {
    if max_dim < 64 {
        return Err(AppError::invalid_input(
            "max_dim must be an integer >= 64",
        ));
    }
    if !path.is_file() {
        return Err(AppError::file_not_found(&path.to_string_lossy()));
    }

    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_VISION_INPUT_FILE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image exceeds 25 MiB limit ({} bytes): {}",
            meta.len(),
            path.display()
        )));
    }

    let raw_bytes = std::fs::read(path)?;
    if raw_bytes.len() as u64 > MAX_VISION_INPUT_FILE_BYTES {
        return Err(AppError::invalid_input(format!(
            "Vision image exceeds 25 MiB limit ({} bytes): {}",
            raw_bytes.len(),
            path.display()
        )));
    }

    let content_sha: [u8; 32] = Sha256::digest(&raw_bytes).into();
    let cache_key: VisionCacheKey = (content_sha, max_dim);
    if let Ok(mut cache) = vision_cache().lock()
        && let Some(hit) = cache.get(&cache_key)
    {
        return Ok(hit);
    }

    let reader = ImageReader::new(Cursor::new(&raw_bytes))
        .with_guessed_format()
        .map_err(|e| AppError::parse_failed(format!("Failed reading image header: {e}")))?;
    let guessed_fmt = reader.format();
    let (raw_w, raw_h) = reader
        .into_dimensions()
        .map_err(|e| AppError::parse_failed(format!("Invalid or corrupt image dimensions: {e}")))?;
    if u64::from(raw_w).saturating_mul(u64::from(raw_h)) > MAX_DECODE_PIXELS {
        return Err(AppError::invalid_input(format!(
            "Image pixel count ({raw_w}x{raw_h}) exceeds safe decompression limit"
        )));
    }

    let exif_orientation = if guessed_fmt == Some(ImageFormat::Jpeg) {
        read_jpeg_exif_orientation(&raw_bytes)
    } else {
        1
    };

    // Fast path: upright PNG/JPEG/WEBP already within `max_dim` and `<= 250 KB` — zero decode/recompress!
    if exif_orientation == 1
        && raw_w.max(raw_h) <= max_dim
        && raw_bytes.len() <= FAST_PATH_MAX_BYTES
        && let Some(mime) = match guessed_fmt {
            Some(ImageFormat::Png) => Some("image/png"),
            Some(ImageFormat::Jpeg) => Some("image/jpeg"),
            Some(ImageFormat::WebP) => Some("image/webp"),
            _ => None,
        }
    {
        let prepared = PreparedVisionImage {
            data_base64: BASE64_STANDARD.encode(&raw_bytes),
            mime: mime.to_string(),
            width: raw_w,
            height: raw_h,
            downscaled: false,
        };
        if let Ok(mut cache) = vision_cache().lock() {
            cache.insert(cache_key, prepared.clone());
        }
        return Ok(prepared);
    }

    let decoded = image::load_from_memory(&raw_bytes)
        .map_err(|e| AppError::parse_failed(format!("Failed decoding image bytes: {e}")))?;
    let upright = apply_exif_orientation(decoded, exif_orientation);
    let w = upright.width();
    let h = upright.height();

    if exif_orientation != 1 {
        let upright_full_jpeg = encode_jpeg_rgb(&upright, 88)?;
        persist_upright_image_atomically(path, &upright_full_jpeg);
        let upright_sha: [u8; 32] = Sha256::digest(&upright_full_jpeg).into();
        if w.max(h) <= max_dim && upright_full_jpeg.len() <= FAST_PATH_MAX_BYTES {
            let prepared = PreparedVisionImage {
                data_base64: BASE64_STANDARD.encode(&upright_full_jpeg),
                mime: "image/jpeg".to_string(),
                width: w,
                height: h,
                downscaled: false,
            };
            if let Ok(mut cache) = vision_cache().lock() {
                cache.insert(cache_key, prepared.clone());
                cache.insert((upright_sha, max_dim), prepared.clone());
            }
            return Ok(prepared);
        }
    }

    let was_resized = w.max(h) > max_dim;
    let target_img = if was_resized {
        upright.resize(max_dim, max_dim, FilterType::Lanczos3)
    } else {
        upright
    };
    let new_w = target_img.width();
    let new_h = target_img.height();
    let jpeg_bytes = encode_jpeg_rgb(&target_img, 84)?;

    let prepared = if exif_orientation != 1 || was_resized || jpeg_bytes.len() < raw_bytes.len() {
        PreparedVisionImage {
            data_base64: BASE64_STANDARD.encode(&jpeg_bytes),
            mime: "image/jpeg".to_string(),
            width: new_w,
            height: new_h,
            downscaled: was_resized || jpeg_bytes.len() < raw_bytes.len(),
        }
    } else {
        let orig_mime = match guessed_fmt {
            Some(ImageFormat::Png) => "image/png",
            Some(ImageFormat::Jpeg) => "image/jpeg",
            Some(ImageFormat::WebP) => "image/webp",
            Some(ImageFormat::Gif) => "image/gif",
            Some(ImageFormat::Bmp) => "image/bmp",
            _ => "image/jpeg",
        };
        if matches!(
            guessed_fmt,
            Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp)
        ) {
            PreparedVisionImage {
                data_base64: BASE64_STANDARD.encode(&raw_bytes),
                mime: orig_mime.to_string(),
                width: w,
                height: h,
                downscaled: false,
            }
        } else {
            PreparedVisionImage {
                data_base64: BASE64_STANDARD.encode(&jpeg_bytes),
                mime: "image/jpeg".to_string(),
                width: new_w,
                height: new_h,
                downscaled: true,
            }
        }
    };

    if let Ok(mut cache) = vision_cache().lock() {
        cache.insert(cache_key, prepared.clone());
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    use tempfile::tempdir;

    fn wrap_jpeg_with_exif_orientation(raw_jpeg: &[u8], orientation: u16, little_endian: bool) -> Vec<u8> {
        assert!(raw_jpeg.starts_with(&[0xFF, 0xD8]));
        let mut tiff = Vec::new();
        if little_endian {
            tiff.extend_from_slice(b"II");
            tiff.extend_from_slice(&0x002Au16.to_le_bytes());
            tiff.extend_from_slice(&8u32.to_le_bytes());
            tiff.extend_from_slice(&1u16.to_le_bytes());
            tiff.extend_from_slice(&0x0112u16.to_le_bytes());
            tiff.extend_from_slice(&3u16.to_le_bytes()); // SHORT
            tiff.extend_from_slice(&1u32.to_le_bytes());
            tiff.extend_from_slice(&orientation.to_le_bytes());
            tiff.extend_from_slice(&0u16.to_le_bytes());
            tiff.extend_from_slice(&0u32.to_le_bytes());
        } else {
            tiff.extend_from_slice(b"MM");
            tiff.extend_from_slice(&0x002Au16.to_be_bytes());
            tiff.extend_from_slice(&8u32.to_be_bytes());
            tiff.extend_from_slice(&1u16.to_be_bytes());
            tiff.extend_from_slice(&0x0112u16.to_be_bytes());
            tiff.extend_from_slice(&3u16.to_be_bytes());
            tiff.extend_from_slice(&1u32.to_be_bytes());
            tiff.extend_from_slice(&orientation.to_be_bytes());
            tiff.extend_from_slice(&0u16.to_be_bytes());
            tiff.extend_from_slice(&0u32.to_be_bytes());
        }

        let mut app1_payload = Vec::from(&b"Exif\0\0"[..]);
        app1_payload.extend_from_slice(&tiff);
        let seg_len = (app1_payload.len() + 2) as u16;

        let mut out = Vec::with_capacity(raw_jpeg.len() + app1_payload.len() + 4);
        out.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1]);
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.extend_from_slice(&app1_payload);
        out.extend_from_slice(&raw_jpeg[2..]);
        out
    }

    static TEST_CACHE_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn prepare_vision_image_downscales_large_photo_with_lanczos3_and_jpeg_q84() {
        let _guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_vision_image_cache();
        let dir = tempdir().unwrap();
        let large_path = dir.path().join("large.png");

        let mut img = RgbImage::new(2400, 1800);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = Rgb([(x % 251) as u8, (y % 239) as u8, ((x + y) % 199) as u8]);
        }
        img.save_with_format(&large_path, ImageFormat::Png).unwrap();

        let prepared = prepare_vision_image(&large_path, 1280).unwrap();
        assert!(prepared.downscaled);
        assert_eq!(prepared.mime, "image/jpeg");
        assert_eq!(prepared.width, 1280);
        assert_eq!(prepared.height, 960);

        let decoded_bytes = BASE64_STANDARD.decode(&prepared.data_base64).unwrap();
        let decoded = image::load_from_memory(&decoded_bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1280, 960));
    }

    #[test]
    fn prepare_vision_image_fast_path_preserves_small_png_without_recompression() {
        let _guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_vision_image_cache();
        let dir = tempdir().unwrap();
        let small_path = dir.path().join("small.png");
        let img = RgbImage::from_fn(96, 64, |x, y| Rgb([x as u8, y as u8, 180]));
        img.save_with_format(&small_path, ImageFormat::Png).unwrap();
        let raw = std::fs::read(&small_path).unwrap();
        assert!(raw.len() < FAST_PATH_MAX_BYTES);

        let prepared = prepare_vision_image(&small_path, 1280).unwrap();
        assert!(!prepared.downscaled);
        assert_eq!(prepared.mime, "image/png");
        assert_eq!((prepared.width, prepared.height), (96, 64));
        assert_eq!(BASE64_STANDARD.decode(&prepared.data_base64).unwrap(), raw);
    }

    #[test]
    fn prepare_vision_image_transposes_exif_orientations_and_persists_upright_on_disk() {
        let _guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_vision_image_cache();
        let dir = tempdir().unwrap();

        for (orientation, le, expected_dims) in [
            (6u16, true, (240u32, 120u32)),
            (8u16, false, (240u32, 120u32)),
            (3u16, true, (120u32, 240u32)),
            (5u16, false, (240u32, 120u32)),
        ] {
            let base = DynamicImage::ImageRgb8(RgbImage::from_fn(120, 240, |x, y| {
                if y < 40 {
                    Rgb([240, 30, 30])
                } else {
                    Rgb([(x % 200) as u8, 90, 180])
                }
            }));
            let raw_jpeg = encode_jpeg_rgb(&base, 90).unwrap();
            let exif_jpeg = wrap_jpeg_with_exif_orientation(&raw_jpeg, orientation, le);
            assert_eq!(read_jpeg_exif_orientation(&exif_jpeg), orientation);

            let path = dir.path().join(format!("exif_{orientation}.jpg"));
            std::fs::write(&path, &exif_jpeg).unwrap();

            let prepared = prepare_vision_image(&path, 1280).unwrap();
            assert_eq!((prepared.width, prepared.height), expected_dims);

            let mem_bytes = BASE64_STANDARD.decode(&prepared.data_base64).unwrap();
            let mem_img = image::load_from_memory(&mem_bytes).unwrap();
            assert_eq!((mem_img.width(), mem_img.height()), expected_dims);
            assert_eq!(read_jpeg_exif_orientation(&mem_bytes), 1);

            let disk_bytes = std::fs::read(&path).unwrap();
            let disk_img = image::load_from_memory(&disk_bytes).unwrap();
            assert_eq!((disk_img.width(), disk_img.height()), expected_dims);
            assert_eq!(read_jpeg_exif_orientation(&disk_bytes), 1);
        }
    }

    #[test]
    fn prepare_vision_image_enforces_25_mib_cap_and_32_entry_lru_bound() {
        let _guard = TEST_CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_vision_image_cache();
        let dir = tempdir().unwrap();

        let oversized = dir.path().join("huge.bin");
        {
            let f = std::fs::File::create(&oversized).unwrap();
            f.set_len(MAX_VISION_INPUT_FILE_BYTES + 1).unwrap();
        }
        let err = prepare_vision_image(&oversized, 1280).unwrap_err();
        assert_eq!(err.code, "invalid_input");

        for i in 0..40u8 {
            let p = dir.path().join(format!("img_{i}.png"));
            let img = RgbImage::from_fn(48, 48, |x, y| Rgb([i, x as u8, y as u8]));
            img.save_with_format(&p, ImageFormat::Png).unwrap();
            let _ = prepare_vision_image(&p, 1280).unwrap();
        }
        let cache_len = vision_cache().lock().unwrap().len();
        assert_eq!(cache_len, VISION_LRU_CAPACITY);
    }
}
