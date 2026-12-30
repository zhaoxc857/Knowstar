use std::io::{Cursor, Read};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageFormat, ImageReader, Limits};
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;

pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIMENSION: u32 = 32_768;
const MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;
const MAX_TIFF_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;

pub fn read_bounded_local_image(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("failed to stat image {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err("image path is not a regular file".to_string());
    }
    let len = meta.len();
    if len == 0 || len > MAX_IMAGE_BYTES as u64 {
        return Err("image file is empty or exceeds size limit".to_string());
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("failed to open image {}: {e}", path.display()))?;
    let mut buf = Vec::with_capacity(len as usize);
    file.take((MAX_IMAGE_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read image {}: {e}", path.display()))?;
    if buf.is_empty() || buf.len() > MAX_IMAGE_BYTES {
        return Err("image file is empty or exceeds size limit".to_string());
    }
    Ok(buf)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedTypstImage {
    pub ext: &'static str,
    pub transcoded_png: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectedFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Svg,
}

pub fn prepare_typst_local_image(
    bytes: &[u8],
    ext_hint: Option<&str>,
) -> Result<PreparedTypstImage, String> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err("image is empty or exceeds size limit".to_string());
    }
    let normalized_ext = ext_hint.map(|s| s.trim().to_ascii_lowercase());
    let fmt = detect_format(bytes, normalized_ext.as_deref(), None)?;
    match fmt {
        DetectedFormat::Png => {
            validate_png(bytes)?;
            Ok(PreparedTypstImage {
                ext: "png",
                transcoded_png: None,
            })
        }
        DetectedFormat::Jpeg => {
            validate_jpeg(bytes)?;
            let ext = if normalized_ext.as_deref() == Some("jpeg") {
                "jpeg"
            } else {
                "jpg"
            };
            Ok(PreparedTypstImage {
                ext,
                transcoded_png: None,
            })
        }
        DetectedFormat::Gif => {
            validate_gif(bytes)?;
            Ok(PreparedTypstImage {
                ext: "gif",
                transcoded_png: None,
            })
        }
        DetectedFormat::Webp => {
            validate_webp(bytes)?;
            Ok(PreparedTypstImage {
                ext: "webp",
                transcoded_png: None,
            })
        }
        DetectedFormat::Svg => {
            validate_svg(bytes)?;
            Ok(PreparedTypstImage {
                ext: "svg",
                transcoded_png: None,
            })
        }
        DetectedFormat::Bmp => {
            let png_bytes = transcode_raster_to_png(bytes, ImageFormat::Bmp, MAX_RGBA_BYTES)?;
            Ok(PreparedTypstImage {
                ext: "png",
                transcoded_png: Some(png_bytes),
            })
        }
        DetectedFormat::Tiff => {
            validate_tiff_strip_bounds(bytes)?;
            let png_bytes =
                transcode_raster_to_png(bytes, ImageFormat::Tiff, MAX_TIFF_DECOMPRESSED_BYTES)?;
            Ok(PreparedTypstImage {
                ext: "png",
                transcoded_png: Some(png_bytes),
            })
        }
    }
}

pub fn process_typst_data_uri(uri: &str) -> Result<String, String> {
    inspect_raster_uri(uri, |_| {})
}

// Allow review exports to examine PNG/JPEG pixels during the mandatory
// bounded decode without allocating a second copy of a large source image.
pub(super) fn inspect_raster_uri(
    uri: &str,
    inspect: impl FnOnce(&DynamicImage),
) -> Result<String, String> {
    let rest = uri
        .get(5..)
        .filter(|_| uri.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")))
        .ok_or_else(|| "not a data URI".to_string())?;
    let (meta, raw_payload) = rest
        .split_once(',')
        .ok_or_else(|| "malformed data URI missing comma".to_string())?;

    let mut parts = meta.split(';');
    let mime = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("text/plain")
        .to_ascii_lowercase();

    let is_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));

    let mime_ext = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/bmp" | "image/x-ms-bmp" => "bmp",
        "image/tiff" | "image/x-tiff" => "tiff",
        _ => return Err(format!("unsupported data URI MIME type: {mime}")),
    };

    let bytes = if is_base64 {
        let compact: String = raw_payload
            .chars()
            .filter(|c| !c.is_ascii_whitespace())
            .collect();
        if compact.is_empty() {
            return Err("empty base64 data URI payload".to_string());
        }
        STANDARD
            .decode(compact.as_bytes())
            .map_err(|e| format!("invalid base64 data URI: {e}"))?
    } else if mime == "image/svg+xml" {
        percent_decode_bytes(raw_payload.as_bytes())?
    } else {
        return Err("non-base64 raster data URI is unsupported".to_string());
    };

    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err("data URI image is empty or exceeds size limit".to_string());
    }

    let fmt = detect_format(&bytes, Some(mime_ext), Some(&mime))?;
    match fmt {
        DetectedFormat::Png => {
            inspect(&validate_png(&bytes)?);
            Ok(format!("data:image/png;base64,{}", STANDARD.encode(&bytes)))
        }
        DetectedFormat::Jpeg => {
            inspect(&validate_jpeg(&bytes)?);
            Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(&bytes)))
        }
        DetectedFormat::Gif => {
            validate_gif(&bytes)?;
            Ok(format!("data:image/gif;base64,{}", STANDARD.encode(&bytes)))
        }
        DetectedFormat::Webp => {
            validate_webp(&bytes)?;
            Ok(format!("data:image/webp;base64,{}", STANDARD.encode(&bytes)))
        }
        DetectedFormat::Svg => {
            validate_svg(&bytes)?;
            Ok(format!(
                "data:image/svg+xml;base64,{}",
                STANDARD.encode(&bytes)
            ))
        }
        DetectedFormat::Bmp => {
            let png_bytes = transcode_raster_to_png(&bytes, ImageFormat::Bmp, MAX_RGBA_BYTES)?;
            Ok(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(&png_bytes)
            ))
        }
        DetectedFormat::Tiff => {
            validate_tiff_strip_bounds(&bytes)?;
            let png_bytes =
                transcode_raster_to_png(&bytes, ImageFormat::Tiff, MAX_TIFF_DECOMPRESSED_BYTES)?;
            Ok(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(&png_bytes)
            ))
        }
    }
}

fn percent_decode_bytes(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' {
            if i + 2 >= input.len() {
                return Err("truncated percent escape in data URI".to_string());
            }
            let hi = (input[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| "invalid hex digit in data URI".to_string())?;
            let lo = (input[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| "invalid hex digit in data URI".to_string())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn detect_format(
    bytes: &[u8],
    ext_hint: Option<&str>,
    mime_hint: Option<&str>,
) -> Result<DetectedFormat, String> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok(DetectedFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return Ok(DetectedFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Ok(DetectedFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok(DetectedFormat::Webp);
    }
    if bytes.starts_with(b"BM") {
        return Ok(DetectedFormat::Bmp);
    }
    if bytes.starts_with(b"II\x2A\x00") || bytes.starts_with(b"MM\x00\x2A") {
        return Ok(DetectedFormat::Tiff);
    }
    if ext_hint == Some("svg") || mime_hint == Some("image/svg+xml") {
        return Ok(DetectedFormat::Svg);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let trimmed = text.trim_start_matches('\u{feff}').trim_start();
        if trimmed.starts_with("<svg") || trimmed.starts_with("<?xml") {
            return Ok(DetectedFormat::Svg);
        }
    }
    Err("unrecognized or corrupt image format".to_string())
}

fn check_dimensions(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!("invalid image dimensions: {width}x{height}"));
    }
    let rgba_size = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "image dimension overflow".to_string())?;
    if rgba_size > MAX_RGBA_BYTES as u64 {
        return Err("image decoded size exceeds limit".to_string());
    }
    Ok(())
}

fn image_limits(max_alloc: usize) -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(max_alloc as u64);
    limits
}

fn decode_raster_bounded(
    bytes: &[u8],
    format: ImageFormat,
    max_alloc: usize,
) -> Result<DynamicImage, String> {
    let mut dim_reader = ImageReader::with_format(Cursor::new(bytes), format);
    dim_reader.limits(image_limits(max_alloc));
    let (w, h) = dim_reader
        .into_dimensions()
        .map_err(|e| format!("invalid {format:?} image header: {e}"))?;
    check_dimensions(w, h)?;

    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(image_limits(max_alloc));
    reader
        .decode()
        .map_err(|e| format!("corrupt or unsupported {format:?} image data: {e}"))
}

fn transcode_raster_to_png(
    bytes: &[u8],
    format: ImageFormat,
    max_alloc: usize,
) -> Result<Vec<u8>, String> {
    let img = decode_raster_bounded(bytes, format, max_alloc)?;
    let mut png_bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .map_err(|e| format!("failed to encode transcoded PNG: {e}"))?;
    Ok(png_bytes)
}

/// Pre-validates TIFF IFD memory bounds and rejects grossly oversized Deflate strip bombs
/// before handing bytes to the `image`/`tiff` decoder.
fn validate_tiff_strip_bounds(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 8 {
        return Err("truncated TIFF header".to_string());
    }
    let le = match &bytes[0..4] {
        b"II\x2A\x00" => true,
        b"MM\x00\x2A" => false,
        _ => return Err("invalid TIFF header".to_string()),
    };
    let r16 = |off: usize| -> Result<u16, String> {
        let s = bytes
            .get(off..off + 2)
            .ok_or_else(|| "TIFF EOF reading u16".to_string())?;
        Ok(if le {
            u16::from_le_bytes([s[0], s[1]])
        } else {
            u16::from_be_bytes([s[0], s[1]])
        })
    };
    let r32 = |off: usize| -> Result<u32, String> {
        let s = bytes
            .get(off..off + 4)
            .ok_or_else(|| "TIFF EOF reading u32".to_string())?;
        Ok(if le {
            u32::from_le_bytes([s[0], s[1], s[2], s[3]])
        } else {
            u32::from_be_bytes([s[0], s[1], s[2], s[3]])
        })
    };

    let ifd_off = usize::try_from(r32(4)?).unwrap_or(usize::MAX);
    let entry_count = usize::from(r16(ifd_off)?);
    let entries_end = ifd_off
        .checked_add(2 + entry_count * 12)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "truncated TIFF IFD entries".to_string())?;

    let mut width = 0u32;
    let mut height = 0u32;
    let mut bps = 1u32;
    let mut compression = 1u32;
    let mut spp = 1usize;
    let mut rows_per_strip: Option<usize> = None;
    let mut planar = 1u32;
    let mut strip_byte_counts: Vec<usize> = Vec::new();

    for idx in 0..entry_count {
        let off = ifd_off + 2 + idx * 12;
        if off + 12 > entries_end {
            break;
        }
        let tag_id = r16(off)?;
        let ty = r16(off + 2)?;
        let count = usize::try_from(r32(off + 4)?).unwrap_or(usize::MAX);
        let raw = [bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]];
        if !matches!(tag_id, 256 | 257 | 258 | 259 | 277 | 278 | 279 | 284) {
            continue;
        }
        let elem_size = match ty {
            1 => 1usize,
            3 => 2usize,
            4 => 4usize,
            _ => continue,
        };
        let Some(total) = count.checked_mul(elem_size) else {
            return Err("TIFF tag count overflow".to_string());
        };
        let slice = if total <= 4 {
            &raw[..total]
        } else {
            let val_off = if le {
                u32::from_le_bytes(raw)
            } else {
                u32::from_be_bytes(raw)
            } as usize;
            let end = val_off
                .checked_add(total)
                .filter(|&e| e <= bytes.len())
                .ok_or_else(|| format!("TIFF tag {tag_id} out of bounds"))?;
            &bytes[val_off..end]
        };
        let read_val = |chunk: &[u8]| -> u32 {
            match elem_size {
                1 => u32::from(chunk[0]),
                2 => u32::from(if le {
                    u16::from_le_bytes([chunk[0], chunk[1]])
                } else {
                    u16::from_be_bytes([chunk[0], chunk[1]])
                }),
                4 => {
                    if le {
                        u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                    } else {
                        u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
                    }
                }
                _ => 0,
            }
        };
        let first = slice.chunks_exact(elem_size).next().map(read_val);
        match tag_id {
            256 => width = first.unwrap_or(0),
            257 => height = first.unwrap_or(0),
            258 => bps = first.unwrap_or(1),
            259 => compression = first.unwrap_or(1),
            277 => spp = first.unwrap_or(1) as usize,
            278 => rows_per_strip = first.map(|v| v.max(1) as usize),
            284 => planar = first.unwrap_or(1),
            279 => {
                strip_byte_counts = slice
                    .chunks_exact(elem_size)
                    .map(|c| read_val(c) as usize)
                    .collect();
            }
            _ => {}
        }
    }

    check_dimensions(width, height)?;
    let w = width as usize;
    let h = height as usize;
    let planes = if planar == 2 { spp } else { 1 };
    let samples_in_chunk = if planar == 2 { 1 } else { spp };
    let row_bytes = w
        .checked_mul(samples_in_chunk)
        .and_then(|v| v.checked_mul(bps as usize))
        .ok_or_else(|| "TIFF row stride overflow".to_string())?
        .div_ceil(8);
    let total_raw = h
        .checked_mul(planes)
        .and_then(|v| v.checked_mul(row_bytes))
        .ok_or_else(|| "TIFF raw buffer size overflow".to_string())?;
    let total_rgba = w
        .checked_mul(h)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| "TIFF RGBA buffer size overflow".to_string())?;
    if total_raw > MAX_TIFF_DECOMPRESSED_BYTES || total_rgba > MAX_TIFF_DECOMPRESSED_BYTES {
        return Err("TIFF decompressed buffer exceeds hard memory limit".to_string());
    }

    if matches!(compression, 8 | 32946) && !strip_byte_counts.is_empty() {
        let rps = rows_per_strip.unwrap_or(h).max(1);
        let strips_per_plane = h.div_ceil(rps);
        for (idx, &cnt) in strip_byte_counts.iter().enumerate() {
            let strip_in_plane = idx % strips_per_plane;
            let rows_in_strip = (h - strip_in_plane * rps).min(rps);
            let expected_len = rows_in_strip
                .checked_mul(row_bytes)
                .ok_or_else(|| "TIFF strip length overflow".to_string())?;
            // Worst-case valid RFC 1950/1951 deflate stream for `expected_len` bytes cannot exceed
            // stored-block overhead (5 bytes per 64 KiB) + zlib/Huffman framing (~512 bytes).
            let max_sane_compressed = expected_len
                .saturating_add((expected_len / 65_535 + 1) * 5)
                .saturating_add(512);
            if cnt > max_sane_compressed {
                return Err("TIFF deflate strip compressed size exceeds safe bound".to_string());
            }
        }
    }

    Ok(())
}

fn validate_png(bytes: &[u8]) -> Result<DynamicImage, String> {
    decode_raster_bounded(bytes, ImageFormat::Png, MAX_RGBA_BYTES)
}

fn validate_jpeg(bytes: &[u8]) -> Result<DynamicImage, String> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err("invalid JPEG SOI".to_string());
    }
    decode_raster_bounded(bytes, ImageFormat::Jpeg, MAX_RGBA_BYTES)
}

fn validate_gif(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 14 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err("invalid GIF header".to_string());
    }
    decode_raster_bounded(bytes, ImageFormat::Gif, MAX_RGBA_BYTES)?;
    Ok(())
}

fn validate_webp(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 20 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err("invalid WebP RIFF header".to_string());
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let riff_end = riff_size
        .checked_add(8)
        .ok_or_else(|| "WebP size overflow".to_string())?;
    if riff_size < 4 || riff_end > bytes.len() {
        return Err("truncated WebP RIFF container".to_string());
    }
    decode_raster_bounded(bytes, ImageFormat::WebP, MAX_RGBA_BYTES)?;
    Ok(())
}

fn is_xml10_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn validate_svg(bytes: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("SVG is not valid UTF-8: {e}"))?;
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("SVG is empty".to_string());
    }
    if let Some(bad) = trimmed.chars().find(|&c| !is_xml10_char(c)) {
        return Err(format!(
            "SVG contains disallowed XML 1.0 character U+{:04X}",
            bad as u32
        ));
    }

    let mut reader = XmlReader::from_str(trimmed);
    reader.config_mut().check_end_names = true;

    let mut root_name: Option<String> = None;
    let mut depth = 0usize;
    let mut style_depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let local_q = e.local_name();
                let local: &str = local_q.as_ref();
                if depth == 0 {
                    if root_name.is_some() {
                        return Err("SVG has multiple root elements".to_string());
                    }
                    root_name = Some(local.to_ascii_lowercase());
                }
                validate_svg_element_attrs(local, e.attributes())?;
                if local.eq_ignore_ascii_case("style") {
                    style_depth += 1;
                }
                depth += 1;
            }
            Ok(Event::Empty(e)) => {
                let local_q = e.local_name();
                let local: &str = local_q.as_ref();
                if depth == 0 {
                    if root_name.is_some() {
                        return Err("SVG has multiple root elements".to_string());
                    }
                    root_name = Some(local.to_ascii_lowercase());
                }
                validate_svg_element_attrs(local, e.attributes())?;
            }
            Ok(Event::Text(e)) => {
                let unescaped = quick_xml::escape::unescape(e.as_ref())
                    .map_err(|err| format!("invalid SVG XML text: {err}"))?;
                if let Some(bad) = unescaped.chars().find(|&c| !is_xml10_char(c)) {
                    return Err(format!(
                        "SVG text contains disallowed XML 1.0 character U+{:04X}",
                        bad as u32
                    ));
                }
                if style_depth > 0 {
                    validate_svg_css_urls(&unescaped)?;
                }
            }
            Ok(Event::GeneralRef(e)) => match e.resolve_char_ref() {
                Ok(Some(ch)) => {
                    if !is_xml10_char(ch) {
                        return Err(format!(
                            "disallowed SVG XML 1.0 character reference: U+{:04X}",
                            ch as u32
                        ));
                    }
                }
                Ok(None) => {
                    let name: &str = e.as_ref();
                    if !matches!(name, "amp" | "lt" | "gt" | "quot" | "apos") {
                        return Err(format!("disallowed SVG XML entity reference: &{name};"));
                    }
                }
                Err(err) => {
                    return Err(format!("invalid SVG numeric character reference: {err}"));
                }
            },
            Ok(Event::DocType(e)) => {
                let dtd: &str = e.as_ref();
                let lower = dtd.to_ascii_lowercase();
                if dtd.contains('[') || dtd.contains("<!") || lower.contains("system") {
                    return Err(
                        "SVG DOCTYPE internal DTD subset or SYSTEM reference is not allowed"
                            .to_string(),
                    );
                }
            }
            Ok(Event::CData(e)) => {
                if style_depth > 0 {
                    let css: &str = e.as_ref();
                    validate_svg_css_urls(css)?;
                }
            }
            Ok(Event::End(e)) => {
                if depth == 0 {
                    return Err("unmatched closing XML tag in SVG".to_string());
                }
                let local_q = e.local_name();
                let local: &str = local_q.as_ref();
                if local.eq_ignore_ascii_case("style") && style_depth > 0 {
                    style_depth -= 1;
                }
                depth -= 1;
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("malformed SVG XML: {e}")),
        }
    }

    if depth != 0 {
        return Err("unclosed XML tags in SVG".to_string());
    }
    match root_name.as_deref() {
        Some("svg") => Ok(()),
        Some(other) => Err(format!("expected <svg> root element, got <{other}>")),
        None => Err("SVG has no root element".to_string()),
    }
}

fn is_disallowed_svg_element(local_name: &str) -> bool {
    matches!(
        local_name.to_ascii_lowercase().as_str(),
        "script"
            | "foreignobject"
            | "iframe"
            | "embed"
            | "object"
            | "applet"
            | "frame"
            | "frameset"
            | "base"
    )
}

fn is_svg_css_url_attr(key_local: &str) -> bool {
    matches!(
        key_local.to_ascii_lowercase().as_str(),
        "style"
            | "fill"
            | "stroke"
            | "filter"
            | "clip-path"
            | "mask"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "cursor"
            | "mask-image"
            | "background"
            | "background-image"
            | "border-image"
            | "shape-inside"
            | "shape-outside"
            | "offset-path"
    )
}

fn validate_svg_element_attrs(
    local_name: &str,
    attrs: quick_xml::events::attributes::Attributes<'_>,
) -> Result<(), String> {
    if is_disallowed_svg_element(local_name) {
        return Err(format!("disallowed active SVG element: <{local_name}>"));
    }
    let is_image = local_name.eq_ignore_ascii_case("image");
    let is_fe_image = local_name.eq_ignore_ascii_case("feimage");

    for attr_res in attrs {
        let attr = attr_res.map_err(|e| format!("invalid SVG XML attribute: {e}"))?;
        let raw_key: &str = attr.key.as_ref();
        let key_q = attr.key.local_name();
        let key_local: &str = key_q.as_ref();
        if key_local.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("on"))
            || raw_key.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("on"))
        {
            return Err(format!("disallowed SVG event handler attribute: {raw_key}"));
        }

        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| format!("invalid SVG attribute value: {e}"))?;
        if let Some(bad) = val.chars().find(|&c| !is_xml10_char(c)) {
            return Err(format!(
                "SVG attribute contains disallowed XML 1.0 character U+{:04X}",
                bad as u32
            ));
        }

        if key_local.eq_ignore_ascii_case("attributename") {
            let target = val.trim().to_ascii_lowercase();
            if target.starts_with("on")
                || matches!(target.as_str(), "href" | "xlink:href" | "src")
            {
                return Err(format!(
                    "disallowed SVG animation target attributeName: {val}"
                ));
            }
        }

        if key_local.eq_ignore_ascii_case("href") || key_local.eq_ignore_ascii_case("src") {
            if key_local.eq_ignore_ascii_case("href") && (is_image || is_fe_image) {
                validate_svg_image_href(&val, is_fe_image)?;
            } else {
                validate_svg_use_href(&val)?;
            }
        } else if is_svg_css_url_attr(key_local) {
            validate_svg_css_urls(&val)?;
        } else if val.contains(['(', '\\', '@']) {
            let decoded_lower = unescape_css(&strip_css_comments(&val)).to_ascii_lowercase();
            if decoded_lower.contains("url(")
                || decoded_lower.contains("@import")
                || decoded_lower.contains("image-set(")
            {
                validate_svg_css_urls(&val)?;
            }
        }
    }
    Ok(())
}

fn validate_svg_image_href(raw: &str, allow_fragment: bool) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if allow_fragment
        && let Some(frag) = trimmed.strip_prefix('#')
    {
        if !frag.is_empty() && !frag.chars().any(char::is_whitespace) {
            return Ok(());
        }
        return Err("invalid SVG <feImage> fragment reference".to_string());
    }
    if trimmed.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
        let rest = &trimmed[5..];
        let meta = rest.split(',').next().unwrap_or("");
        let mime = meta
            .split(';')
            .next()
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
        ) {
            process_typst_data_uri(trimmed)?;
            return Ok(());
        }
        return Err(format!("disallowed SVG embedded image MIME: {mime}"));
    }
    Err("SVG external or local <image>/<feImage> href is not allowed".to_string())
}

fn validate_svg_use_href(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if let Some(frag) = trimmed.strip_prefix('#')
        && !frag.is_empty()
        && !frag.chars().any(char::is_whitespace)
    {
        return Ok(());
    }
    Err("SVG external <use> href is not allowed".to_string())
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 2..].find("*/") {
            rest = &rest[start + 2 + end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn unescape_css(css: &str) -> String {
    if !css.contains('\\') {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let bytes = css.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 >= bytes.len() {
                out.push('\u{FFFD}');
                break;
            }
            if bytes[i + 1] == b'\r' {
                i += if bytes.get(i + 2) == Some(&b'\n') { 3 } else { 2 };
                continue;
            }
            if matches!(bytes[i + 1], b'\n' | b'\x0C') {
                i += 2;
                continue;
            }
            if bytes[i + 1].is_ascii_hexdigit() {
                let mut j = i + 1;
                let mut code: u32 = 0;
                while j < bytes.len() && j - (i + 1) < 6 && bytes[j].is_ascii_hexdigit() {
                    code = (code << 4) | (bytes[j] as char).to_digit(16).unwrap_or(0);
                    j += 1;
                }
                if j < bytes.len() {
                    if bytes[j] == b'\r' && bytes.get(j + 1) == Some(&b'\n') {
                        j += 2;
                    } else if matches!(bytes[j], b' ' | b'\t' | b'\n' | b'\r' | b'\x0C') {
                        j += 1;
                    }
                }
                let decoded =
                    if code == 0 || (0xD800..=0xDFFF).contains(&code) || code > 0x10FFFF {
                        '\u{FFFD}'
                    } else {
                        char::from_u32(code).unwrap_or('\u{FFFD}')
                    };
                out.push(decoded);
                i = j;
                continue;
            }
            let ch = css[i + 1..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        let ch = css[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn validate_svg_css_urls(css: &str) -> Result<(), String> {
    let stripped = unescape_css(&strip_css_comments(css));
    let lower = stripped.to_ascii_lowercase();
    if lower.contains("@import") {
        return Err("SVG CSS @import is not allowed".to_string());
    }
    if lower.contains("image-set(") {
        return Err("SVG CSS image-set() is not allowed".to_string());
    }
    let bytes = stripped.as_bytes();
    let lower_bytes = lower.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("url(") {
        let start = pos + rel + 4;
        let mut i = start;
        let mut quote: Option<u8> = None;
        let mut closed = false;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' && i + 1 < bytes.len() {
                    i += 1 + stripped[i + 1..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if b == q {
                    quote = None;
                }
            } else if b == b'\'' || b == b'"' {
                quote = Some(b);
            } else if b == b')' {
                closed = true;
                break;
            }
            i += stripped[i..].chars().next().map_or(1, char::len_utf8);
        }
        if !closed {
            return Err("unclosed CSS url() in SVG".to_string());
        }
        let mut arg = stripped[start..i].trim();
        if ((arg.starts_with('"') && arg.ends_with('"'))
            || (arg.starts_with('\'') && arg.ends_with('\'')))
            && arg.len() >= 2
        {
            arg = arg[1..arg.len() - 1].trim();
        }
        if !arg.starts_with('#')
            || arg.len() < 2
            || arg[1..]
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')' | '\\'))
        {
            return Err(
                "SVG CSS url() external or non-fragment reference is not allowed".to_string(),
            );
        }
        pos = i + 1;
        if pos >= lower_bytes.len() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_helpers {
    pub(crate) fn sample_2x2_bmp() -> Vec<u8> {
        let mut bmp = Vec::new();
        // File header (14 bytes): pixel offset 54, file size 54 + 16 = 70
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&70u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        // BITMAPINFOHEADER (40 bytes): 2x2, 24bpp, BI_RGB
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&2i32.to_le_bytes());
        bmp.extend_from_slice(&2i32.to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        bmp.extend_from_slice(&16u32.to_le_bytes());
        bmp.extend_from_slice(&2835i32.to_le_bytes());
        bmp.extend_from_slice(&2835i32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        // Bottom row (BGR + 2 bytes pad): blue, green
        bmp.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0]);
        // Top row (BGR + 2 bytes pad): red, white
        bmp.extend_from_slice(&[0, 0, 255, 255, 255, 255, 0, 0]);
        bmp
    }

    pub(crate) fn sample_2x2_tiff() -> Vec<u8> {
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2A\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes());

        tiff.extend_from_slice(&9u16.to_le_bytes());
        let mut push_tag = |tag: u16, ty: u16, count: u32, val: u32| {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&ty.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            if ty == 3 && count == 1 {
                tiff.extend_from_slice(&(val as u16).to_le_bytes());
                tiff.extend_from_slice(&0u16.to_le_bytes());
            } else {
                tiff.extend_from_slice(&val.to_le_bytes());
            }
        };

        push_tag(256, 4, 1, 2); // ImageWidth = 2
        push_tag(257, 4, 1, 2); // ImageLength = 2
        push_tag(258, 3, 3, 122); // BitsPerSample -> [8,8,8] at 122
        push_tag(259, 3, 1, 1); // Compression = None
        push_tag(262, 3, 1, 2); // Photometric = RGB
        push_tag(273, 4, 1, 128); // StripOffsets = 128
        push_tag(277, 3, 1, 3); // SamplesPerPixel = 3
        push_tag(278, 4, 1, 2); // RowsPerStrip = 2
        push_tag(279, 4, 1, 12); // StripByteCounts = 12
        tiff.extend_from_slice(&0u32.to_le_bytes()); // Next IFD = 0

        tiff.extend_from_slice(&8u16.to_le_bytes());
        tiff.extend_from_slice(&8u16.to_le_bytes());
        tiff.extend_from_slice(&8u16.to_le_bytes());
        tiff.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        tiff
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::{sample_2x2_bmp, sample_2x2_tiff};
    use super::*;

    const VALID_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
        0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
        0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
        0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
        0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    /// Pure-Rust RFC 1950 + RFC 1951 fixed-Huffman zlib encoder for `total_zeros` zero bytes.
    fn zlib_compress_zeros(total_zeros: usize) -> Vec<u8> {
        let mut out = vec![0x78u8, 0x9C];
        let mut bit_buf = 0u64;
        let mut bit_cnt = 0u32;
        let mut push_bits = |bits: u32, count: u32, out: &mut Vec<u8>| {
            bit_buf |= u64::from(bits) << bit_cnt;
            bit_cnt += count;
            while bit_cnt >= 8 {
                out.push((bit_buf & 0xFF) as u8);
                bit_buf >>= 8;
                bit_cnt -= 8;
            }
        };
        // BFINAL=1, BTYPE=01 (fixed Huffman)
        push_bits(0b011, 3, &mut out);
        // Literal 0x00 -> 8-bit fixed code 0b0011_0000 MSB-first == 0b0000_1100 LSB-first
        let mut rem = total_zeros;
        if rem > 0 {
            push_bits(0b0000_1100, 8, &mut out);
            rem -= 1;
        }
        // Symbol 285 (length 258, 0 extra bits): 8-bit 0b1100_0101 MSB-first == 0b1010_0011 LSB-first
        // Distance 0 (dist 1, 0 extra bits): 5-bit 0b00000
        while rem >= 258 {
            push_bits(0b1010_0011, 8, &mut out);
            push_bits(0, 5, &mut out);
            rem -= 258;
        }
        for _ in 0..rem {
            push_bits(0b0000_1100, 8, &mut out);
        }
        // End-of-block symbol 256: 7 zero bits
        push_bits(0, 7, &mut out);
        if bit_cnt > 0 {
            out.push((bit_buf & 0xFF) as u8);
        }
        // Adler-32 of `total_zeros` zero bytes: s1 = 1, s2 = total_zeros mod 65521
        let s2 = (total_zeros % 65_521) as u32;
        let adler = (s2 << 16) | 1;
        out.extend_from_slice(&adler.to_be_bytes());
        out
    }

    #[test]
    fn prepare_typst_local_image_transcodes_bmp_and_tiff_and_rejects_corrupt() {
        let png_res = prepare_typst_local_image(VALID_1X1_PNG, Some("png")).unwrap();
        assert_eq!(png_res.ext, "png");
        assert!(png_res.transcoded_png.is_none());

        let bmp = sample_2x2_bmp();
        let bmp_res = prepare_typst_local_image(&bmp, Some("bmp")).unwrap();
        assert_eq!(bmp_res.ext, "png");
        let bmp_png = bmp_res.transcoded_png.expect("BMP must transcode to PNG");
        assert!(validate_png(&bmp_png).is_ok());

        let tiff = sample_2x2_tiff();
        let tiff_res = prepare_typst_local_image(&tiff, Some("tiff")).unwrap();
        assert_eq!(tiff_res.ext, "png");
        let tiff_png = tiff_res.transcoded_png.expect("TIFF must transcode to PNG");
        assert!(validate_png(&tiff_png).is_ok());

        assert!(prepare_typst_local_image(b"not a png", Some("png")).is_err());
        assert!(prepare_typst_local_image(&VALID_1X1_PNG[..20], Some("png")).is_err());
        assert!(prepare_typst_local_image(b"<svg><unclosed></svg>", Some("svg")).is_err());
        assert!(prepare_typst_local_image(b"<html></html>", Some("svg")).is_err());
        assert!(
            prepare_typst_local_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", Some("svg"))
                .is_ok()
        );
    }

    #[test]
    fn process_typst_data_uri_transcodes_bmp_and_rejects_corrupt_or_bad_mime() {
        let bmp = sample_2x2_bmp();
        let uri = format!("data:image/bmp;base64,{}", STANDARD.encode(&bmp));
        let out = process_typst_data_uri(&uri).unwrap();
        assert!(out.starts_with("data:image/png;base64,"));
        let decoded = STANDARD
            .decode(out.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        assert!(validate_png(&decoded).is_ok());

        assert!(process_typst_data_uri("data:image/png;base64,AAAA").is_err());
        assert!(process_typst_data_uri("data:text/html;base64,PGh0bWw+PC9odG1sPg==").is_err());
        assert!(
            process_typst_data_uri(
                "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%2F%3E"
            )
            .is_ok()
        );
    }

    #[test]
    fn prepare_typst_local_image_handles_real_pillow_compressed_tiffs_and_raster_formats() {
        let samples = [
            ("tiff", "SUkqAAgAAAAKAAABBAABAAAACAAAAAEBBAABAAAACAAAAAIBAwADAAAAhgAAAAMBAwABAAAAAQAAAAYBAwABAAAAAgAAABEBBAABAAAAjAAAABUBAwABAAAAAwAAABYBBAABAAAACAAAABcBBAABAAAAwAAAABwBAwABAAAAAQAAAAAAAAAIAAgACAAAAAAeAA88AB5aAC14ADyWAEu0AFrSAGkAHg8eHh48Hi1aHjx4HkuWHlq0HmnSHngAPB4ePC08PDxaPEt4PFqWPGm0PHjSPIcAWi0eWjw8WktaWlp4WmmWWni0WofSWpYAeDweeEs8eFpaeGl4eHiWeIe0eJbSeKUAlksello8lmlalnh4loeWlpa0lqXSlrQAtFoetGk8tHhatId4tJaWtKW0tLTStMMA0mke0ng80oda0pZ40qWW0rS00sPS0tI="),
            ("tiff", "SUkqALYAAACAACBB4AA8eAAPFoAC08AAeJYAEtaAAtNIAGmEA8PRseB4WloPDw8B4lpaErQPGlpB6Gx2Qi0eTEtDwlngeFpLDw0rSRNIeIeKC2EzIllqjHgtGlLFo8LQtIdpTgATaWEuRUc0nitJY8IdaHhLNI8KUAJYlh6lw80zitodLW9aJZStJLROnB5aGkeV8tLRD024KVaYNpLRhgBpGkPWIeNJDxWuNJS2HCMNpZeAgAAKAAABAwABAAAACAAAAAEBAwABAAAACAAAAAIBAwADAAAANAEAAAMBAwABAAAABQAAAAYBAwABAAAAAgAAABEBBAABAAAACAAAABUBAwABAAAAAwAAABYBAwABAAAACAAAABcBBAABAAAArQAAABwBAwABAAAAAQAAAAAAAAAIAAgACAA="),
            ("tiff", "SUkqAIYAAAB4nAXBgQAEMRADwDU4gxjUIAY1iEENYlCDGNRgDd5giX6mqlAfC6rlYmp3aeoUPgDEEmjsQI0zcBHgIiluU+FpenhLCyK1JVkncuuOUia8acnHdnzbGb/KRsQcxc5N0nmTrhb6sK2+7qRfd0//ag7GnKuJ52W65zczf3bJTsEKAAABAwABAAAACAAAAAEBAwABAAAACAAAAAIBAwADAAAABAEAAAMBAwABAAAACAAAAAYBAwABAAAAAgAAABEBBAABAAAACAAAABUBAwABAAAAAwAAABYBAwABAAAACAAAABcBBAABAAAAfgAAABwBAwABAAAAAQAAAAAAAAAIAAgACAA="),
            ("tiff", "SUkqAM4AAAD+ABQeAA88AB5aAC14ADyWAEu0AFrSAGkCAB4P/h4RPB4tWh48eB5Llh5atB5p0h54BQA8Hh48Lf48Dlo8S3g8WpY8abQ8eNI8hwgAWi0eWjw8Wkv+Wgt4WmmWWni0WofSWpYLAHg8HnhLPHhaWnhp/ngIlniHtHiW0nilDgCWSx6WWjyWaVqWeHiWh/6WBbSWpdKWtBEAtFoetGk8tHhatId4tJaWtKX+tALStMMUANJpHtJ4PNKHWtKWeNKlltK0tNLD/tIKAAABAwABAAAACAAAAAEBAwABAAAACAAAAAIBAwADAAAATAEAAAMBAwABAAAABYAAAAYBAwABAAAAAgAAABEBBAABAAAACAAAABUBAwABAAAAAwAAABYBAwABAAAACAAAABcBBAABAAAAxgAAABwBAwABAAAAAQAAAAAAAAAIAAgACAA="),
            ("bmp", "Qk32AAAAAAAAADYAAAAoAAAACAAAAAgAAAABABgAAAAAAMAAAADEDgAAxA4AAAAAAAAAAAAAadIAeNIeh9I8ltJapdJ4tNKWw9K00tLSWrQAabQeeLQ8h7RalrR4pbSWtLS0w7TSS5YAWpYeaZY8eJZah5Z4lpaWpZa0tJbSPHgAS3geWng8aXhaeHh4h3iWlni0pXjSLVoAPFoeS1o8WlpaaVp4eFqWh1q0llrSHjwALTwePDw8SzxaWjx4aTyWeDy0hzzSDx4AHh4eLR48PB5aSx54Wh6WaR60eB7SAAAADwAeHgA8LQBaPAB4SwCWWgC0aQDS"),
            ("jpg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAAIAAgDASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDI8P8AgT7n7r9KKKKKdSXKXk2bYr6qveP/2Q=="),
            ("gif", "R0lGODdhCAAIAIUAANLS0rTSw9K0w7S0tJbStJa0pdKWtLSWpZaWlnjSpVrSlni0llq0h3iWh1qWeDzShx7SeDy0eB60aQDSaQC0WjyWaR6WWgCWS9J4pbR4ltJalrRah5Z4h5ZaeHh4eFp4aXhaaVpaWjx4Wh54SzxaSx5aPAB4PABaLdI8h7Q8eNIeeLQeaZY8aZYeWtIAabQAWpYAS3g8Wlo8S3geS1oePHgAPFoALTw8PB48LTweLR4eHgA8HgAeDzwAHh4ADwAAACwAAAAACAAIAAAISwB/+OhhowaMFy546MhBY0aLFSp24LghIwaLFChOlCARAkSHDRpMjBDxwQOHDBguWKjgoAGCAwYoSIjAYEGBAQImQHigIAGBAAACAgA7"),
            ("webp", "UklGRkwAAABXRUJQVlA4IEAAAADwAQCdASoIAAgAAUAmJagCdADdi13OdgAA/v0oSuPPjsn1zOrSh2ctCX2chJ9//9R/NBckl/v+ftD/2x/0BAAA"),
        ];
        for (ext, b64) in samples {
            let bytes = STANDARD.decode(b64).unwrap();
            let res = prepare_typst_local_image(&bytes, Some(ext))
                .unwrap_or_else(|e| panic!("failed to prepare {ext}: {e}"));
            if let Some(png_bytes) = res.transcoded_png {
                assert!(validate_png(&png_bytes).is_ok());
            }
            // Corrupt truncated variant must fail
            assert!(prepare_typst_local_image(&bytes[..bytes.len() / 2], Some(ext)).is_err());
        }
    }

    #[test]
    fn tiff_deflate_bomb_is_bounded_and_rejected_fast() {
        use std::time::Instant;

        // 16 MiB of zeros compressed into a small zlib stream on a 1x1 RGBA (expected_len = 4) TIFF
        let compressed = zlib_compress_zeros(16 * 1024 * 1024);

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II\x2A\x00");
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&9u16.to_le_bytes());
        let mut push_tag = |tag: u16, ty: u16, count: u32, val: u32| {
            tiff.extend_from_slice(&tag.to_le_bytes());
            tiff.extend_from_slice(&ty.to_le_bytes());
            tiff.extend_from_slice(&count.to_le_bytes());
            if ty == 3 && count == 1 {
                tiff.extend_from_slice(&(val as u16).to_le_bytes());
                tiff.extend_from_slice(&0u16.to_le_bytes());
            } else {
                tiff.extend_from_slice(&val.to_le_bytes());
            }
        };
        let bps_off = 8u32 + 2 + 9 * 12 + 4;
        let strip_off = bps_off + 8;
        push_tag(256, 4, 1, 1); // ImageWidth = 1
        push_tag(257, 4, 1, 1); // ImageLength = 1
        push_tag(258, 3, 4, bps_off); // BitsPerSample = [8,8,8,8]
        push_tag(259, 3, 1, 8); // Compression = Deflate (8)
        push_tag(262, 3, 1, 2); // Photometric = RGB
        push_tag(273, 4, 1, strip_off);
        push_tag(277, 3, 1, 4); // SamplesPerPixel = 4
        push_tag(278, 4, 1, 1);
        push_tag(279, 4, 1, compressed.len() as u32);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&[8, 0, 8, 0, 8, 0, 8, 0]);
        tiff.extend_from_slice(&compressed);

        let start = Instant::now();
        let res = prepare_typst_local_image(&tiff, Some("tiff"));
        let elapsed = start.elapsed();
        assert!(res.is_err(), "16 MiB deflate bomb on 1x1 TIFF must be rejected");
        assert!(
            elapsed.as_millis() < 100,
            "bounded TIFF deflate rejection took too long: {elapsed:?}"
        );
    }

    #[test]
    fn validate_webp_accepts_animated_and_lossless_and_lossy_alpha() {
        let fixtures = [
            // Valid VP8L lossless 8x8
            "UklGRh4AAABXRUJQVlA4TBEAAAAvB8ABAAdQiirUo/+BiOh/AAA=",
            // Valid animated lossy WebP (VP8X + ANIM + 2x ANMF/VP8)
            "UklGRsoAAABXRUJQVlA4WAoAAAACAAAAAwAAAwAAQU5JTQYAAAAAAAAAAABBTk1GSgAAAAAAAAAAAAMAAAMAAGQAAAJWUDggMgAAADABAJ0BKgQABAABQCYloAADcAD+8ut///mwP/bz/wR6Af//0uD//pcH//S4P/SkAAAAQU5NRkwAAAAAAAAAAAADAAADAABkAAAAVlA4IDQAAAA0AQCdASoEAAQAAAAmJaAAA3AA/ukiH//3nz//ufP/+58/6M///yn7//I4//8jj/5QIAAA",
            // Valid animated lossless WebP (VP8X + ANIM + 2x ANMF/VP8L)
            "UklGRoQAAABXRUJQVlA4WAoAAAASAAAAAwAAAwAAQU5JTQYAAAAAAAAAAABBTk1GKAAAAAAAAAAAAAMAAAMAAGQAAAJWUDhMDwAAAC8DwAAQBxD9jwIGIqL/AQBBTk1GKAAAAAAAAAAAAAMAAAMAAGQAAABWUDhMDwAAAC8DwAAAB9D/iP4HIqL/AQA=",
            // Valid lossy+alpha WebP (VP8X + ALPH + VP8)
            "UklGRlQAAABXRUJQVlA4WAoAAAAQAAAABwAABwAAQUxQSAoAAAABB1DAiAhERP8DVlA4ICQAAABQAQCdASoIAAgAAUAmJQBOgC6gAP77LkvF3YjjJ4dVU9ffoAA=",
        ];
        for b64 in fixtures {
            let bytes = STANDARD.decode(b64).unwrap();
            let res = prepare_typst_local_image(&bytes, Some("webp"));
            assert!(res.is_ok(), "valid WebP rejected: {res:?}");
        }
    }

    #[test]
    fn validate_jpeg_gif_webp_reject_header_valid_corrupt_bitstreams() {
        // Valid progressive JPEG, grayscale JPEG, and animated GIF must still pass
        let valid_cases = [
            ("jpg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wgARCAAQABADASIAAhEBAxEB/8QAFQABAQAAAAAAAAAAAAAAAAAAAAX/xAAUAQEAAAAAAAAAAAAAAAAAAAAE/9oADAMBAAIQAxAAAAGGGF//xAAUEAEAAAAAAAAAAAAAAAAAAAAg/9oACAEBAAEFAh//xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAEDAQE/AX//xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAECAQE/AX//xAAUEAEAAAAAAAAAAAAAAAAAAAAg/9oACAEBAAY/Ah//xAAUEAEAAAAAAAAAAAAAAAAAAAAg/9oACAEBAAE/IR//2gAMAwEAAgADAAAAEPP/xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAEDAQE/EH//xAAUEQEAAAAAAAAAAAAAAAAAAAAA/9oACAECAQE/EH//xAAUEAEAAAAAAAAAAAAAAAAAAAAg/9oACAEBAAE/EB//2Q=="),
            ("jpg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAAQABABAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oACAEBAAA/AOIooor/2Q=="),
            ("gif", "R0lGODlhBAAEAIEAAP8AAAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAABAAEAAAICQABCBxIsCCAgAAh+QQBCgABACwAAAAABAAEAIEA/wAAAAAAAAAAAAAICQABCBxIsCCAgAA7"),
        ];
        for (ext, b64) in valid_cases {
            let bytes = STANDARD.decode(b64).unwrap();
            assert!(
                prepare_typst_local_image(&bytes, Some(ext)).is_ok(),
                "valid {ext} fixture must pass"
            );
        }

        // 1. Corrupt JPEG: SOI + SOF0 + SOS + garbage + EOI (missing DQT/DHT & invalid bitstream)
        let corrupt_jpg: &[u8] = &[
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x0B, 8, 0, 2, 0, 2, 1, 1, 0x11, 0, // SOF0 2x2 1-comp
            0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0, // SOS
            0x12, 0x34, 0x56, 0x78, // garbage
            0xFF, 0xD9, // EOI
        ];
        assert!(prepare_typst_local_image(corrupt_jpg, Some("jpg")).is_err());

        // 2. Corrupt GIF: GIF89a + 0x2C + invalid LZW stream + 0x3B
        let corrupt_gif: &[u8] = &[
            b'G', b'I', b'F', b'8', b'9', b'a',
            2, 0, 2, 0, 0x00, 0, 0, // 2x2, no GCT
            0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0x00, // 2x2 image descriptor
            0x02, // LZW min code size = 2
            0x02, 0xFF, 0xFF, // invalid LZW sub-block (out-of-range codes)
            0x00, // sub-block terminator
            0x3B, // trailer
        ];
        assert!(prepare_typst_local_image(corrupt_gif, Some("gif")).is_err());

        // 3. Corrupt WebP: RIFF/WEBP + VP8L 0x2F + garbage payload
        let mut corrupt_webp = Vec::new();
        corrupt_webp.extend_from_slice(b"RIFF");
        corrupt_webp.extend_from_slice(&20u32.to_le_bytes());
        corrupt_webp.extend_from_slice(b"WEBP");
        corrupt_webp.extend_from_slice(b"VP8L");
        corrupt_webp.extend_from_slice(&8u32.to_le_bytes());
        corrupt_webp.extend_from_slice(&[0x2F, 0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF]);
        assert!(prepare_typst_local_image(&corrupt_webp, Some("webp")).is_err());
    }

    #[test]
    fn validate_svg_rejects_external_or_unsafe_image_and_style_urls_and_allows_safe() {
        let unsafe_svgs = [
            br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="http://127.0.0.1/x.png"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="missing.png"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><filter id="f"><feImage href="missing.png"/></filter></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><svg:image xmlns:svg="http://www.w3.org/2000/svg" href="file:///etc/passwd"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><style>rect{fill:url(http://127.0.0.1/y)}</style><rect width="10" height="10"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect style="fill:url('https://evil.example/a.svg')" width="10" height="10"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/svg+xml;base64,PHN2Zy8+"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/png;base64,AAAA"/></svg>"#.as_slice(),
        ];
        for svg in unsafe_svgs {
            assert!(
                prepare_typst_local_image(svg, Some("svg")).is_err(),
                "unsafe SVG must be rejected: {}",
                String::from_utf8_lossy(svg)
            );
        }

        let safe_png_b64 = STANDARD.encode(VALID_1X1_PNG);
        let safe_svg = format!(
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">"#,
                r#"<defs><linearGradient id="grad"><stop offset="0" stop-color="red"/></linearGradient></defs>"#,
                r#"<style>rect {{ fill: url(#grad); }}</style>"#,
                r#"<rect style="stroke: url('#grad')" width="10" height="10"/>"#,
                r#"<image href="data:image/png;base64,{}" width="4" height="4"/>"#,
                r#"</svg>"#,
            ),
            safe_png_b64
        );
        assert!(prepare_typst_local_image(safe_svg.as_bytes(), Some("svg")).is_ok());
    }

    #[test]
    fn validate_jpeg_rejects_non_huffman_dct_sof_markers() {
        for marker in [0xC3u8, 0xC5, 0xC6, 0xC7, 0xC9, 0xCA, 0xCB, 0xCD, 0xCE, 0xCF] {
            let jpg = [
                0xFF, 0xD8, // SOI
                0xFF, marker, 0x00, 0x0B, 8, 0, 2, 0, 2, 1, 1, 0x11, 0, // SOFn
                0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0, // SOS
                0x00, 0xFF, 0xD9, // dummy entropy + EOI
            ];
            assert!(
                prepare_typst_local_image(&jpg, Some("jpg")).is_err(),
                "non-DCT/unsupported JPEG SOF marker 0x{marker:02X} must be rejected"
            );
        }
    }

    #[test]
    fn validate_vp8_handles_diverse_valid_frames_and_rejects_corrupt_token_partitions() {
        let valid_vp8_b64 = [
            // 16x16 noisy RGB VP8
            "UklGRjgBAABXRUJQVlA4ICwBAABQBgCdASoQABAAAQAcJbACdEyZ2LH7AH7QfsB7MxS1fEF8jewB/HP6H/sesB+oHsV/oAZfRk5jG3vTgAD++Kne3z5ehkB6z/SR/Vm3PkAEZj7Uf/3x89PKzd0y+NYGz6INP4a7Eh4O3+d+HFHf4juPJDkfnu2sOWQgfJyUDivj+/6AHj+TWqF9c9DuPf5NuQfR88kzgQehb6Uu47oNBMiY07/7rf0XOPzPihmm250//gx0uCqeH4pq/59P9KWpZvbo/QGHP3YQL80qj+fjPWdvYLHxy1NDdethXgn//9UtN/01Cszc+en/yv/fv7dfqIjr58epGEwBcD3xd7NbwtjzO+DXHj8LhrPlYx1/2Hfv5DE2BXjcE51eRILbqyZyYcQdjyOiu9OAZCIZAAA=",
            // 13x17 odd-dimension RGB VP8
            "UklGRmYBAABXRUJQVlA4IFoBAADwBwCdASoNABEAPlEejEQjoaEYBAA4BQS2AE6ZQjwnYBUgUI7/gNUA9AD9QOsR/YD0u3AA2gHOpZ4XlXpZhQO4+wXTJ2VN5gAA/vXyf8x3zeZDg2wu1KoZ0don8+L2fMCmt8P/xP3H/Gx5AFFaCdnPTNPh/gvkob7X7H7DMv0yRwMU6Zb1f+neNm6fvUQ4GYf0S1aJL3pAhBJPbijDxD58U5Gk6RRsTslnqp/lNlZV85mqHAUV/57EXKonvDX9p3haSz1D8Hh94aSdanWBX//MVl6dfxhB8H//vZo/TRrRtoqGPPzDRfh/PG387qlwcO/iTzc71dJrDAUSvxF1q/bB/HPp87AgIGqD//4xV8brDIPP7/+iyC//4zzc7+g/+LM//zQXjDTgf3H2vNNz9ZmEt4DmDcP+szCW8EQoPD/TG/55PoTLzri/Oo4/TG/55PoTLzri/OoQAAAA",
            // 33x33 multi-macroblock RGB VP8
            "UklGRr4EAABXRUJQVlA4ILIEAABQGwCdASohACEAPlEejEQjoaEXFAA4BQS2AE6ZQj0H278AP2A+ASuv1v8AfszxMBRMwD3x/6D+Z+4DlAPUB/Dv5X/u/YB+jP+v/2Pu8f0v+q9YB/S/9p1gH7Aew7+pPo/f8P/d/AZ+un7P+z1/9LpL4L+B7vqoBdad4H9A6z7JD/gPABqsu80/gNdL/LeDD8a/snqHf1H/lf1H0+P9P7gPZH8u/+L3Cv5d/UP+h6s3ql/Y72Ov1gG7ofl9Iz8Xa/mixS9/NbcT5U64P/8FM7mFfeCCIxCCvSMbXaM8h0EVQuaxIAD+8bAoB4t1UAtz/vauSnBZypE6q3986PqfEw/3AL5E0OzRVo10BCa+hjEpSzBYPm+6txOqBypzm2xterLNd7o55qCdFt1QgMQDb2x+rHidpQerteY5PITRhIcihXev1pbupgPWsuAkdN7k0l8ajD3NJ5JhagKsf2H4jzH/zvQPqKQgy2o9V1aim8VewEeUleqCOM8rF8J3h3NvpPo2LfFLnvLAzCdzWGoBuZRSQ9GST4EjqqazccZgaK2hl338TrU6ujfSa516yQ5s4NPkrgXNXPcNd/1hRJWf7mLvvBpn049ouHbZy14hvNmvWA5yDctWxwxmac8Tvg7/gCQOv3PVt8hrK1JsodCP5Q7d8ZKYpsqD9PGPuvMNeOek+uLC8ve1Sri4zdrpVTKzDVbyneBL+Knh2nIYNSfyHaxu/gByeTHteabmz8/d8JGgWwFMwZXQy58tcohj1W2wv5+8wAp68x3YfW+PDH+1syd0WekgE7Xw2Jj2pmjWK+M738AZPCiHl6fBtNgqpnd9OFaMBnu2NisGisRFfyYmdeJ8qvo0vr+dRe90pvFizTfprrxqArlCa6rYLTBJ5v3dSyLy1k+oD46QvOvRp3pZTxTEjY5Judh1+pY8c0+X0oDP6zXm0i5F8Fryy+r7pS1eN+40Z2r1KylCrMktf94KV/KCnZX5CWThCC4IkiJwxCMoCuAw4tpXR7W/QjDXygza4sc1gFNb6HCwq8gIm8AXvBnPj/TRZDLt9erge3ZJuO26dG9jRUKQTREq4nd1K99DtRYRBf3mOBw1jI/cgsB3PzXw/WlUwlbN2CTECl+fKlOD4XRGX7HkS50y4OzAaKe6+o95LbKRhl94ct3ez+bAQwVEqqPHRz/J09VpJ21D8RrD59kgp8i7ne5SuAytDSqb8/ClGo4+Il2t/fCAQMsKdybN35Xyv2xJgG8CqfdpBpldyPiks4k0lgOAJh+UpP5hV8S9sYFHje/MqaX+XlEsNMUD2fo1yIfJDldopF3rJkL0EcrKwfDAsTDX/XDNxpmOHa9fz++8GcP6Qf44cSOUKv+fCsZW47XJxp9+5apzFsrfaBlcyfxUS+23RxHXurssWtsZtYIGn6v/8/8GXq9zPPlP+O+uGD/yN/kr5e/HDlJ3IDXJzVyv2GScguwI2e0GaQLG5Oh4xDlbsUU5kd/i7QZw3cMtI7/F2gzhu4f/3d3yIXmRzrb8T3vlZC3sRb+4HnWvxDRbWI6vgM2G2sR1fAZtid2q+PpZ5rBs+kC7Dx9LPNYNoj/5Wd0zioLMl7egywEAAA==",
            // 32x32, 48x48, 64x64 solid black RGB VP8 (regression for tier5 r9)
            "UklGRjIAAABXRUJQVlA4ICYAAADQAgCdASogACAAPm00lkekIyIhKAgAgA2JaQAAPaOgAP77nMAAAA==",
            "UklGRjYAAABXRUJQVlA4ICoAAAAwAwCdASowADAAPm02mEikIyKhI4gAgA2JaQAAG4G9Pg4AAP77nMAAAAA=",
            "UklGRjoAAABXRUJQVlA4IC4AAACQAwCdASpAAEAAPm02mEkkIyKhIggAgA2JaQAAEDdTUAV4hbkAAP77nMAAAAAA",
            // 32x32, 48x48, 64x64, 80x80 solid color RGB VP8
            "UklGRkQAAABXRUJQVlA4IDgAAAAQAwCdASogACAAPm00lkekIyIhKAgAgA2JZQB2AACAoKAA/u3O3//56Z/W38f+Zn/kZDbmAAAAAA==",
            "UklGRkgAAABXRUJQVlA4IDwAAABwAwCdASowADAAPm02mEkkIyKhI4gAgA2JZwB2AAA5qPVKCAAA/u3O3//56Z/W38f+Zn/kZDbmAAAAAAA=",
            "UklGRkoAAABXRUJQVlA4ID4AAADQAwCdASpAAEAAPm02mEkkIyKhIggAgA2JaQB2AAAgbqagCvELcgAA/u3O3//56Z/W38f+Zn/kZDbmAAAAAA==",
            "UklGRlAAAABXRUJQVlA4IEQAAABQBACdASpQAFAAPm02mUmkIyKhIUgAgA2JaQB2AAAT40aNGjRo0aNGjPwAAP7tzt//+emf1t/H/mZ/5GQ25gAAAAAAAA==",
            // 100x75 gradient RGB VP8
            "UklGRogCAABXRUJQVlA4IHwCAAAQEgCdASpkAEsAPmkskUWkIrAXyW+NAAaEtBbAFIAedV/CLOWl8r+QH8A6V3oLwz+0mE7+zP2M+cA/kH2AcIDyQMkA/WD0rv0l+CnygHvPWV33HsKQCvnCC+L6j8ojVqHiI+Xt8zHeKyEChrUKPf6vBRopNLdHc0gO3C41E2hcMqA6H60DQqc77Gjrz3uVYjkFxJh7C7L/+GAA/v8+fvx1mndOHlq4ZqE5MMDxxDdFzrvhK/5W8efnr9naLkHRBe/NB/lHDWPRmxDOLJTTtj0T3h8V0x8iCcozWq04l132/5yz+tmIXBdbNn3DCghROOnncMRVQ1/Hel41S1UNIT75Ff3B3+AdkJzSIu51Q1TEsFOMeYKyL77puMnQW4Rwr5ShmjLGnIESoAC/l5UcSE4ILoMY68DOnBr/kjTiYqflO7D8m3+bM5rmrE0FDWR0FwQm8iAfcCYPVU15lA9vDPnuHH5LOvIATpLbsORNPSJeJ/er7OrxVDpfSJeKIKf97X//z/t3zjb08iijY4gvr4OGYKVyUpZduHan9dXW46F+rpP32IA//78n/9eM/B//zdgXIV8U6t0drwZ5g4NtuTeH+dg+ORf3sNTwQPl/72Gp4HoDVV+yJBbhQDgjz+Iy7kU2lP/JXOxIA5iuxIxH7j3H9i7h5SILiw+3aqqBN+XrEdxikOMQSgQbcFhjGYarpYzTtplYZUY5UpSuL+DkKvX6YbjHWTvYe30AG6f09SMhkcbSk3cBp4K7EjEtfTPvcHVb+leflL6cMV/nWd1nTqOO/znqxxq+4D+6NrCVzfx3ZQ9JaQBurcM/d++08snAjUKyBx5DXrhmE/wAAAA=",
            // 48x48 noisy multi-macroblock B_PRED RGB VP8 (exercises VP8_KF_BMODE_PROBS[9] & VP8_COEFF_UPDATE_PROBS)
            "UklGRlIHAABXRUJQVlA4IEYHAACwIACdASowADAAAUAmJbACdMoR9HIEtTTECBV6fUBzAP856gPMB5Q3qA/Yb2AP1a6wD+j/572AP2x9Ub/K/tf8AX7G/uL8BH7Qf//rAPQA3gXZZiC4ufJntv6gOAO0D+N/aT9b/YPKXvB97WTHvn9gVj39O9AL1r+Zf6n+xeGFqBd0PRP/K/9L54/zzwBvj39O/wHuAfyD+hf7P/Df2L9qvoe/Qv9v/cfzO9hH41/RP9L/cv8J+zH2A/x3+Zf7T+2f5b9pfli9S/63exB+phuNMUjXVzDqK3To6BdDDK0msU4SRloQ8BB4oq/apHw+QXvs6x5V//DZ1+5VtA/MGyhcMJFU7dGwRManQ5UITwAA/kutO0gwzaL7vmlLIZ+0j/cepsIDjzoBsb9GbbIGUJdaIKNXJq1T9WeTrg97pajaD9KAR6NCRO8PTCTTEsG/QZC2GFKnf9/QA+1lSk9t6DUtloviL7pyScnQyjyZRSijQhBWGQ7IoUeeufM64rlsfIBm5UvVuvTadnGW2tdUD3lsD7RN5Qre90i8GN1Hsf4/81LL6PhiFfbADQpa3fmjtgNL6MEe0wP+aZXVs48TYmKq/cv3vZuXyhH5fG4cnrESWOooLw2KrBV01pAJbV/H1juq9/CA0Bgluw2ft4jCSH7url/ZZKp00iBV0h8+WdZEYaVyblHXVEsonhR7/9kX11rV2iOz5cRJo2tqtHiqf0eOz217y5ME4yQ51SxWJvk6fslKynjtoffYgQndK62ZSroQHlck8TleP/II/ywXLRfb4X7H2HJLyCZeBeQw0QI5HGz5l7pMnZY6PTiHrQBlmqlucdcXuapHo25Hl1HM2OXP1t5akPX/Gp/ZsVw2MHIk9/TRh9M6CE9ASpvHD9si83ZzDt5uXCvGz0tqvbzghaX00LJLXid0/GyoBeXvhZlCzEXfq09cvMyr/9snsAnyQvEpV1vu0EH7B8ryKUEYXls31dwdcdfJ421/4mtxrXMLLlvbthQZW40sdghvgHQ4Kg8QVk7VtbFmxSxwjWKRu+lv58tbZPzvnLtoEVtT37Gn2Pf2ouzq9S7NfSG5TNmXcpAmoiXJrHgdFsArdnWzjqsJMNfT5KfAXjmlpi6+ZLxjl4IXGithz15+sYiIKPr/Yg6+uEaJ2r5+r+RMChVsBg9373CLdJW1PxaLNxWFNPwzFrreZYUxpdKfooaWY3Sa5+3cwTYgq6j0lzvGWPOXhbseZZKCIVWOjp0Oyq/toTmRBdA1uJWXtGWVW6tsU/j2+9YbFjmI1BtYI5+HSSQ8Zw7lvTl//JQ1z3XzXxp/N4ixKEEvgdyC9tiOJ9NtfOTaxmTtyDnwRCk+2K13FLysL+N6efZULJogO6Y0JZ7UVSUDIyU4cHRRs5K4eMEWBYAEv4G029dEEeXnTr09lnO0/h72L1QZHDA7AbzZRNrPLp7tvtDNsJlr2T426rsokjQ0y6YfaQJdCOdbVGRoGMryxMjIp1M4EoKmBrGl8TWhj3HAthj8CxXRnIZNgbf1ipPUaG3hLOs26C48yCUPlYSYmJ/Drb5gGPyCdx8liYq3RSxDpdre/baBbs+T7jovpXdzGNSwsXfx+yiRvURUUpmfMcdb1ZJmG+XQWOLiHYW2aMiqlYL1qdsV5vLmR0CZej8Rufs64zMUO51klu1tR20oqq07cpvIylgcKNo5CVmzssJ7HILokVkt9ZfSSWpe3tD3IB1njjF3FS7b1VW9vwhne8U+aJ8XgsW5Ux3NOuovPZkU6HA6m1CHebXiEAvHi+8L7SwY7wZdTjLucJ2dmMOw1p3wN+QtpNW5Vm8FHGHBs7x+ZvEs/srqimfFNyyS0FVlPUfHKtYgctNr4P0lO2HZedRGWNsA+cVGu9iN1cFW/lBKu81bFWGmsNwSex5UCmFqDHduXeFHYKfZVOMLeJtt3URfxkfEqa07jglvB9f5OUgQ31YjOpBr9APLEk26GiGLLsxffhjoAgGBQaLj4FiPhdubCLwbrTtssvsWaPEzq0VYHxsVHkhQi/CyTIRTC/RSXsaWyyFwrxKn86zdN4nXyZhAsQTP6NPRIDyhBYg85Xv8wIFV3v53lKDXlirgF0dRAqtdNkuAk+p3Xw0+BywmAvAKGvf6ewMAM5q3CcIOHOR2k8QnLuk2euy3NGfUkChRHNojdstBUNUm2NbsaGcqUr/nzUM5RRx3FKhsLRm+DcifOSZh+NhlF0w+1lQP/VwIskvwQQxUc6yBZ3GSX28SFh5qgCQl+VtcFq/NdidP+7M0fl9PGq6vNGqx8xZehewaCjgFlaCA26j/1+5lz46TegW1SaDy7LgBGv96aOrU69xyWmzvCBuVGLEhxE8Lg/xaeppwg6N8Y+WvwnGf0mPbwe0+O7i0kHjvh0rdSUgPpdPI5bN9AhtVkPj51ed2T6+rC7cZ/bCacLDjBi8fz+Wh1DnNWT23Yg7Q32QcJg+pZjFhajOicAAAAA==",
        ];
        for (idx, b64) in valid_vp8_b64.iter().enumerate() {
            let bytes = STANDARD.decode(b64).unwrap();
            assert!(
                prepare_typst_local_image(&bytes, Some("webp")).is_ok(),
                "valid VP8 WebP fixture #{idx} must pass validation"
            );
            // Genuinely truncated partition/frame must fail
            if bytes.len() > 24 {
                assert!(
                    prepare_typst_local_image(&bytes[..bytes.len() - 6], Some("webp")).is_err(),
                    "truncated VP8 WebP fixture #{idx} must fail validation"
                );
            }
        }

        // Valid 16x16 VP8 keyframe header + 32 zero bytes in partition 0 + corrupt 0xFF*4 token partition
        let mut bad_vp8 = Vec::new();
        let chunk_len = 10u32 + 32 + 4;
        let riff_len = 4 + 8 + chunk_len;
        bad_vp8.extend_from_slice(b"RIFF");
        bad_vp8.extend_from_slice(&riff_len.to_le_bytes());
        bad_vp8.extend_from_slice(b"WEBP");
        bad_vp8.extend_from_slice(b"VP8 ");
        bad_vp8.extend_from_slice(&chunk_len.to_le_bytes());
        let frame_tag: u32 = (32u32 << 5) | 0x10; // keyframe, version 0, show_frame=1, first_part_len=32
        bad_vp8.extend_from_slice(&frame_tag.to_le_bytes()[..3]);
        bad_vp8.extend_from_slice(&[0x9D, 0x01, 0x2A]);
        bad_vp8.extend_from_slice(&16u16.to_le_bytes());
        bad_vp8.extend_from_slice(&16u16.to_le_bytes());
        bad_vp8.extend_from_slice(&[0u8; 32]);
        bad_vp8.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert!(
            prepare_typst_local_image(&bad_vp8, Some("webp")).is_err(),
            "VP8 WebP with corrupt token partition must be rejected"
        );
    }

    #[test]
    fn validate_svg_rejects_dtd_entities_and_custom_general_refs() {
        let bad_svgs = [
            br#"<?xml version="1.0"?><!DOCTYPE svg [<!ENTITY x SYSTEM "file:///C:/Windows/win.ini">]><svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&x;</text></svg>"#.as_slice(),
            br#"<!DOCTYPE svg [<!ENTITY foo "bar">]><svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><text>&custom;</text></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg"><text>&#99999999;</text></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#xFFFE;</text></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#xFFFF;</text></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" data-x="&#1;"/></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" data-x="&custom;"/></svg>"#.as_slice(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><text>\x01</text></svg>".as_slice(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><!-- \x1F --><rect width=\"10\" height=\"10\"/></svg>".as_slice(),
        ];
        for svg in bad_svgs {
            assert!(
                prepare_typst_local_image(svg, Some("svg")).is_err(),
                "unsafe/invalid SVG entity payload must be rejected: {}",
                String::from_utf8_lossy(svg)
            );
        }
        for cp in 0u32..=0x1F {
            if matches!(cp, 0x9 | 0xA | 0xD) {
                continue;
            }
            let dec_svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#{cp};</text></svg>"#
            );
            let hex_svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>&#x{cp:X};</text></svg>"#
            );
            assert!(
                prepare_typst_local_image(dec_svg.as_bytes(), Some("svg")).is_err(),
                "SVG decimal char ref &#{cp}; must be rejected"
            );
            assert!(
                prepare_typst_local_image(hex_svg.as_bytes(), Some("svg")).is_err(),
                "SVG hex char ref &#x{cp:X}; must be rejected"
            );
        }

        let good_svgs = [
            br#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><text>A &amp; B &lt; C &#65; &#x42; &#9; &#10; &#13; &#x1F600;</text></svg>"#.as_slice(),
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" data-t="&#9;"/></svg>"#.as_slice(),
        ];
        for svg in good_svgs {
            assert!(
                prepare_typst_local_image(svg, Some("svg")).is_ok(),
                "valid SVG with standard XML entities / plain PUBLIC DOCTYPE / XML 1.0 whitespace refs must pass"
            );
        }
    }

    #[test]
    fn validate_svg_blocks_active_tags_event_handlers_presentation_urls_and_css_hex_escapes() {
        let active_or_exfil_svgs: &[&[u8]] = &[
            br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="10" height="10"><body xmlns="http://www.w3.org/1999/xhtml"><iframe src="http://127.0.0.1"/></body></foreignObject></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><iframe src="http://127.0.0.1"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><embed src="http://127.0.0.1"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><object data="http://127.0.0.1"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect width="1" height="1"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect onclick="fetch('//evil')" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><a href="javascript:alert(1)"><text>x</text></a></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="url(https://evil.example/p.svg#g)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect stroke="url(http://127.0.0.1/s)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect filter="url(http://127.0.0.1/f#a)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect clip-path="url(//evil.example/c#p)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect mask="url(file:///etc/passwd#m)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect style="fill:\75\72\6c(http://127.0.0.1/hex)" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="u\000072l('https://evil.example/hex2')" width="5" height="5"/></svg>"#,
            br#"<svg xmlns="http://www.w3.org/2000/svg"><style>\40 import 'https://evil.example/x.css';</style></svg>"#,
        ];
        for payload in active_or_exfil_svgs {
            assert!(
                prepare_typst_local_image(payload, Some("svg")).is_err(),
                "SVG active/exfil payload must be rejected: {}",
                String::from_utf8_lossy(payload)
            );
        }

        let safe_fragment_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">
            <defs>
                <linearGradient id="g1"><stop offset="0" stop-color="blue"/></linearGradient>
                <clipPath id="c1"><rect width="10" height="10"/></clipPath>
                <mask id="m1"><rect width="10" height="10" fill="white"/></mask>
                <filter id="f1"><feGaussianBlur stdDeviation="1"/></filter>
            </defs>
            <rect width="10" height="10" fill="url(#g1)" stroke="url('#g1')" clip-path="url(#c1)" mask="url(#m1)" filter="url(#f1)"/>
        </svg>"#;
        assert!(prepare_typst_local_image(safe_fragment_svg, Some("svg")).is_ok());
    }

    #[test]
    fn progressive_jpeg_sof2_dimensions_and_tiff_memory_cap_are_enforced() {
        // Oversized progressive JPEG SOF2 (0xFFC2, 40000x40000 > MAX_DIMENSION) rejected
        let oversized_sof2 = [
            0xFF, 0xD8, // SOI
            0xFF, 0xC2, 0x00, 0x0B, 8, 0x9C, 0x40, 0x9C, 0x40, 1, 1, 0x11, 0, // SOF2 40000x40000
            0xFF, 0xD9,
        ];
        assert!(prepare_typst_local_image(&oversized_sof2, Some("jpg")).is_err());

        // Forged 8192x4096 16-bit RGBA TIFF (raw = 256 MiB > MAX_TIFF_DECOMPRESSED_BYTES) rejected immediately without OOM
        let mut big_tiff = Vec::new();
        big_tiff.extend_from_slice(b"II\x2A\x00");
        big_tiff.extend_from_slice(&8u32.to_le_bytes());
        big_tiff.extend_from_slice(&8u16.to_le_bytes());
        let mut push_tag = |tag: u16, ty: u16, count: u32, val: u32| {
            big_tiff.extend_from_slice(&tag.to_le_bytes());
            big_tiff.extend_from_slice(&ty.to_le_bytes());
            big_tiff.extend_from_slice(&count.to_le_bytes());
            if ty == 3 && count == 1 {
                big_tiff.extend_from_slice(&(val as u16).to_le_bytes());
                big_tiff.extend_from_slice(&0u16.to_le_bytes());
            } else {
                big_tiff.extend_from_slice(&val.to_le_bytes());
            }
        };
        let bps_off = 8u32 + 2 + 8 * 12 + 4;
        let strip_off = bps_off + 8;
        push_tag(256, 4, 1, 8192);
        push_tag(257, 4, 1, 4096);
        push_tag(258, 3, 4, bps_off);
        push_tag(259, 3, 1, 5); // LZW
        push_tag(262, 3, 1, 2); // RGB
        push_tag(273, 4, 1, strip_off);
        push_tag(277, 3, 1, 4);
        push_tag(279, 4, 1, 4);
        big_tiff.extend_from_slice(&0u32.to_le_bytes());
        big_tiff.extend_from_slice(&[16, 0, 16, 0, 16, 0, 16, 0]);
        big_tiff.extend_from_slice(&[0x80, 0x00, 0x80, 0x40]);
        assert!(prepare_typst_local_image(&big_tiff, Some("tiff")).is_err());

        // read_bounded_local_image verifies metadata before reading
        let dir = tempfile::tempdir().unwrap();
        assert!(read_bounded_local_image(dir.path()).is_err());
        let empty_p = dir.path().join("empty.png");
        std::fs::write(&empty_p, b"").unwrap();
        assert!(read_bounded_local_image(&empty_p).is_err());
        let ok_p = dir.path().join("ok.png");
        std::fs::write(&ok_p, VALID_1X1_PNG).unwrap();
        assert_eq!(read_bounded_local_image(&ok_p).unwrap(), VALID_1X1_PNG);
    }

    #[test]
    fn multibyte_utf8_in_data_uri_and_svg_checks_does_not_panic() {
        assert!(process_typst_data_uri("图表.png").is_err());
        assert!(process_typst_data_uri("属性").is_err());
        assert!(process_typst_data_uri("a图表").is_err());

        assert!(validate_svg_image_href("图表.png", false).is_err());
        assert!(validate_svg_image_href("属性", false).is_err());
        assert!(validate_svg_image_href("a图表", false).is_err());

        let svg_utf8_attr =
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect 属性="1" a属="2" width="5" height="5"/></svg>"#
                .as_bytes();
        assert!(prepare_typst_local_image(svg_utf8_attr, Some("svg")).is_ok());

        let svg_utf8_image_href =
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="图表.png"/></svg>"#
                .as_bytes();
        assert!(prepare_typst_local_image(svg_utf8_image_href, Some("svg")).is_err());
    }
}
