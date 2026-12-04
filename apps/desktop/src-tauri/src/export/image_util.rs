use std::io::{Cursor, Read};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::read::ZlibDecoder;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;

const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIMENSION: u32 = 32_768;
const MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;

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
            let (width, height, rgba) = decode_bmp_to_rgba(bytes)?;
            let png_bytes = encode_rgba_png(width, height, &rgba)?;
            Ok(PreparedTypstImage {
                ext: "png",
                transcoded_png: Some(png_bytes),
            })
        }
        DetectedFormat::Tiff => {
            let (width, height, rgba) = decode_tiff_to_rgba(bytes)?;
            let png_bytes = encode_rgba_png(width, height, &rgba)?;
            Ok(PreparedTypstImage {
                ext: "png",
                transcoded_png: Some(png_bytes),
            })
        }
    }
}

pub fn process_typst_data_uri(uri: &str) -> Result<String, String> {
    let rest = uri
        .get(5..)
        .filter(|_| uri.len() >= 5 && uri[..5].eq_ignore_ascii_case("data:"))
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
            validate_png(&bytes)?;
            Ok(format!("data:image/png;base64,{}", STANDARD.encode(&bytes)))
        }
        DetectedFormat::Jpeg => {
            validate_jpeg(&bytes)?;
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
            let (width, height, rgba) = decode_bmp_to_rgba(&bytes)?;
            let png_bytes = encode_rgba_png(width, height, &rgba)?;
            Ok(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(&png_bytes)
            ))
        }
        DetectedFormat::Tiff => {
            let (width, height, rgba) = decode_tiff_to_rgba(&bytes)?;
            let png_bytes = encode_rgba_png(width, height, &rgba)?;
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

fn validate_png(bytes: &[u8]) -> Result<(), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: MAX_RGBA_BYTES,
    });
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("invalid PNG header: {e}"))?;
    let info = reader.info();
    check_dimensions(info.width, info.height)?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG buffer size overflow".to_string())?;
    if buf_size > MAX_RGBA_BYTES {
        return Err("PNG decoded frame exceeds limit".to_string());
    }
    let mut buf = vec![0u8; buf_size];
    reader
        .next_frame(&mut buf)
        .map_err(|e| format!("corrupt PNG image data: {e}"))?;
    Ok(())
}

fn validate_jpeg(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err("invalid JPEG SOI".to_string());
    }
    let mut i = 2usize;
    let mut saw_sof = false;
    let mut saw_sos = false;

    while i < bytes.len() {
        if bytes[i] != 0xFF {
            return Err("corrupt JPEG marker alignment".to_string());
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            return Err("truncated JPEG marker".to_string());
        }
        let marker = bytes[i];
        i += 1;

        if marker == 0xD9 {
            return if saw_sof && saw_sos {
                Ok(())
            } else {
                Err("JPEG ended before SOF/SOS".to_string())
            };
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            return Err("truncated JPEG segment length".to_string());
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            return Err("invalid JPEG segment length".to_string());
        }
        let payload = &bytes[i + 2..i + seg_len];

        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            if payload.len() < 6 {
                return Err("truncated JPEG SOF segment".to_string());
            }
            let precision = payload[0];
            let height = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
            let width = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
            let components = usize::from(payload[5]);
            if !matches!(precision, 8 | 12 | 16)
                || !matches!(components, 1 | 3 | 4)
                || payload.len() != 6 + components * 3
            {
                return Err("invalid JPEG SOF parameters".to_string());
            }
            check_dimensions(width, height)?;
            saw_sof = true;
        }

        i += seg_len;

        if marker == 0xDA {
            saw_sos = true;
            // Scan entropy-coded stream until next marker (not 0x00 or RST0..RST7).
            while i < bytes.len() {
                if bytes[i] == 0xFF {
                    if i + 1 >= bytes.len() {
                        return Err("truncated JPEG entropy stream".to_string());
                    }
                    let next = bytes[i + 1];
                    if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
        }
    }

    Err("JPEG missing EOI marker".to_string())
}

fn validate_gif(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 14 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err("invalid GIF header".to_string());
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    check_dimensions(width, height)?;
    let packed = bytes[10];
    let mut i = 13usize;
    if (packed & 0x80) != 0 {
        let gct_size = 3usize * (1usize << (usize::from(packed & 0x07) + 1));
        i = i
            .checked_add(gct_size)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| "truncated GIF global color table".to_string())?;
    }

    let mut saw_frame = false;
    while i < bytes.len() {
        match bytes[i] {
            0x3B => {
                return if saw_frame {
                    Ok(())
                } else {
                    Err("GIF has no image frames".to_string())
                };
            }
            0x21 => {
                if i + 2 > bytes.len() {
                    return Err("truncated GIF extension".to_string());
                }
                i += 2;
                i = skip_gif_subblocks(bytes, i)?;
            }
            0x2C => {
                if i + 10 > bytes.len() {
                    return Err("truncated GIF image descriptor".to_string());
                }
                let img_w = u32::from(u16::from_le_bytes([bytes[i + 5], bytes[i + 6]]));
                let img_h = u32::from(u16::from_le_bytes([bytes[i + 7], bytes[i + 8]]));
                check_dimensions(img_w, img_h)?;
                let img_packed = bytes[i + 9];
                i += 10;
                if (img_packed & 0x80) != 0 {
                    let lct_size = 3usize * (1usize << (usize::from(img_packed & 0x07) + 1));
                    i = i
                        .checked_add(lct_size)
                        .filter(|&end| end <= bytes.len())
                        .ok_or_else(|| "truncated GIF local color table".to_string())?;
                }
                if i >= bytes.len() {
                    return Err("truncated GIF LZW minimum code size".to_string());
                }
                let min_code_size = bytes[i];
                if !(2..=8).contains(&min_code_size) {
                    return Err("invalid GIF LZW code size".to_string());
                }
                i += 1;
                i = skip_gif_subblocks(bytes, i)?;
                saw_frame = true;
            }
            _ => return Err("invalid GIF block introducer".to_string()),
        }
    }

    Err("GIF missing trailer".to_string())
}

fn skip_gif_subblocks(bytes: &[u8], mut i: usize) -> Result<usize, String> {
    loop {
        if i >= bytes.len() {
            return Err("truncated GIF sub-block".to_string());
        }
        let len = usize::from(bytes[i]);
        i += 1;
        if len == 0 {
            return Ok(i);
        }
        i = i
            .checked_add(len)
            .filter(|&end| end <= bytes.len())
            .ok_or_else(|| "GIF sub-block extends past EOF".to_string())?;
    }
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

    let mut i = 12usize;
    let mut saw_image = false;
    while i + 8 <= riff_end {
        let fourcc = &bytes[i..i + 4];
        let chunk_len =
            u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        let payload_start = i + 8;
        let payload_end = payload_start
            .checked_add(chunk_len)
            .filter(|&end| end <= riff_end)
            .ok_or_else(|| "truncated WebP chunk".to_string())?;
        let payload = &bytes[payload_start..payload_end];

        match fourcc {
            b"VP8 " => {
                if payload.len() < 10 || payload[3..6] != [0x9D, 0x01, 0x2A] {
                    return Err("invalid WebP VP8 keyframe".to_string());
                }
                let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
                let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
                check_dimensions(w, h)?;
                saw_image = true;
            }
            b"VP8L" => {
                if payload.len() < 5 || payload[0] != 0x2F {
                    return Err("invalid WebP VP8L header".to_string());
                }
                let b0 = u32::from(payload[1]);
                let b1 = u32::from(payload[2]);
                let b2 = u32::from(payload[3]);
                let b3 = u32::from(payload[4]);
                let w = (b0 | ((b1 & 0x3F) << 8)) + 1;
                let h = ((b1 >> 6) | (b2 << 2) | ((b3 & 0x0F) << 10)) + 1;
                check_dimensions(w, h)?;
                saw_image = true;
            }
            b"VP8X" => {
                if payload.len() != 10 {
                    return Err("invalid WebP VP8X chunk size".to_string());
                }
                let w = (u32::from(payload[4])
                    | (u32::from(payload[5]) << 8)
                    | (u32::from(payload[6]) << 16))
                    + 1;
                let h = (u32::from(payload[7])
                    | (u32::from(payload[8]) << 8)
                    | (u32::from(payload[9]) << 16))
                    + 1;
                check_dimensions(w, h)?;
            }
            _ => {}
        }

        let padded = chunk_len + (chunk_len & 1);
        i = payload_start
            .checked_add(padded)
            .ok_or_else(|| "WebP chunk offset overflow".to_string())?;
    }

    if saw_image {
        Ok(())
    } else {
        Err("WebP missing VP8/VP8L image chunk".to_string())
    }
}

fn validate_svg(bytes: &[u8]) -> Result<(), String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("SVG is not valid UTF-8: {e}"))?;
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("SVG is empty".to_string());
    }

    let mut reader = XmlReader::from_str(trimmed);
    reader.config_mut().check_end_names = true;

    let mut root_name: Option<String> = None;
    let mut depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name().as_ref().to_string();
                if depth == 0 {
                    if root_name.is_some() {
                        return Err("SVG has multiple root elements".to_string());
                    }
                    root_name = Some(name);
                }
                depth += 1;
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name().as_ref().to_string();
                if depth == 0 {
                    if root_name.is_some() {
                        return Err("SVG has multiple root elements".to_string());
                    }
                    root_name = Some(name);
                }
            }
            Ok(Event::End(_)) => {
                if depth == 0 {
                    return Err("unmatched closing XML tag in SVG".to_string());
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

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "PNG buffer size overflow".to_string())?;
    if rgba.len() != expected {
        return Err("RGBA buffer length mismatch".to_string());
    }
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("failed to write PNG header: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("failed to encode PNG data: {e}"))?;
    }
    Ok(out)
}

fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, String> {
    bytes
        .get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| "unexpected EOF reading u16".to_string())
}

fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, String> {
    bytes
        .get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "unexpected EOF reading u32".to_string())
}

fn read_i32_le(bytes: &[u8], off: usize) -> Result<i32, String> {
    bytes
        .get(off..off + 4)
        .map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| "unexpected EOF reading i32".to_string())
}

fn decode_bmp_to_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if bytes.len() < 26 || &bytes[0..2] != b"BM" {
        return Err("invalid BMP signature".to_string());
    }
    let pixel_offset = usize::try_from(read_u32_le(bytes, 10)?).unwrap_or(usize::MAX);
    if pixel_offset >= bytes.len() {
        return Err("invalid BMP pixel offset".to_string());
    }
    let dib_size = read_u32_le(bytes, 14)? as usize;
    if dib_size < 12 || 14usize.saturating_add(dib_size) > bytes.len() {
        return Err("invalid BMP DIB header".to_string());
    }

    let (width, raw_height, planes, bpp, compression, clr_used, palette_entry_size) =
        if dib_size == 12 {
            let w = i32::from(read_u16_le(bytes, 18)?);
            let h = i32::from(read_u16_le(bytes, 20)?);
            let p = read_u16_le(bytes, 22)?;
            let b = read_u16_le(bytes, 24)?;
            (w, h, p, b, 0u32, 0u32, 3usize)
        } else if dib_size >= 40 {
            let w = read_i32_le(bytes, 18)?;
            let h = read_i32_le(bytes, 22)?;
            let p = read_u16_le(bytes, 26)?;
            let b = read_u16_le(bytes, 28)?;
            let comp = read_u32_le(bytes, 30)?;
            let colors = read_u32_le(bytes, 46)?;
            (w, h, p, b, comp, colors, 4usize)
        } else {
            return Err(format!("unsupported BMP DIB header size: {dib_size}"));
        };

    if width <= 0 || raw_height == 0 || planes != 1 {
        return Err("invalid BMP dimensions or plane count".to_string());
    }
    let w_u32 = width as u32;
    let h_u32 = raw_height.unsigned_abs();
    check_dimensions(w_u32, h_u32)?;
    let w = w_u32 as usize;
    let h = h_u32 as usize;
    let top_down = raw_height < 0;

    let mut r_mask = 0x00FF_0000u32;
    let mut g_mask = 0x0000_FF00u32;
    let mut b_mask = 0x0000_00FFu32;
    let mut a_mask = 0u32;

    let mut palette_offset = 14usize + dib_size;
    if compression == 3 {
        if !matches!(bpp, 16 | 32) {
            return Err("BMP BI_BITFIELDS requires 16 or 32 bpp".to_string());
        }
        let masks_off = if dib_size >= 52 { 54 } else { 14 + dib_size };
        if masks_off + 12 > bytes.len() {
            return Err("truncated BMP bitfield masks".to_string());
        }
        r_mask = read_u32_le(bytes, masks_off)?;
        g_mask = read_u32_le(bytes, masks_off + 4)?;
        b_mask = read_u32_le(bytes, masks_off + 8)?;
        if dib_size >= 56 && masks_off + 16 <= bytes.len() {
            a_mask = read_u32_le(bytes, masks_off + 12)?;
        }
        if dib_size == 40 {
            palette_offset = palette_offset.saturating_add(12);
        }
    } else if compression == 0 && bpp == 16 {
        r_mask = 0x7C00;
        g_mask = 0x03E0;
        b_mask = 0x001F;
    } else if compression == 0 && bpp == 32 && dib_size >= 56 {
        let maybe_a = read_u32_le(bytes, 66).unwrap_or(0);
        if maybe_a != 0 {
            a_mask = maybe_a;
        }
    }

    let palette: Vec<[u8; 4]> = if bpp <= 8 {
        let max_entries = 1usize << bpp;
        let count = if clr_used == 0 {
            max_entries
        } else {
            (clr_used as usize).min(max_entries)
        };
        let end = palette_offset
            .checked_add(count * palette_entry_size)
            .filter(|&e| e <= pixel_offset && e <= bytes.len())
            .ok_or_else(|| "truncated BMP color palette".to_string())?;
        let mut pal = Vec::with_capacity(count);
        for chunk in bytes[palette_offset..end].chunks_exact(palette_entry_size) {
            pal.push([chunk[2], chunk[1], chunk[0], 255]);
        }
        pal
    } else {
        Vec::new()
    };

    let mut rgba = vec![0u8; w * h * 4];
    let pixel_data = &bytes[pixel_offset..];

    match compression {
        0 | 3 => {
            if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
                return Err(format!("unsupported BMP bit depth: {bpp}"));
            }
            if compression == 3 && !matches!(bpp, 16 | 32) {
                return Err("BMP BI_BITFIELDS invalid bpp".to_string());
            }
            let row_bits = w
                .checked_mul(usize::from(bpp))
                .ok_or_else(|| "BMP row stride overflow".to_string())?;
            let row_stride = row_bits.div_ceil(32) * 4;
            let needed = row_stride
                .checked_mul(h)
                .ok_or_else(|| "BMP pixel data size overflow".to_string())?;
            if pixel_data.len() < needed {
                return Err("truncated BMP pixel data".to_string());
            }

            let mut any_nonzero_alpha = false;
            for src_y in 0..h {
                let dst_y = if top_down { src_y } else { h - 1 - src_y };
                let row = &pixel_data[src_y * row_stride..(src_y + 1) * row_stride];
                let dst_row = &mut rgba[dst_y * w * 4..(dst_y + 1) * w * 4];

                match bpp {
                    1 => {
                        for x in 0..w {
                            let idx = usize::from((row[x / 8] >> (7 - (x % 8))) & 1);
                            let c = palette.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&c);
                        }
                    }
                    4 => {
                        for x in 0..w {
                            let byte = row[x / 2];
                            let idx = usize::from(if x % 2 == 0 { byte >> 4 } else { byte & 0x0F });
                            let c = palette.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&c);
                        }
                    }
                    8 => {
                        for x in 0..w {
                            let idx = usize::from(row[x]);
                            let c = palette.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&c);
                        }
                    }
                    16 => {
                        for x in 0..w {
                            let v = u32::from(u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]));
                            let r = extract_mask_channel(v, r_mask);
                            let g = extract_mask_channel(v, g_mask);
                            let b = extract_mask_channel(v, b_mask);
                            let a = if a_mask != 0 {
                                extract_mask_channel(v, a_mask)
                            } else {
                                255
                            };
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                        }
                    }
                    24 => {
                        for x in 0..w {
                            let base = x * 3;
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&[
                                row[base + 2],
                                row[base + 1],
                                row[base],
                                255,
                            ]);
                        }
                    }
                    32 => {
                        for x in 0..w {
                            let base = x * 4;
                            let v = u32::from_le_bytes([
                                row[base],
                                row[base + 1],
                                row[base + 2],
                                row[base + 3],
                            ]);
                            let r = extract_mask_channel(v, r_mask);
                            let g = extract_mask_channel(v, g_mask);
                            let b = extract_mask_channel(v, b_mask);
                            let a = if compression == 3 {
                                if a_mask != 0 {
                                    extract_mask_channel(v, a_mask)
                                } else {
                                    255
                                }
                            } else {
                                let raw_a = row[base + 3];
                                if raw_a != 0 {
                                    any_nonzero_alpha = true;
                                }
                                raw_a
                            };
                            dst_row[x * 4..x * 4 + 4].copy_from_slice(&[r, g, b, a]);
                        }
                    }
                    _ => unreachable!(),
                }
            }
            if bpp == 32 && compression == 0 && !any_nonzero_alpha {
                for px in rgba.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
        1 if bpp == 8 => decode_bmp_rle8(pixel_data, w, h, top_down, &palette, &mut rgba)?,
        2 if bpp == 4 => decode_bmp_rle4(pixel_data, w, h, top_down, &palette, &mut rgba)?,
        other => return Err(format!("unsupported BMP compression mode: {other}")),
    }

    Ok((w_u32, h_u32, rgba))
}

fn decode_bmp_rle8(
    data: &[u8],
    w: usize,
    h: usize,
    top_down: bool,
    palette: &[[u8; 4]],
    rgba: &mut [u8],
) -> Result<(), String> {
    let mut i = 0usize;
    let mut x = 0usize;
    let mut y = 0usize;
    while i + 1 < data.len() {
        let count = usize::from(data[i]);
        let val = data[i + 1];
        i += 2;
        if count > 0 {
            let c = palette.get(usize::from(val)).copied().unwrap_or([0, 0, 0, 255]);
            for _ in 0..count {
                if x < w && y < h {
                    let dst_y = if top_down { y } else { h - 1 - y };
                    let off = (dst_y * w + x) * 4;
                    rgba[off..off + 4].copy_from_slice(&c);
                }
                x += 1;
            }
        } else {
            match val {
                0 => {
                    x = 0;
                    y += 1;
                }
                1 => return Ok(()),
                2 => {
                    if i + 1 >= data.len() {
                        return Err("truncated BMP RLE8 delta".to_string());
                    }
                    x += usize::from(data[i]);
                    y += usize::from(data[i + 1]);
                    i += 2;
                }
                abs_len => {
                    let n = usize::from(abs_len);
                    if i + n > data.len() {
                        return Err("truncated BMP RLE8 literal run".to_string());
                    }
                    for &idx in &data[i..i + n] {
                        if x < w && y < h {
                            let dst_y = if top_down { y } else { h - 1 - y };
                            let off = (dst_y * w + x) * 4;
                            let c = palette.get(usize::from(idx)).copied().unwrap_or([0, 0, 0, 255]);
                            rgba[off..off + 4].copy_from_slice(&c);
                        }
                        x += 1;
                    }
                    i += n + (n & 1);
                }
            }
        }
    }
    Ok(())
}

fn decode_bmp_rle4(
    data: &[u8],
    w: usize,
    h: usize,
    top_down: bool,
    palette: &[[u8; 4]],
    rgba: &mut [u8],
) -> Result<(), String> {
    let mut i = 0usize;
    let mut x = 0usize;
    let mut y = 0usize;
    while i + 1 < data.len() {
        let count = usize::from(data[i]);
        let val = data[i + 1];
        i += 2;
        if count > 0 {
            let c_hi = palette.get(usize::from(val >> 4)).copied().unwrap_or([0, 0, 0, 255]);
            let c_lo = palette.get(usize::from(val & 0x0F)).copied().unwrap_or([0, 0, 0, 255]);
            for k in 0..count {
                if x < w && y < h {
                    let dst_y = if top_down { y } else { h - 1 - y };
                    let off = (dst_y * w + x) * 4;
                    rgba[off..off + 4].copy_from_slice(if k % 2 == 0 { &c_hi } else { &c_lo });
                }
                x += 1;
            }
        } else {
            match val {
                0 => {
                    x = 0;
                    y += 1;
                }
                1 => return Ok(()),
                2 => {
                    if i + 1 >= data.len() {
                        return Err("truncated BMP RLE4 delta".to_string());
                    }
                    x += usize::from(data[i]);
                    y += usize::from(data[i + 1]);
                    i += 2;
                }
                abs_len => {
                    let n = usize::from(abs_len);
                    let byte_len = n.div_ceil(2);
                    if i + byte_len > data.len() {
                        return Err("truncated BMP RLE4 literal run".to_string());
                    }
                    for k in 0..n {
                        let byte = data[i + k / 2];
                        let idx = usize::from(if k % 2 == 0 { byte >> 4 } else { byte & 0x0F });
                        if x < w && y < h {
                            let dst_y = if top_down { y } else { h - 1 - y };
                            let off = (dst_y * w + x) * 4;
                            let c = palette.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                            rgba[off..off + 4].copy_from_slice(&c);
                        }
                        x += 1;
                    }
                    i += byte_len + (byte_len & 1);
                }
            }
        }
    }
    Ok(())
}

fn extract_mask_channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max_val = mask >> shift;
    if max_val == 0 {
        return 0;
    }
    let raw = (value & mask) >> shift;
    ((u64::from(raw) * 255 + u64::from(max_val) / 2) / u64::from(max_val)) as u8
}

fn decode_tiff_to_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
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
    if ifd_off + 2 > bytes.len() {
        return Err("invalid TIFF IFD offset".to_string());
    }
    let entry_count = usize::from(r16(ifd_off)?);
    let entries_end = ifd_off
        .checked_add(2 + entry_count * 12)
        .filter(|&e| e <= bytes.len())
        .ok_or_else(|| "truncated TIFF IFD entries".to_string())?;

    struct IfdTag {
        ty: u16,
        count: usize,
        raw: [u8; 4],
    }

    let mut tags: std::collections::HashMap<u16, IfdTag> = std::collections::HashMap::new();
    for idx in 0..entry_count {
        let off = ifd_off + 2 + idx * 12;
        if off + 12 > entries_end {
            break;
        }
        let tag_id = r16(off)?;
        let ty = r16(off + 2)?;
        let count = usize::try_from(r32(off + 4)?).unwrap_or(usize::MAX);
        let raw = [bytes[off + 8], bytes[off + 9], bytes[off + 10], bytes[off + 11]];
        tags.insert(tag_id, IfdTag { ty, count, raw });
    }

    let read_tag_ints = |tag_id: u16| -> Result<Option<Vec<u32>>, String> {
        let Some(tag) = tags.get(&tag_id) else {
            return Ok(None);
        };
        let elem_size = match tag.ty {
            1 => 1usize, // BYTE
            3 => 2usize, // SHORT
            4 => 4usize, // LONG
            _ => return Err(format!("unsupported TIFF tag {tag_id} type {}", tag.ty)),
        };
        let total = tag
            .count
            .checked_mul(elem_size)
            .ok_or_else(|| "TIFF tag count overflow".to_string())?;
        let data: &[u8] = if total <= 4 {
            &tag.raw[..total]
        } else {
            let val_off = if le {
                u32::from_le_bytes(tag.raw)
            } else {
                u32::from_be_bytes(tag.raw)
            } as usize;
            let end = val_off
                .checked_add(total)
                .filter(|&e| e <= bytes.len())
                .ok_or_else(|| format!("TIFF tag {tag_id} out of bounds"))?;
            &bytes[val_off..end]
        };
        let mut out = Vec::with_capacity(tag.count);
        for chunk in data.chunks_exact(elem_size) {
            let v = match elem_size {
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
                _ => unreachable!(),
            };
            out.push(v);
        }
        Ok(Some(out))
    };

    let width = read_tag_ints(256)?
        .and_then(|v| v.first().copied())
        .ok_or_else(|| "TIFF missing ImageWidth".to_string())?;
    let height = read_tag_ints(257)?
        .and_then(|v| v.first().copied())
        .ok_or_else(|| "TIFF missing ImageLength".to_string())?;
    check_dimensions(width, height)?;
    let w = width as usize;
    let h = height as usize;

    let bits_per_sample = read_tag_ints(258)?.unwrap_or_else(|| vec![1]);
    let compression = read_tag_ints(259)?
        .and_then(|v| v.first().copied())
        .unwrap_or(1);
    let photometric = read_tag_ints(262)?
        .and_then(|v| v.first().copied())
        .ok_or_else(|| "TIFF missing PhotometricInterpretation".to_string())?;
    let samples_per_pixel = read_tag_ints(277)?
        .and_then(|v| v.first().copied())
        .unwrap_or(1) as usize;
    let rows_per_strip = read_tag_ints(278)?
        .and_then(|v| v.first().copied())
        .unwrap_or(height)
        .max(1) as usize;
    let planar_config = read_tag_ints(284)?
        .and_then(|v| v.first().copied())
        .unwrap_or(1);
    let predictor = read_tag_ints(317)?
        .and_then(|v| v.first().copied())
        .unwrap_or(1);

    let bps = *bits_per_sample
        .first()
        .ok_or_else(|| "TIFF empty BitsPerSample".to_string())?;
    if !matches!(bps, 1 | 4 | 8 | 16) || bits_per_sample.iter().any(|&b| b != bps) {
        return Err(format!("unsupported TIFF BitsPerSample: {bits_per_sample:?}"));
    }
    if !matches!(samples_per_pixel, 1..=4) {
        return Err(format!("unsupported TIFF SamplesPerPixel: {samples_per_pixel}"));
    }
    if planar_config != 1 && planar_config != 2 {
        return Err(format!("unsupported TIFF PlanarConfiguration: {planar_config}"));
    }
    if predictor != 1 && predictor != 2 {
        return Err(format!("unsupported TIFF Predictor: {predictor}"));
    }

    let strip_offsets = read_tag_ints(273)?
        .ok_or_else(|| "TIFF missing StripOffsets (tiled TIFF unsupported)".to_string())?;
    let strip_byte_counts = read_tag_ints(279)?;

    let color_map = if photometric == 3 {
        let map = read_tag_ints(320)?.ok_or_else(|| "TIFF palette image missing ColorMap".to_string())?;
        let n = 1usize << bps;
        if map.len() < 3 * n {
            return Err("TIFF ColorMap too short".to_string());
        }
        Some((map, n))
    } else {
        None
    };

    let planes_count = if planar_config == 2 { samples_per_pixel } else { 1 };
    let strips_per_plane = h.div_ceil(rows_per_strip);
    let expected_strips = strips_per_plane * planes_count;
    if strip_offsets.len() < expected_strips {
        return Err("TIFF strip count does not match image dimensions".to_string());
    }

    let samples_in_chunk = if planar_config == 2 { 1 } else { samples_per_pixel };
    let row_bytes = (w * samples_in_chunk * (bps as usize)).div_ceil(8);
    let mut raw_image = vec![0u8; h * planes_count * row_bytes];

    for plane in 0..planes_count {
        for strip_idx in 0..strips_per_plane {
            let flat_idx = plane * strips_per_plane + strip_idx;
            let off = strip_offsets[flat_idx] as usize;
            let rows_in_this_strip = (h - strip_idx * rows_per_strip).min(rows_per_strip);
            let expected_len = rows_in_this_strip * row_bytes;
            let end = if let Some(ref counts) = strip_byte_counts {
                let cnt = counts
                    .get(flat_idx)
                    .copied()
                    .ok_or_else(|| "TIFF StripByteCounts length mismatch".to_string())?
                    as usize;
                off.checked_add(cnt)
            } else {
                off.checked_add(expected_len)
            }
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| "TIFF strip extends past EOF".to_string())?;

            let compressed = &bytes[off..end];
            let mut decompressed = match compression {
                1 => {
                    if compressed.len() < expected_len {
                        return Err("truncated uncompressed TIFF strip".to_string());
                    }
                    compressed[..expected_len].to_vec()
                }
                5 => decode_tiff_lzw(compressed, expected_len)?,
                8 | 32946 => {
                    let mut dec = ZlibDecoder::new(compressed);
                    let mut buf = Vec::with_capacity(expected_len);
                    dec.read_to_end(&mut buf)
                        .map_err(|e| format!("TIFF deflate decode failed: {e}"))?;
                    buf
                }
                32773 => decode_packbits(compressed, expected_len)?,
                other => return Err(format!("unsupported TIFF compression: {other}")),
            };
            if decompressed.len() < expected_len {
                return Err("decompressed TIFF strip shorter than expected".to_string());
            }
            decompressed.truncate(expected_len);

            if predictor == 2 {
                if bps == 8 {
                    for row in decompressed.chunks_exact_mut(row_bytes) {
                        for i in samples_in_chunk..row.len() {
                            row[i] = row[i].wrapping_add(row[i - samples_in_chunk]);
                        }
                    }
                } else if bps == 16 {
                    let stride = samples_in_chunk * 2;
                    for row in decompressed.chunks_exact_mut(row_bytes) {
                        for i in (stride..row.len()).step_by(2) {
                            let prev = if le {
                                u16::from_le_bytes([row[i - stride], row[i - stride + 1]])
                            } else {
                                u16::from_be_bytes([row[i - stride], row[i - stride + 1]])
                            };
                            let cur = if le {
                                u16::from_le_bytes([row[i], row[i + 1]])
                            } else {
                                u16::from_be_bytes([row[i], row[i + 1]])
                            };
                            let sum = cur.wrapping_add(prev);
                            let b = if le { sum.to_le_bytes() } else { sum.to_be_bytes() };
                            row[i] = b[0];
                            row[i + 1] = b[1];
                        }
                    }
                }
            }

            let plane_base = plane * h * row_bytes;
            let row_start = strip_idx * rows_per_strip;
            raw_image[plane_base + row_start * row_bytes
                ..plane_base + (row_start + rows_in_this_strip) * row_bytes]
                .copy_from_slice(&decompressed);
        }
    }

    let mut rgba = vec![255u8; w * h * 4];
    let read_sample_u8 = |buf: &[u8], bit_offset: usize| -> u8 {
        match bps {
            1 => ((buf[bit_offset / 8] >> (7 - (bit_offset % 8))) & 1) * 255,
            4 => {
                let nib = (buf[bit_offset / 8] >> (4 - 4 * ((bit_offset / 4) % 2))) & 0x0F;
                nib * 17
            }
            8 => buf[bit_offset / 8],
            16 => {
                let off = bit_offset / 8;
                let v = if le {
                    u16::from_le_bytes([buf[off], buf[off + 1]])
                } else {
                    u16::from_be_bytes([buf[off], buf[off + 1]])
                };
                (v >> 8) as u8
            }
            _ => 0,
        }
    };
    let read_sample_index = |buf: &[u8], bit_offset: usize| -> usize {
        match bps {
            1 => usize::from((buf[bit_offset / 8] >> (7 - (bit_offset % 8))) & 1),
            4 => usize::from((buf[bit_offset / 8] >> (4 - 4 * ((bit_offset / 4) % 2))) & 0x0F),
            8 => usize::from(buf[bit_offset / 8]),
            16 => {
                let off = bit_offset / 8;
                usize::from(if le {
                    u16::from_le_bytes([buf[off], buf[off + 1]])
                } else {
                    u16::from_be_bytes([buf[off], buf[off + 1]])
                })
            }
            _ => 0,
        }
    };

    for y in 0..h {
        for x in 0..w {
            let dst = (y * w + x) * 4;
            let sample_at = |s: usize| -> u8 {
                if planar_config == 2 {
                    let plane_buf = &raw_image[s * h * row_bytes + y * row_bytes..];
                    read_sample_u8(plane_buf, x * (bps as usize))
                } else {
                    let row_buf = &raw_image[y * row_bytes..];
                    read_sample_u8(row_buf, (x * samples_per_pixel + s) * (bps as usize))
                }
            };

            match photometric {
                0 | 1 => {
                    let mut g = sample_at(0);
                    if photometric == 0 {
                        g = 255 - g;
                    }
                    let a = if samples_per_pixel >= 2 { sample_at(1) } else { 255 };
                    rgba[dst..dst + 4].copy_from_slice(&[g, g, g, a]);
                }
                2 => {
                    if samples_per_pixel < 3 {
                        return Err("TIFF RGB image requires >= 3 samples per pixel".to_string());
                    }
                    let r = sample_at(0);
                    let g = sample_at(1);
                    let b = sample_at(2);
                    let a = if samples_per_pixel >= 4 { sample_at(3) } else { 255 };
                    rgba[dst..dst + 4].copy_from_slice(&[r, g, b, a]);
                }
                3 => {
                    let (map, n) = color_map
                        .as_ref()
                        .ok_or_else(|| "missing ColorMap".to_string())?;
                    let idx = if planar_config == 2 {
                        let plane_buf = &raw_image[y * row_bytes..];
                        read_sample_index(plane_buf, x * (bps as usize))
                    } else {
                        let row_buf = &raw_image[y * row_bytes..];
                        read_sample_index(row_buf, x * samples_per_pixel * (bps as usize))
                    };
                    if idx >= *n {
                        return Err("TIFF palette index out of range".to_string());
                    }
                    let r = (map[idx] >> 8) as u8;
                    let g = (map[idx + n] >> 8) as u8;
                    let b = (map[idx + 2 * n] >> 8) as u8;
                    rgba[dst..dst + 4].copy_from_slice(&[r, g, b, 255]);
                }
                other => return Err(format!("unsupported TIFF PhotometricInterpretation: {other}")),
            }
        }
    }

    Ok((width, height, rgba))
}

fn decode_packbits(src: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0usize;
    while i < src.len() && out.len() < expected_len {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let count = usize::from(n as u8) + 1;
            if i + count > src.len() {
                return Err("truncated PackBits literal run".to_string());
            }
            out.extend_from_slice(&src[i..i + count]);
            i += count;
        } else if n != -128 {
            let count = usize::from((-n) as u8) + 1;
            if i >= src.len() {
                return Err("truncated PackBits repeat byte".to_string());
            }
            out.extend(std::iter::repeat_n(src[i], count));
            i += 1;
        }
    }
    Ok(out)
}

fn decode_tiff_lzw(src: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    const CLEAR: u16 = 256;
    const EOI: u16 = 257;

    let mut bit_pos = 0usize;
    let total_bits = src.len() * 8;
    let read_bits = |pos: &mut usize, width: usize| -> Option<u16> {
        if *pos + width > total_bits {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..width {
            let byte = src[*pos / 8];
            let bit = (byte >> (7 - (*pos % 8))) & 1;
            val = (val << 1) | u32::from(bit);
            *pos += 1;
        }
        Some(val as u16)
    };

    let mut table: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
    table.resize(258, Vec::new());
    let mut code_bits = 9usize;
    let mut old_code: Option<u16> = None;
    let mut out = Vec::with_capacity(expected_len);

    while out.len() < expected_len {
        let Some(code) = read_bits(&mut bit_pos, code_bits) else {
            break;
        };
        if code == EOI {
            break;
        }
        if code == CLEAR {
            table.truncate(258);
            code_bits = 9;
            old_code = None;
            continue;
        }
        let entry: Vec<u8> = if usize::from(code) < table.len() && !table[usize::from(code)].is_empty() {
            table[usize::from(code)].clone()
        } else if usize::from(code) == table.len() {
            let prev = old_code.ok_or_else(|| "invalid TIFF LZW initial code".to_string())?;
            let mut v = table[usize::from(prev)].clone();
            let first = *v.first().ok_or_else(|| "empty TIFF LZW entry".to_string())?;
            v.push(first);
            v
        } else {
            return Err("corrupt TIFF LZW code".to_string());
        };

        out.extend_from_slice(&entry);

        if let Some(prev) = old_code
            && table.len() < 4096
        {
            let mut next_entry = table[usize::from(prev)].clone();
            next_entry.push(entry[0]);
            table.push(next_entry);
            match table.len() {
                511 => code_bits = 10,
                1023 => code_bits = 11,
                2047 => code_bits = 12,
                _ => {}
            }
        }
        old_code = Some(code);
    }

    Ok(out)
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
        assert!(prepare_typst_local_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", Some("svg")).is_ok());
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
        assert!(process_typst_data_uri("data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%2F%3E").is_ok());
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
}
