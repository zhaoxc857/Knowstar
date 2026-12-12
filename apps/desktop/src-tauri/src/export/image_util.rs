use std::io::{Cursor, Read};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::read::ZlibDecoder;
use quick_xml::Reader as XmlReader;
use quick_xml::events::Event;

pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIMENSION: u32 = 32_768;
const MAX_RGBA_BYTES: usize = 256 * 1024 * 1024;
const MAX_TIFF_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
const MAX_PREALLOC_STRIP_BYTES: usize = 64 * 1024;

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
    let mut sof: Option<JpegSof> = None;
    let mut has_dqt = false;
    let mut dc_tables: [Option<JpegHuffTable>; 4] = [None, None, None, None];
    let mut ac_tables: [Option<JpegHuffTable>; 4] = [None, None, None, None];
    let mut restart_interval: u16 = 0;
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
            return if sof.is_some() && saw_sos {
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

        match marker {
            0xDB => {
                parse_jpeg_dqt(payload)?;
                has_dqt = true;
            }
            0xC4 => {
                parse_jpeg_dht(payload, &mut dc_tables, &mut ac_tables)?;
            }
            0xDD => {
                if payload.len() != 2 {
                    return Err("invalid JPEG DRI length".to_string());
                }
                restart_interval = u16::from_be_bytes([payload[0], payload[1]]);
            }
            0xC0..=0xC2 => {
                if sof.is_some() {
                    return Err("duplicate JPEG SOF marker".to_string());
                }
                sof = Some(parse_jpeg_sof(marker, payload)?);
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err(format!("unsupported JPEG SOF marker 0x{marker:02X}"));
            }
            0xDA => {
                let sof_info = sof
                    .as_ref()
                    .ok_or_else(|| "JPEG SOS before SOF".to_string())?;
                let scan_components = parse_jpeg_sos(payload, sof_info)?;
                let ecs_start = i + seg_len;
                let ecs_end = validate_jpeg_scan(
                    bytes,
                    ecs_start,
                    sof_info,
                    &scan_components,
                    has_dqt,
                    &dc_tables,
                    &ac_tables,
                    restart_interval,
                )?;
                saw_sos = true;
                i = ecs_end;
                continue;
            }
            _ => {}
        }

        i += seg_len;
    }

    Err("JPEG missing EOI marker".to_string())
}

#[derive(Clone)]
struct JpegComponentSpec {
    id: u8,
    h_samp: u8,
    v_samp: u8,
}

struct JpegSof {
    marker: u8,
    precision: u8,
    width: u32,
    height: u32,
    max_h: u8,
    max_v: u8,
    components: Vec<JpegComponentSpec>,
}

struct JpegSosComp {
    comp_idx: usize,
    dc_id: usize,
    ac_id: usize,
}

struct JpegSosHeader {
    comps: Vec<JpegSosComp>,
    ss: u8,
    se: u8,
    ah: u8,
    al: u8,
}

#[derive(Clone)]
struct JpegHuffTable {
    mincode: [i32; 17],
    maxcode: [i32; 17],
    valptr: [usize; 17],
    huffval: Vec<u8>,
}

impl JpegHuffTable {
    fn from_bits_and_vals(bits: &[u8; 16], huffval: Vec<u8>) -> Result<Self, String> {
        let mut space: i32 = 1;
        for &count in bits {
            space = space
                .checked_mul(2)
                .ok_or_else(|| "JPEG Huffman overflow".to_string())?;
            space -= i32::from(count);
            if space < 0 {
                return Err("JPEG Huffman table violates Kraft inequality".to_string());
            }
        }
        let mut mincode = [0i32; 17];
        let mut maxcode = [-1i32; 17];
        let mut valptr = [0usize; 17];
        let mut code: i32 = 0;
        let mut idx = 0usize;
        for len in 1..=16 {
            let count = usize::from(bits[len - 1]);
            if count > 0 {
                valptr[len] = idx;
                mincode[len] = code;
                idx += count;
                code += count as i32;
                maxcode[len] = code - 1;
            } else {
                maxcode[len] = -1;
            }
            code <<= 1;
        }
        Ok(Self {
            mincode,
            maxcode,
            valptr,
            huffval,
        })
    }

    fn decode(&self, reader: &mut JpegBitReader<'_>) -> Result<u8, String> {
        let mut code: i32 = 0;
        for len in 1..=16 {
            let bit = reader.read_bit()?;
            code = (code << 1) | i32::from(bit);
            if self.maxcode[len] >= 0 && code <= self.maxcode[len] {
                let offset = self.valptr[len] + (code - self.mincode[len]) as usize;
                return self
                    .huffval
                    .get(offset)
                    .copied()
                    .ok_or_else(|| "JPEG Huffman symbol index out of range".to_string());
            }
        }
        Err("invalid JPEG Huffman code".to_string())
    }
}

struct JpegBitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bits_left: u8,
}

impl<'a> JpegBitReader<'a> {
    fn new(bytes: &'a [u8], start: usize) -> Self {
        Self {
            bytes,
            pos: start,
            bit_buf: 0,
            bits_left: 0,
        }
    }

    fn fill_byte(&mut self) -> Result<(), String> {
        if self.pos >= self.bytes.len() {
            return Err("truncated JPEG entropy stream".to_string());
        }
        let b = self.bytes[self.pos];
        if b == 0xFF {
            if self.pos + 1 >= self.bytes.len() {
                return Err("truncated JPEG marker in entropy stream".to_string());
            }
            let next = self.bytes[self.pos + 1];
            if next == 0x00 {
                self.pos += 2;
            } else {
                return Err("unexpected marker in JPEG entropy stream".to_string());
            }
        } else {
            self.pos += 1;
        }
        self.bit_buf = (self.bit_buf << 8) | u32::from(b);
        self.bits_left += 8;
        Ok(())
    }

    fn read_bit(&mut self) -> Result<u8, String> {
        if self.bits_left == 0 {
            self.fill_byte()?;
        }
        self.bits_left -= 1;
        Ok(((self.bit_buf >> self.bits_left) & 1) as u8)
    }

    fn skip_bits(&mut self, mut n: u8) -> Result<(), String> {
        while n > 0 {
            if self.bits_left == 0 {
                self.fill_byte()?;
            }
            let take = n.min(self.bits_left);
            self.bits_left -= take;
            n -= take;
        }
        Ok(())
    }

    fn reset_at_restart(&mut self, expected_rst: u8) -> Result<(), String> {
        self.bits_left = 0;
        self.bit_buf = 0;
        // Skip optional 0xFF padding before restart marker
        while self.pos < self.bytes.len()
            && self.bytes[self.pos] == 0xFF
            && self.bytes.get(self.pos + 1) == Some(&0xFF)
        {
            self.pos += 1;
        }
        if self.pos + 1 >= self.bytes.len() || self.bytes[self.pos] != 0xFF {
            return Err("missing JPEG restart marker".to_string());
        }
        let marker = self.bytes[self.pos + 1];
        if marker != expected_rst {
            return Err("unexpected JPEG restart marker sequence".to_string());
        }
        self.pos += 2;
        Ok(())
    }
}

fn parse_jpeg_dqt(payload: &[u8]) -> Result<(), String> {
    let mut off = 0usize;
    if payload.is_empty() {
        return Err("empty JPEG DQT segment".to_string());
    }
    while off < payload.len() {
        let info = payload[off];
        off += 1;
        let pq = info >> 4;
        let tq = info & 0x0F;
        if pq > 1 || tq > 3 {
            return Err("invalid JPEG DQT precision or table id".to_string());
        }
        let table_bytes = if pq == 0 { 64 } else { 128 };
        if off + table_bytes > payload.len() {
            return Err("truncated JPEG DQT table".to_string());
        }
        off += table_bytes;
    }
    Ok(())
}

fn parse_jpeg_dht(
    payload: &[u8],
    dc_tables: &mut [Option<JpegHuffTable>; 4],
    ac_tables: &mut [Option<JpegHuffTable>; 4],
) -> Result<(), String> {
    let mut off = 0usize;
    if payload.is_empty() {
        return Err("empty JPEG DHT segment".to_string());
    }
    while off < payload.len() {
        if off + 17 > payload.len() {
            return Err("truncated JPEG DHT header".to_string());
        }
        let tc_th = payload[off];
        off += 1;
        let tc = tc_th >> 4;
        let th = usize::from(tc_th & 0x0F);
        if tc > 1 || th > 3 {
            return Err("invalid JPEG DHT class or id".to_string());
        }
        let mut bits = [0u8; 16];
        bits.copy_from_slice(&payload[off..off + 16]);
        off += 16;
        let total_syms: usize = bits.iter().map(|&b| usize::from(b)).sum();
        if total_syms > 256 || off + total_syms > payload.len() {
            return Err("invalid or truncated JPEG DHT symbol table".to_string());
        }
        let huffval = payload[off..off + total_syms].to_vec();
        off += total_syms;
        let table = JpegHuffTable::from_bits_and_vals(&bits, huffval)?;
        if tc == 0 {
            dc_tables[th] = Some(table);
        } else {
            ac_tables[th] = Some(table);
        }
    }
    Ok(())
}

fn parse_jpeg_sof(marker: u8, payload: &[u8]) -> Result<JpegSof, String> {
    if payload.len() < 6 {
        return Err("truncated JPEG SOF segment".to_string());
    }
    let precision = payload[0];
    let height = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
    let width = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
    let comp_count = usize::from(payload[5]);
    let precision_ok = match marker {
        0xC0 => precision == 8,
        0xC1 | 0xC2 => matches!(precision, 8 | 12),
        _ => false,
    };
    if !precision_ok
        || !matches!(comp_count, 1 | 3 | 4)
        || payload.len() != 6 + comp_count * 3
    {
        return Err("invalid JPEG SOF parameters".to_string());
    }
    check_dimensions(width, height)?;
    let mut components = Vec::with_capacity(comp_count);
    let mut max_h = 1u8;
    let mut max_v = 1u8;
    for c in 0..comp_count {
        let base = 6 + c * 3;
        let id = payload[base];
        let hv = payload[base + 1];
        let tq = payload[base + 2];
        let h_samp = hv >> 4;
        let v_samp = hv & 0x0F;
        if !(1..=4).contains(&h_samp) || !(1..=4).contains(&v_samp) || tq > 3 {
            return Err("invalid JPEG SOF component sampling or quantizer".to_string());
        }
        if components.iter().any(|prev: &JpegComponentSpec| prev.id == id) {
            return Err("duplicate JPEG component id".to_string());
        }
        max_h = max_h.max(h_samp);
        max_v = max_v.max(v_samp);
        components.push(JpegComponentSpec { id, h_samp, v_samp });
    }
    Ok(JpegSof {
        marker,
        precision,
        width,
        height,
        max_h,
        max_v,
        components,
    })
}

fn parse_jpeg_sos(payload: &[u8], sof: &JpegSof) -> Result<JpegSosHeader, String> {
    if payload.is_empty() {
        return Err("empty JPEG SOS segment".to_string());
    }
    let ns = usize::from(payload[0]);
    if !(1..=4).contains(&ns)
        || ns > sof.components.len()
        || payload.len() != 1 + ns * 2 + 3
    {
        return Err("invalid JPEG SOS component count or length".to_string());
    }
    let mut comps = Vec::with_capacity(ns);
    for k in 0..ns {
        let cs = payload[1 + k * 2];
        let td_ta = payload[1 + k * 2 + 1];
        let dc_id = usize::from(td_ta >> 4);
        let ac_id = usize::from(td_ta & 0x0F);
        if dc_id > 3 || ac_id > 3 {
            return Err("invalid JPEG SOS Huffman table selector".to_string());
        }
        let comp_idx = sof
            .components
            .iter()
            .position(|c| c.id == cs)
            .ok_or_else(|| "JPEG SOS references unknown component".to_string())?;
        comps.push(JpegSosComp {
            comp_idx,
            dc_id,
            ac_id,
        });
    }
    let tail = &payload[1 + ns * 2..];
    let ss = tail[0];
    let se = tail[1];
    let ah = tail[2] >> 4;
    let al = tail[2] & 0x0F;
    if ss > se || se > 63 || ah > 13 || al > 13 {
        return Err("invalid JPEG SOS spectral selection".to_string());
    }
    if sof.marker == 0xC2 {
        if ss == 0 && se != 0 {
            return Err("invalid progressive JPEG SOS mixing DC and AC".to_string());
        }
        if ss > 0 && comps.len() != 1 {
            return Err("invalid progressive JPEG interleaved AC scan".to_string());
        }
        if ah != 0 && ah != al + 1 {
            return Err("invalid progressive JPEG successive approximation".to_string());
        }
    }
    Ok(JpegSosHeader {
        comps,
        ss,
        se,
        ah,
        al,
    })
}

#[allow(clippy::too_many_arguments)]
fn validate_jpeg_scan(
    bytes: &[u8],
    ecs_start: usize,
    sof: &JpegSof,
    sos: &JpegSosHeader,
    has_dqt: bool,
    dc_tables: &[Option<JpegHuffTable>; 4],
    ac_tables: &[Option<JpegHuffTable>; 4],
    restart_interval: u16,
) -> Result<usize, String> {
    let is_huffman_dct = matches!(sof.marker, 0xC0..=0xC2);
    if is_huffman_dct {
        if !has_dqt {
            return Err("JPEG DCT scan missing DQT table".to_string());
        }
        for c in &sos.comps {
            if sos.ss == 0 && sos.ah == 0 && dc_tables[c.dc_id].is_none() {
                return Err("JPEG scan missing DC Huffman table".to_string());
            }
            if sos.se > 0 && ac_tables[c.ac_id].is_none() {
                return Err("JPEG scan missing AC Huffman table".to_string());
            }
        }
    }

    if matches!(sof.marker, 0xC0 | 0xC1) {
        if sos.ss != 0 || sos.se != 63 || sos.ah != 0 || sos.al != 0 {
            return Err("invalid sequential JPEG SOS spectral range".to_string());
        }
        let max_dc_cat = if sof.precision <= 8 { 11 } else { 15 };
        let max_ac_size = if sof.precision <= 8 { 10 } else { 14 };
        let total_mcus = if sos.comps.len() == 1 {
            let spec = &sof.components[sos.comps[0].comp_idx];
            let cw = (sof.width * u32::from(spec.h_samp)).div_ceil(u32::from(sof.max_h));
            let ch = (sof.height * u32::from(spec.v_samp)).div_ceil(u32::from(sof.max_v));
            (cw.div_ceil(8) as usize).saturating_mul(ch.div_ceil(8) as usize)
        } else {
            let mcu_w = 8 * u32::from(sof.max_h);
            let mcu_h = 8 * u32::from(sof.max_v);
            (sof.width.div_ceil(mcu_w) as usize).saturating_mul(sof.height.div_ceil(mcu_h) as usize)
        };

        let mut reader = JpegBitReader::new(bytes, ecs_start);
        let rst_int = usize::from(restart_interval);
        let mut rst_seq = 0u8;

        for mcu_idx in 0..total_mcus {
            if rst_int > 0 && mcu_idx > 0 && mcu_idx % rst_int == 0 {
                reader.reset_at_restart(0xD0 + (rst_seq & 7))?;
                rst_seq = rst_seq.wrapping_add(1);
            }
            for sc in &sos.comps {
                let dc_tbl = dc_tables[sc.dc_id]
                    .as_ref()
                    .ok_or_else(|| "missing JPEG DC Huffman table".to_string())?;
                let ac_tbl = ac_tables[sc.ac_id]
                    .as_ref()
                    .ok_or_else(|| "missing JPEG AC Huffman table".to_string())?;
                let blocks = if sos.comps.len() == 1 {
                    1usize
                } else {
                    let spec = &sof.components[sc.comp_idx];
                    usize::from(spec.h_samp) * usize::from(spec.v_samp)
                };
                for _ in 0..blocks {
                    let dc_cat = dc_tbl.decode(&mut reader)?;
                    if dc_cat > max_dc_cat {
                        return Err("invalid JPEG DC Huffman category".to_string());
                    }
                    reader.skip_bits(dc_cat)?;

                    let mut k = 1usize;
                    while k < 64 {
                        let rs = ac_tbl.decode(&mut reader)?;
                        if rs == 0x00 {
                            break;
                        }
                        if rs == 0xF0 {
                            k += 16;
                            if k > 64 {
                                return Err("JPEG AC ZRL exceeds 64 coefficients".to_string());
                            }
                            continue;
                        }
                        let run = usize::from(rs >> 4);
                        let size = rs & 0x0F;
                        if size == 0 || size > max_ac_size {
                            return Err("invalid JPEG AC Huffman symbol".to_string());
                        }
                        k += run + 1;
                        if k > 64 {
                            return Err("JPEG AC coefficient overflow".to_string());
                        }
                        reader.skip_bits(size)?;
                    }
                }
            }
        }

        let mut i = reader.pos;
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
                return Ok(i);
            }
            i += 1;
        }
        return Err("JPEG missing EOI after scan".to_string());
    }

    // Progressive / other SOF: scan byte-stuffed entropy stream to next marker
    let mut i = ecs_start;
    if i >= bytes.len() {
        return Err("empty JPEG entropy stream".to_string());
    }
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
            if i == ecs_start {
                return Err("empty JPEG scan payload".to_string());
            }
            return Ok(i);
        }
        i += 1;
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
                let expected_pixels = (img_w as usize)
                    .checked_mul(img_h as usize)
                    .ok_or_else(|| "GIF pixel count overflow".to_string())?;
                i = validate_gif_lzw_subblocks(bytes, i, min_code_size, expected_pixels)?;
                saw_frame = true;
            }
            _ => return Err("invalid GIF block introducer".to_string()),
        }
    }

    Err("GIF missing trailer".to_string())
}

fn validate_gif_lzw_subblocks(
    bytes: &[u8],
    start: usize,
    min_code_size: u8,
    expected_pixels: usize,
) -> Result<usize, String> {
    let mut i = start;
    let mut sub_len = 0usize;
    let mut sub_pos = 0usize;

    let mut bit_buf: u32 = 0;
    let mut bit_count: u8 = 0;

    let read_code = |width: u8,
                     pos: &mut usize,
                     sub_len: &mut usize,
                     sub_pos: &mut usize,
                     bit_buf: &mut u32,
                     bit_count: &mut u8|
     -> Result<Option<u16>, String> {
        while *bit_count < width {
            if *sub_pos >= *sub_len {
                if *pos >= bytes.len() {
                    return Err("truncated GIF sub-block".to_string());
                }
                let len = usize::from(bytes[*pos]);
                *pos += 1;
                if len == 0 {
                    return Ok(None);
                }
                if *pos + len > bytes.len() {
                    return Err("GIF sub-block extends past EOF".to_string());
                }
                *sub_len = len;
                *sub_pos = 0;
            }
            let b = bytes[*pos + *sub_pos];
            *sub_pos += 1;
            if *sub_pos == *sub_len {
                *pos += *sub_len;
                *sub_len = 0;
                *sub_pos = 0;
            }
            *bit_buf |= u32::from(b) << *bit_count;
            *bit_count += 8;
        }
        let mask = (1u32 << width) - 1;
        let code = (*bit_buf & mask) as u16;
        *bit_buf >>= width;
        *bit_count -= width;
        Ok(Some(code))
    };

    let clear_code = 1u16 << min_code_size;
    let eoi_code = clear_code + 1;
    let mut code_size = min_code_size + 1;
    let mut next_code = eoi_code + 1;
    let mut old_code: Option<u16> = None;
    let mut code_len = [1usize; 4096];
    let mut decoded_pixels = 0usize;
    let mut saw_eoi = false;

    while let Some(code) = read_code(
        code_size,
        &mut i,
        &mut sub_len,
        &mut sub_pos,
        &mut bit_buf,
        &mut bit_count,
    )? {
        if code == clear_code {
            code_size = min_code_size + 1;
            next_code = eoi_code + 1;
            old_code = None;
            continue;
        }
        if code == eoi_code {
            saw_eoi = true;
            break;
        }
        let entry_len = if code < next_code {
            if code < clear_code {
                1usize
            } else {
                code_len[usize::from(code)]
            }
        } else if code == next_code {
            let prev = old_code.ok_or_else(|| "invalid initial GIF LZW code".to_string())?;
            let prev_len = if prev < clear_code {
                1usize
            } else {
                code_len[usize::from(prev)]
            };
            prev_len + 1
        } else {
            return Err("corrupt GIF LZW code".to_string());
        };

        decoded_pixels = decoded_pixels.saturating_add(entry_len);
        if let Some(prev) = old_code
            && next_code < 4096
        {
            let prev_len = if prev < clear_code {
                1usize
            } else {
                code_len[usize::from(prev)]
            };
            code_len[usize::from(next_code)] = prev_len + 1;
            next_code += 1;
            if next_code == (1u16 << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        old_code = Some(code);
        if decoded_pixels >= expected_pixels {
            break;
        }
    }

    if decoded_pixels < expected_pixels && !saw_eoi {
        return Err("truncated GIF LZW stream".to_string());
    }
    if decoded_pixels < expected_pixels {
        return Err("GIF LZW stream decoded fewer pixels than frame dimensions".to_string());
    }

    // Advance past any remaining bytes in the current sub-block and trailing sub-blocks to block terminator
    if sub_len > 0 {
        i += sub_len;
    }
    skip_gif_subblocks(bytes, i)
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
    let mut is_animated = false;
    let mut saw_anim = false;
    let mut canvas_dims: Option<(u32, u32)> = None;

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
                validate_vp8_frame(payload, None)?;
                saw_image = true;
            }
            b"VP8L" => {
                validate_vp8l_frame(payload, None)?;
                saw_image = true;
            }
            b"ALPH" => {
                validate_webp_alph(payload, canvas_dims)?;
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
                canvas_dims = Some((w, h));
                is_animated = (payload[0] & 0x02) != 0;
            }
            b"ANIM" => {
                if payload.len() != 6 {
                    return Err("invalid WebP ANIM chunk size".to_string());
                }
                saw_anim = true;
            }
            b"ANMF" => {
                if payload.len() < 16 {
                    return Err("invalid WebP ANMF chunk size".to_string());
                }
                let fw = (u32::from(payload[6])
                    | (u32::from(payload[7]) << 8)
                    | (u32::from(payload[8]) << 16))
                    + 1;
                let fh = (u32::from(payload[9])
                    | (u32::from(payload[10]) << 8)
                    | (u32::from(payload[11]) << 16))
                    + 1;
                check_dimensions(fw, fh)?;
                let frame_data = &payload[16..];
                let mut j = 0usize;
                let mut frame_saw_image = false;
                while j + 8 <= frame_data.len() {
                    let sub_fourcc = &frame_data[j..j + 4];
                    let sub_len = u32::from_le_bytes([
                        frame_data[j + 4],
                        frame_data[j + 5],
                        frame_data[j + 6],
                        frame_data[j + 7],
                    ]) as usize;
                    let sub_start = j + 8;
                    let sub_end = sub_start
                        .checked_add(sub_len)
                        .filter(|&end| end <= frame_data.len())
                        .ok_or_else(|| "truncated WebP ANMF sub-chunk".to_string())?;
                    let sub_payload = &frame_data[sub_start..sub_end];
                    match sub_fourcc {
                        b"VP8 " => {
                            validate_vp8_frame(sub_payload, Some((fw, fh)))?;
                            frame_saw_image = true;
                        }
                        b"VP8L" => {
                            validate_vp8l_frame(sub_payload, Some((fw, fh)))?;
                            frame_saw_image = true;
                        }
                        b"ALPH" => {
                            validate_webp_alph(sub_payload, Some((fw, fh)))?;
                        }
                        _ => {}
                    }
                    let sub_padded = sub_len + (sub_len & 1);
                    j = sub_start
                        .checked_add(sub_padded)
                        .ok_or_else(|| "WebP ANMF sub-chunk offset overflow".to_string())?;
                }
                if !frame_saw_image {
                    return Err("WebP ANMF frame missing VP8/VP8L chunk".to_string());
                }
                saw_image = true;
            }
            _ => {}
        }

        let padded = chunk_len + (chunk_len & 1);
        i = payload_start
            .checked_add(padded)
            .ok_or_else(|| "WebP chunk offset overflow".to_string())?;
    }

    if is_animated && !saw_anim {
        return Err("animated WebP VP8X missing ANIM chunk".to_string());
    }
    if saw_image {
        Ok(())
    } else {
        Err("WebP missing VP8/VP8L image chunk".to_string())
    }
}

struct Vp8BoolDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    range: u32,
    value: u32,
    bit_count: i32,
    eof_bytes: u8,
}

impl<'a> Vp8BoolDecoder<'a> {
    fn new(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 2 {
            return Err("truncated VP8 boolean partition".to_string());
        }
        let value = (u32::from(data[0]) << 8) | u32::from(data[1]);
        Ok(Self {
            data,
            pos: 2,
            range: 255,
            value,
            bit_count: 0,
            eof_bytes: 0,
        })
    }

    fn read_bool(&mut self, prob: u8) -> Result<u8, String> {
        let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
        let bigsplit = split << 8;
        let bit = if self.value >= bigsplit {
            self.range -= split;
            self.value -= bigsplit;
            1u8
        } else {
            self.range = split;
            0u8
        };
        while self.range < 128 {
            self.range <<= 1;
            self.value <<= 1;
            self.bit_count += 1;
            if self.bit_count == 8 {
                if self.pos < self.data.len() {
                    self.value |= u32::from(self.data[self.pos]);
                    self.pos += 1;
                } else if self.eof_bytes < 2 {
                    // RFC 6386 §7.3 lookahead buffer can be zero-filled up to 2 bytes at partition EOF
                    self.eof_bytes += 1;
                } else {
                    return Err("truncated VP8 frame header".to_string());
                }
                self.bit_count = 0;
            }
        }
        Ok(bit)
    }

    fn read_literal(&mut self, n: u8) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | u32::from(self.read_bool(128)?);
        }
        Ok(v)
    }
}

const VP8_COEFF_BANDS: [usize; 16] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7];

const VP8_KF_YMODE_TREE: [i8; 8] = [-4, 2, 4, 6, 0, -1, -2, -3];
const VP8_KF_YMODE_PROBS: [u8; 4] = [145, 156, 163, 128];

const VP8_KF_UV_MODE_TREE: [i8; 6] = [0, 2, -1, 4, -2, -3];
const VP8_KF_UV_MODE_PROBS: [u8; 3] = [142, 114, 183];

const VP8_BMODE_TREE: [i8; 18] = [
    0, 2, -1, 4, -2, 6, 8, 12, -3, 10, -5, -6, -4, 14, -7, 16, -8, -9,
];

#[rustfmt::skip]
const VP8_KF_BMODE_PROBS: [[[u8; 9]; 10]; 10] = [
    [
        [231, 120, 48, 89, 115, 113, 120, 152, 112],
        [152, 179, 64, 126, 170, 118, 46, 70, 95],
        [175, 69, 143, 80, 85, 82, 72, 155, 103],
        [56, 58, 10, 171, 218, 189, 17, 13, 152],
        [144, 71, 10, 38, 171, 213, 144, 34, 26],
        [114, 26, 17, 163, 44, 195, 21, 10, 173],
        [121, 24, 80, 195, 26, 62, 44, 64, 85],
        [170, 46, 55, 19, 136, 160, 33, 206, 71],
        [63, 20, 8, 114, 114, 208, 12, 9, 226],
        [81, 40, 11, 96, 182, 84, 29, 16, 36],
    ],
    [
        [134, 183, 89, 137, 98, 101, 106, 165, 148],
        [72, 187, 100, 130, 157, 111, 32, 75, 80],
        [66, 102, 167, 99, 74, 62, 40, 234, 128],
        [41, 53, 9, 178, 241, 141, 26, 8, 107],
        [104, 79, 12, 27, 217, 255, 87, 17, 7],
        [74, 43, 26, 146, 73, 166, 49, 23, 157],
        [65, 38, 105, 160, 51, 52, 31, 115, 128],
        [87, 68, 71, 44, 114, 51, 15, 186, 23],
        [47, 41, 14, 110, 182, 183, 21, 17, 194],
        [66, 45, 25, 102, 197, 189, 23, 18, 22],
    ],
    [
        [88, 88, 147, 150, 42, 46, 45, 196, 205],
        [43, 97, 183, 117, 85, 38, 35, 179, 61],
        [39, 53, 200, 87, 26, 21, 43, 232, 171],
        [56, 34, 51, 104, 114, 102, 29, 93, 77],
        [107, 54, 32, 26, 51, 1, 81, 43, 31],
        [39, 28, 85, 171, 58, 165, 90, 98, 64],
        [34, 22, 116, 206, 23, 34, 43, 166, 73],
        [68, 25, 106, 22, 64, 171, 36, 225, 114],
        [34, 19, 21, 102, 132, 188, 16, 76, 124],
        [62, 18, 78, 95, 85, 57, 50, 48, 51],
    ],
    [
        [193, 101, 35, 159, 215, 111, 89, 46, 111],
        [60, 148, 31, 172, 219, 228, 21, 18, 111],
        [112, 113, 77, 85, 179, 255, 38, 120, 114],
        [40, 42, 1, 196, 245, 209, 10, 25, 109],
        [100, 80, 8, 43, 154, 1, 51, 26, 71],
        [88, 43, 29, 140, 166, 213, 37, 43, 154],
        [61, 63, 30, 155, 67, 45, 68, 1, 209],
        [142, 78, 78, 16, 255, 128, 34, 197, 171],
        [41, 40, 5, 102, 211, 183, 4, 1, 221],
        [51, 50, 17, 168, 209, 192, 23, 25, 82],
    ],
    [
        [125, 98, 42, 88, 104, 85, 117, 175, 82],
        [95, 84, 53, 89, 128, 100, 113, 101, 45],
        [75, 79, 123, 47, 51, 128, 81, 171, 1],
        [57, 17, 5, 71, 102, 57, 53, 41, 49],
        [115, 21, 2, 10, 102, 255, 166, 23, 6],
        [38, 33, 13, 121, 57, 73, 26, 1, 85],
        [41, 10, 67, 138, 77, 110, 90, 47, 114],
        [101, 29, 16, 10, 85, 128, 101, 196, 26],
        [57, 18, 10, 102, 102, 213, 34, 20, 43],
        [117, 20, 15, 36, 163, 128, 68, 1, 26],
    ],
    [
        [138, 31, 36, 171, 27, 166, 38, 44, 229],
        [67, 87, 58, 169, 82, 115, 26, 59, 179],
        [63, 59, 90, 180, 59, 166, 93, 73, 154],
        [40, 40, 21, 116, 143, 209, 34, 39, 175],
        [57, 46, 22, 24, 128, 1, 54, 17, 37],
        [47, 15, 16, 183, 34, 223, 49, 45, 183],
        [46, 17, 33, 183, 6, 98, 15, 32, 183],
        [65, 32, 73, 115, 28, 128, 23, 128, 205],
        [40, 3, 9, 115, 51, 192, 18, 6, 223],
        [87, 37, 9, 115, 59, 77, 64, 21, 47],
    ],
    [
        [104, 55, 44, 218, 9, 54, 53, 130, 226],
        [64, 90, 70, 205, 40, 41, 23, 26, 57],
        [54, 57, 112, 184, 5, 41, 38, 166, 213],
        [30, 34, 26, 133, 152, 116, 10, 32, 134],
        [75, 32, 12, 51, 192, 255, 160, 43, 51],
        [39, 19, 53, 221, 26, 114, 32, 73, 255],
        [31, 9, 65, 234, 2, 15, 1, 118, 73],
        [88, 31, 35, 67, 102, 85, 55, 186, 85],
        [56, 21, 23, 111, 59, 205, 45, 37, 192],
        [55, 38, 70, 124, 73, 102, 1, 34, 98],
    ],
    [
        [102, 61, 71, 37, 34, 53, 31, 243, 192],
        [69, 60, 71, 38, 73, 119, 28, 222, 37],
        [68, 45, 128, 34, 1, 47, 11, 245, 171],
        [62, 17, 19, 70, 146, 85, 55, 62, 70],
        [75, 15, 9, 9, 64, 255, 184, 119, 16],
        [37, 43, 37, 154, 100, 163, 85, 160, 1],
        [63, 9, 92, 136, 28, 64, 32, 201, 85],
        [86, 6, 28, 5, 64, 255, 25, 248, 1],
        [56, 8, 17, 132, 137, 255, 55, 116, 128],
        [58, 15, 20, 82, 135, 57, 26, 121, 40],
    ],
    [
        [164, 50, 31, 137, 154, 133, 25, 35, 218],
        [51, 103, 44, 131, 131, 123, 31, 6, 158],
        [86, 40, 64, 135, 148, 224, 45, 183, 128],
        [22, 26, 17, 131, 240, 154, 14, 1, 209],
        [83, 12, 13, 54, 192, 255, 68, 47, 28],
        [45, 16, 21, 91, 64, 222, 7, 1, 197],
        [56, 21, 39, 155, 60, 138, 23, 102, 213],
        [85, 26, 85, 85, 128, 128, 32, 146, 171],
        [18, 11, 7, 63, 144, 171, 4, 4, 246],
        [35, 27, 10, 146, 174, 171, 12, 26, 128],
    ],
    [
        [190, 80, 35, 99, 180, 80, 126, 54, 45],
        [85, 126, 47, 87, 176, 51, 41, 20, 32],
        [101, 75, 128, 139, 118, 146, 116, 128, 85],
        [56, 41, 15, 176, 236, 85, 37, 9, 62],
        [146, 36, 19, 30, 171, 255, 97, 27, 20],
        [71, 30, 17, 119, 118, 255, 17, 18, 138],
        [101, 38, 60, 138, 55, 70, 43, 26, 142],
        [138, 45, 61, 62, 219, 1, 81, 188, 64],
        [32, 41, 20, 117, 151, 142, 20, 21, 163],
        [112, 19, 12, 61, 195, 128, 48, 4, 24],
    ],
];

#[rustfmt::skip]
const VP8_COEFF_UPDATE_PROBS: [[[[u8; 11]; 3]; 8]; 4] = [
    [
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[176,246,255,255,255,255,255,255,255,255,255],[223,241,252,255,255,255,255,255,255,255,255],[249,253,253,255,255,255,255,255,255,255,255]],
        [[255,244,252,255,255,255,255,255,255,255,255],[234,254,254,255,255,255,255,255,255,255,255],[253,255,255,255,255,255,255,255,255,255,255]],
        [[255,246,254,255,255,255,255,255,255,255,255],[239,253,254,255,255,255,255,255,255,255,255],[254,255,254,255,255,255,255,255,255,255,255]],
        [[255,248,254,255,255,255,255,255,255,255,255],[251,255,254,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,253,254,255,255,255,255,255,255,255,255],[251,254,254,255,255,255,255,255,255,255,255],[254,255,254,255,255,255,255,255,255,255,255]],
        [[255,254,253,255,254,255,255,255,255,255,255],[250,255,254,255,254,255,255,255,255,255,255],[254,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
    ],
    [
        [[217,255,255,255,255,255,255,255,255,255,255],[225,252,241,253,255,255,254,255,255,255,255],[234,250,241,250,253,255,253,254,255,255,255]],
        [[255,254,255,255,255,255,255,255,255,255,255],[223,254,254,255,255,255,255,255,255,255,255],[238,253,254,254,255,255,255,255,255,255,255]],
        [[255,248,254,255,255,255,255,255,255,255,255],[249,254,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,253,255,255,255,255,255,255,255,255,255],[247,254,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,253,254,255,255,255,255,255,255,255,255],[252,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,254,254,255,255,255,255,255,255,255,255],[253,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,254,253,255,255,255,255,255,255,255,255],[250,255,255,255,255,255,255,255,255,255,255],[254,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
    ],
    [
        [[186,251,250,255,255,255,255,255,255,255,255],[234,251,244,254,255,255,255,255,255,255,255],[251,251,243,253,254,255,254,255,255,255,255]],
        [[255,253,254,255,255,255,255,255,255,255,255],[236,253,254,255,255,255,255,255,255,255,255],[251,253,253,254,254,255,255,255,255,255,255]],
        [[255,254,254,255,255,255,255,255,255,255,255],[254,254,254,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,254,255,255,255,255,255,255,255,255,255],[254,254,255,255,255,255,255,255,255,255,255],[254,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[254,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
    ],
    [
        [[248,255,255,255,255,255,255,255,255,255,255],[250,254,252,254,255,255,255,255,255,255,255],[248,254,249,253,255,255,255,255,255,255,255]],
        [[255,253,253,255,255,255,255,255,255,255,255],[246,253,253,255,255,255,255,255,255,255,255],[252,254,251,254,254,255,255,255,255,255,255]],
        [[255,254,252,255,255,255,255,255,255,255,255],[248,254,253,255,255,255,255,255,255,255,255],[253,255,254,254,255,255,255,255,255,255,255]],
        [[255,251,254,255,255,255,255,255,255,255,255],[245,251,254,255,255,255,255,255,255,255,255],[253,253,254,255,255,255,255,255,255,255,255]],
        [[255,251,253,255,255,255,255,255,255,255,255],[252,253,254,255,255,255,255,255,255,255,255],[255,254,255,255,255,255,255,255,255,255,255]],
        [[255,252,255,255,255,255,255,255,255,255,255],[249,255,254,255,255,255,255,255,255,255,255],[255,255,254,255,255,255,255,255,255,255,255]],
        [[255,255,253,255,255,255,255,255,255,255,255],[250,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
        [[255,255,255,255,255,255,255,255,255,255,255],[254,255,255,255,255,255,255,255,255,255,255],[255,255,255,255,255,255,255,255,255,255,255]],
    ],
];

#[rustfmt::skip]
const VP8_DEFAULT_COEFF_PROBS: [[[[u8; 11]; 3]; 8]; 4] = [
    [
        [[128,128,128,128,128,128,128,128,128,128,128],[128,128,128,128,128,128,128,128,128,128,128],[128,128,128,128,128,128,128,128,128,128,128]],
        [[253,136,254,255,228,219,128,128,128,128,128],[189,129,242,255,227,213,255,219,128,128,128],[106,126,227,252,214,209,255,255,128,128,128]],
        [[1,98,248,255,236,226,255,255,128,128,128],[181,133,238,254,221,234,255,154,128,128,128],[78,134,202,247,198,180,255,219,128,128,128]],
        [[1,185,249,255,243,255,128,128,128,128,128],[184,150,247,255,236,224,128,128,128,128,128],[77,110,216,255,236,230,128,128,128,128,128]],
        [[1,101,251,255,241,255,128,128,128,128,128],[170,139,241,252,236,209,255,255,128,128,128],[37,116,196,243,228,255,255,255,128,128,128]],
        [[1,204,254,255,245,255,128,128,128,128,128],[207,160,250,255,238,128,128,128,128,128,128],[102,103,231,255,211,171,128,128,128,128,128]],
        [[1,152,252,255,240,255,128,128,128,128,128],[177,135,243,255,234,225,128,128,128,128,128],[80,129,211,255,194,224,128,128,128,128,128]],
        [[1,1,255,128,128,128,128,128,128,128,128],[246,1,255,128,128,128,128,128,128,128,128],[255,128,128,128,128,128,128,128,128,128,128]],
    ],
    [
        [[198,35,237,223,193,187,162,160,145,155,62],[131,45,198,221,172,176,220,157,252,221,1],[68,47,146,208,149,167,221,162,255,223,128]],
        [[1,149,241,255,221,224,255,255,128,128,128],[184,141,234,253,222,220,255,199,128,128,128],[81,99,181,242,176,190,249,202,255,255,128]],
        [[1,129,232,253,214,197,242,196,255,255,128],[99,121,210,250,201,198,255,202,128,128,128],[23,91,163,242,170,187,247,210,255,255,128]],
        [[1,200,246,255,234,255,128,128,128,128,128],[109,178,241,255,231,245,255,255,128,128,128],[44,130,201,253,205,192,255,255,128,128,128]],
        [[1,132,239,251,219,209,255,165,128,128,128],[94,136,225,251,218,190,255,255,128,128,128],[22,100,174,245,186,161,255,199,128,128,128]],
        [[1,182,249,255,232,235,128,128,128,128,128],[124,143,241,255,227,234,128,128,128,128,128],[35,77,181,251,193,211,255,205,128,128,128]],
        [[1,157,247,255,236,231,255,255,128,128,128],[121,141,235,255,225,227,255,255,128,128,128],[45,99,188,251,195,217,255,224,128,128,128]],
        [[1,1,251,255,213,255,128,128,128,128,128],[203,1,248,255,255,128,128,128,128,128,128],[137,1,177,255,224,255,128,128,128,128,128]],
    ],
    [
        [[253,9,248,251,207,208,255,192,128,128,128],[175,13,224,243,193,185,249,198,255,255,128],[73,17,171,221,161,179,236,167,255,234,128]],
        [[1,95,247,253,212,183,255,255,128,128,128],[239,90,244,250,211,209,255,255,128,128,128],[155,77,195,248,188,195,255,255,128,128,128]],
        [[1,24,239,251,218,219,255,205,128,128,128],[201,51,219,255,196,186,128,128,128,128,128],[69,46,190,239,201,218,255,228,128,128,128]],
        [[1,191,251,255,255,128,128,128,128,128,128],[223,165,249,255,213,255,128,128,128,128,128],[141,124,248,255,255,128,128,128,128,128,128]],
        [[1,16,248,255,255,128,128,128,128,128,128],[190,36,230,255,236,255,128,128,128,128,128],[149,1,255,128,128,128,128,128,128,128,128]],
        [[1,226,255,128,128,128,128,128,128,128,128],[247,192,255,128,128,128,128,128,128,128,128],[240,128,255,128,128,128,128,128,128,128,128]],
        [[1,134,252,255,255,128,128,128,128,128,128],[213,62,250,255,255,128,128,128,128,128,128],[55,93,255,128,128,128,128,128,128,128,128]],
        [[128,128,128,128,128,128,128,128,128,128,128],[128,128,128,128,128,128,128,128,128,128,128],[128,128,128,128,128,128,128,128,128,128,128]],
    ],
    [
        [[202,24,213,235,186,191,220,160,240,175,255],[126,38,182,232,169,184,228,174,255,187,128],[61,46,138,219,151,178,240,170,255,216,128]],
        [[1,112,230,250,199,191,247,159,255,255,128],[166,109,228,252,211,215,255,174,128,128,128],[39,77,162,232,172,180,245,178,255,255,128]],
        [[1,52,220,246,198,199,249,220,255,255,128],[124,74,191,243,183,193,250,221,255,255,128],[24,71,130,219,154,170,243,182,255,255,128]],
        [[1,182,225,249,219,240,255,224,128,128,128],[149,150,226,252,216,205,255,171,128,128,128],[28,108,170,242,183,194,254,223,255,255,128]],
        [[1,81,230,252,204,203,255,192,128,128,128],[123,102,209,247,188,196,255,233,128,128,128],[20,95,153,243,164,173,255,203,128,128,128]],
        [[1,222,248,255,216,213,128,128,128,128,128],[168,175,246,252,235,205,255,255,128,128,128],[47,116,215,255,211,212,255,255,128,128,128]],
        [[1,121,236,253,212,214,255,255,128,128,128],[141,84,213,252,201,202,255,219,128,128,128],[42,80,160,240,162,185,255,205,128,128,128]],
        [[1,1,255,128,128,128,128,128,128,128,128],[244,1,255,128,128,128,128,128,128,128,128],[238,1,255,128,128,128,128,128,128,128,128]],
    ],
];

fn read_vp8_tree(dec: &mut Vp8BoolDecoder<'_>, tree: &[i8], probs: &[u8]) -> Result<u8, String> {
    let mut node = 0usize;
    loop {
        let bit = dec.read_bool(probs[node >> 1])? as usize;
        let next = tree[node + bit];
        if next <= 0 {
            return Ok((-next) as u8);
        }
        node = next as usize;
    }
}

fn decode_vp8_block_tokens(
    dec: &mut Vp8BoolDecoder<'_>,
    coeff_probs: &[[[[u8; 11]; 3]; 8]; 4],
    plane: usize,
    start_coeff: usize,
    init_ctx: usize,
) -> Result<u8, String> {
    const CAT1_PROBS: [u8; 1] = [159];
    const CAT2_PROBS: [u8; 2] = [165, 145];
    const CAT3_PROBS: [u8; 3] = [173, 148, 140];
    const CAT4_PROBS: [u8; 4] = [176, 155, 140, 135];
    const CAT5_PROBS: [u8; 5] = [180, 157, 141, 134, 130];
    const CAT6_PROBS: [u8; 11] = [254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129];

    let mut c = start_coeff;
    let mut ctx = init_ctx;
    let mut prev_zero = false;
    let mut has_nz = 0u8;

    while c < 16 {
        let probs = &coeff_probs[plane][VP8_COEFF_BANDS[c]][ctx];
        if !prev_zero && dec.read_bool(probs[0])? == 0 {
            break;
        }
        if dec.read_bool(probs[1])? == 0 {
            prev_zero = true;
            ctx = 0;
            c += 1;
            continue;
        }
        prev_zero = false;
        has_nz = 1;
        if dec.read_bool(probs[2])? == 0 {
            ctx = 1;
        } else {
            ctx = 2;
            if dec.read_bool(probs[3])? == 0 {
                if dec.read_bool(probs[4])? != 0 {
                    let _ = dec.read_bool(probs[5])?;
                }
            } else if dec.read_bool(probs[6])? == 0 {
                if dec.read_bool(probs[7])? == 0 {
                    for &p in &CAT1_PROBS {
                        let _ = dec.read_bool(p)?;
                    }
                } else {
                    for &p in &CAT2_PROBS {
                        let _ = dec.read_bool(p)?;
                    }
                }
            } else if dec.read_bool(probs[8])? == 0 {
                if dec.read_bool(probs[9])? == 0 {
                    for &p in &CAT3_PROBS {
                        let _ = dec.read_bool(p)?;
                    }
                } else {
                    for &p in &CAT4_PROBS {
                        let _ = dec.read_bool(p)?;
                    }
                }
            } else if dec.read_bool(probs[10])? == 0 {
                for &p in &CAT5_PROBS {
                    let _ = dec.read_bool(p)?;
                }
            } else {
                for &p in &CAT6_PROBS {
                    let _ = dec.read_bool(p)?;
                }
            }
        }
        let _sign = dec.read_bool(128)?;
        c += 1;
    }

    Ok(has_nz)
}

fn validate_vp8_frame(payload: &[u8], expected_dims: Option<(u32, u32)>) -> Result<(), String> {
    if payload.len() < 10 || payload[3..6] != [0x9D, 0x01, 0x2A] {
        return Err("invalid WebP VP8 keyframe".to_string());
    }
    let frame_tag = u32::from_le_bytes([payload[0], payload[1], payload[2], 0]);
    if (frame_tag & 1) != 0 {
        return Err("WebP VP8 frame is not a keyframe".to_string());
    }
    let version = (frame_tag >> 1) & 0x07;
    if version > 3 {
        return Err("unsupported WebP VP8 profile version".to_string());
    }
    let first_part_len = (frame_tag >> 5) as usize;
    let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
    let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
    check_dimensions(w, h)?;
    if let Some((ew, eh)) = expected_dims
        && (w != ew || h != eh)
    {
        return Err("WebP VP8 frame dimensions do not match ANMF".to_string());
    }
    let part0_end = 10usize
        .checked_add(first_part_len)
        .filter(|&end| first_part_len > 0 && end < payload.len())
        .ok_or_else(|| "truncated WebP VP8 first partition".to_string())?;

    let mut dec = Vp8BoolDecoder::new(&payload[10..part0_end])?;
    let color_space = dec.read_literal(1)?;
    if color_space != 0 {
        return Err("unsupported WebP VP8 color space".to_string());
    }
    let _clamping = dec.read_literal(1)?;
    let segmentation_enabled = dec.read_literal(1)? == 1;
    let mut update_mb_seg_map = false;
    let mut seg_tree_probs = [255u8; 3];
    if segmentation_enabled {
        update_mb_seg_map = dec.read_literal(1)? == 1;
        let update_data = dec.read_literal(1)? == 1;
        if update_data {
            let _mode = dec.read_literal(1)?;
            for _ in 0..4 {
                if dec.read_literal(1)? == 1 {
                    let _ = dec.read_literal(8)?;
                }
            }
            for _ in 0..4 {
                if dec.read_literal(1)? == 1 {
                    let _ = dec.read_literal(7)?;
                }
            }
        }
        if update_mb_seg_map {
            for p in &mut seg_tree_probs {
                if dec.read_literal(1)? == 1 {
                    *p = dec.read_literal(8)? as u8;
                }
            }
        }
    }
    let _filter_type = dec.read_literal(1)?;
    let _loop_filter_level = dec.read_literal(6)?;
    let _sharpness = dec.read_literal(3)?;
    if dec.read_literal(1)? == 1 && dec.read_literal(1)? == 1 {
        for _ in 0..8 {
            if dec.read_literal(1)? == 1 {
                let _ = dec.read_literal(7)?;
            }
        }
    }
    let n_part = 1usize << dec.read_literal(2)?;
    let size_table_bytes = (n_part - 1) * 3;
    let mut off = part0_end
        .checked_add(size_table_bytes)
        .filter(|&end| end <= payload.len())
        .ok_or_else(|| "truncated WebP VP8 DCT partition table".to_string())?;

    let mut token_decs = Vec::with_capacity(n_part);
    for p in 0..(n_part - 1) {
        let b = &payload[part0_end + p * 3..part0_end + p * 3 + 3];
        let p_size = (u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16)) as usize;
        let part_end = off
            .checked_add(p_size)
            .filter(|&end| end < payload.len())
            .ok_or_else(|| "truncated WebP VP8 DCT partition".to_string())?;
        token_decs.push(Vp8BoolDecoder::new(&payload[off..part_end])?);
        off = part_end;
    }
    if off >= payload.len() {
        return Err("missing WebP VP8 final DCT partition".to_string());
    }
    token_decs.push(Vp8BoolDecoder::new(&payload[off..])?);

    // Quantization indices (RFC 6386 §9.6)
    let _y_ac_qi = dec.read_literal(7)?;
    for _ in 0..5 {
        if dec.read_literal(1)? == 1 {
            let _ = dec.read_literal(5)?;
        }
    }
    // Refresh entropy probs (RFC 6386 §9.7)
    let _refresh_entropy = dec.read_literal(1)?;

    // Token probability updates (RFC 6386 §9.8)
    let mut coeff_probs = VP8_DEFAULT_COEFF_PROBS;
    for (i, plane_probs) in coeff_probs.iter_mut().enumerate() {
        for (j, band_probs) in plane_probs.iter_mut().enumerate() {
            for (k, ctx_probs) in band_probs.iter_mut().enumerate() {
                for (l, prob) in ctx_probs.iter_mut().enumerate() {
                    if dec.read_bool(VP8_COEFF_UPDATE_PROBS[i][j][k][l])? == 1 {
                        *prob = dec.read_literal(8)? as u8;
                    }
                }
            }
        }
    }

    let mb_no_skip_coeff = dec.read_literal(1)? == 1;
    let prob_skip_false = if mb_no_skip_coeff {
        dec.read_literal(8)? as u8
    } else {
        0
    };

    let mb_w = w.div_ceil(16) as usize;
    let mb_h = h.div_ceil(16) as usize;
    let mb_count = mb_w
        .checked_mul(mb_h)
        .ok_or_else(|| "WebP VP8 macroblock count overflow".to_string())?;

    // Partition 0 macroblock prediction modes (RFC 6386 §11)
    let mut mb_flags = Vec::with_capacity(mb_count);
    let mut above_bmodes = vec![0u8; mb_w * 4];
    for mb_y in 0..mb_h {
        let mut left_bmodes = [0u8; 4];
        for mb_x in 0..mb_w {
            if segmentation_enabled && update_mb_seg_map {
                let b0 = dec.read_bool(seg_tree_probs[0])?;
                let _ = if b0 == 0 {
                    dec.read_bool(seg_tree_probs[1])?
                } else {
                    dec.read_bool(seg_tree_probs[2])?
                };
            }
            let skip = if mb_no_skip_coeff {
                dec.read_bool(prob_skip_false)? == 1
            } else {
                false
            };
            let ymode = read_vp8_tree(&mut dec, &VP8_KF_YMODE_TREE, &VP8_KF_YMODE_PROBS)?;
            if ymode == 4 {
                let mut sub = [0u8; 16];
                for r in 0..4 {
                    for c in 0..4 {
                        let above = if r > 0 {
                            sub[(r - 1) * 4 + c]
                        } else if mb_y > 0 {
                            above_bmodes[mb_x * 4 + c]
                        } else {
                            0
                        };
                        let left = if c > 0 {
                            sub[r * 4 + c - 1]
                        } else if mb_x > 0 {
                            left_bmodes[r]
                        } else {
                            0
                        };
                        let bmode = read_vp8_tree(
                            &mut dec,
                            &VP8_BMODE_TREE,
                            &VP8_KF_BMODE_PROBS[above as usize][left as usize],
                        )?;
                        sub[r * 4 + c] = bmode;
                    }
                }
                for c in 0..4 {
                    above_bmodes[mb_x * 4 + c] = sub[12 + c];
                }
                for r in 0..4 {
                    left_bmodes[r] = sub[r * 4 + 3];
                }
            } else {
                let bmode = match ymode {
                    0 => 0u8, // DC_PRED -> B_DC_PRED
                    1 => 2u8, // V_PRED -> B_VE_PRED
                    2 => 3u8, // H_PRED -> B_HE_PRED
                    _ => 1u8, // TM_PRED -> B_TM_PRED
                };
                for c in 0..4 {
                    above_bmodes[mb_x * 4 + c] = bmode;
                }
                left_bmodes = [bmode; 4];
            }
            let _uvmode = read_vp8_tree(&mut dec, &VP8_KF_UV_MODE_TREE, &VP8_KF_UV_MODE_PROBS)?;
            mb_flags.push((ymode & 0x07) | (u8::from(skip) << 3));
        }
    }

    // DCT token partitions (RFC 6386 §13)
    let mut above_y2_nz = vec![0u8; mb_w];
    let mut above_y_nz = vec![0u8; mb_w * 4];
    let mut above_u_nz = vec![0u8; mb_w * 2];
    let mut above_v_nz = vec![0u8; mb_w * 2];

    for mb_y in 0..mb_h {
        let mut left_y2_nz = 0u8;
        let mut left_y_nz = [0u8; 4];
        let mut left_u_nz = [0u8; 2];
        let mut left_v_nz = [0u8; 2];
        let td = &mut token_decs[mb_y % n_part];

        for mb_x in 0..mb_w {
            let flags = mb_flags[mb_y * mb_w + mb_x];
            let ymode = flags & 0x07;
            let skip = (flags & 0x08) != 0;

            if skip {
                if ymode != 4 {
                    above_y2_nz[mb_x] = 0;
                    left_y2_nz = 0;
                }
                for c in 0..4 {
                    above_y_nz[mb_x * 4 + c] = 0;
                }
                left_y_nz = [0; 4];
                for c in 0..2 {
                    above_u_nz[mb_x * 2 + c] = 0;
                    above_v_nz[mb_x * 2 + c] = 0;
                }
                left_u_nz = [0; 2];
                left_v_nz = [0; 2];
                continue;
            }

            let (y_plane, y_start) = if ymode != 4 {
                let ctx = (above_y2_nz[mb_x] + left_y2_nz) as usize;
                let nz = decode_vp8_block_tokens(td, &coeff_probs, 1, 0, ctx)?;
                above_y2_nz[mb_x] = nz;
                left_y2_nz = nz;
                (0usize, 1usize)
            } else {
                (3usize, 0usize)
            };

            for left_nz in &mut left_y_nz {
                for c in 0..4 {
                    let ctx = (above_y_nz[mb_x * 4 + c] + *left_nz) as usize;
                    let nz = decode_vp8_block_tokens(td, &coeff_probs, y_plane, y_start, ctx)?;
                    above_y_nz[mb_x * 4 + c] = nz;
                    *left_nz = nz;
                }
            }
            for left_nz in &mut left_u_nz {
                for c in 0..2 {
                    let ctx = (above_u_nz[mb_x * 2 + c] + *left_nz) as usize;
                    let nz = decode_vp8_block_tokens(td, &coeff_probs, 2, 0, ctx)?;
                    above_u_nz[mb_x * 2 + c] = nz;
                    *left_nz = nz;
                }
            }
            for left_nz in &mut left_v_nz {
                for c in 0..2 {
                    let ctx = (above_v_nz[mb_x * 2 + c] + *left_nz) as usize;
                    let nz = decode_vp8_block_tokens(td, &coeff_probs, 2, 0, ctx)?;
                    above_v_nz[mb_x * 2 + c] = nz;
                    *left_nz = nz;
                }
            }
        }
    }

    Ok(())
}

fn validate_webp_alph(payload: &[u8], dims: Option<(u32, u32)>) -> Result<(), String> {
    if payload.is_empty() {
        return Err("empty WebP ALPH chunk".to_string());
    }
    let compression = payload[0] & 0x03;
    if compression > 1 {
        return Err("unsupported WebP ALPH compression".to_string());
    }
    if let Some((w, h)) = dims {
        if compression == 0 {
            let expected = (w as usize).saturating_mul(h as usize);
            if payload.len() < 1 + expected {
                return Err("truncated raw WebP ALPH payload".to_string());
            }
        } else {
            let mut reader = Vp8lBitReader::new(&payload[1..]);
            validate_vp8l_stream(&mut reader, w, h, true)?;
        }
    }
    Ok(())
}

struct Vp8lBitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u64,
    bit_count: u8,
}

impl<'a> Vp8lBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_count: 0,
        }
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, String> {
        if n == 0 {
            return Ok(0);
        }
        while self.bit_count < n {
            if self.byte_pos >= self.data.len() {
                return Err("truncated WebP VP8L bitstream".to_string());
            }
            self.bit_buf |= u64::from(self.data[self.byte_pos]) << self.bit_count;
            self.byte_pos += 1;
            self.bit_count += 8;
        }
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
        self.bit_buf >>= n;
        self.bit_count -= n;
        Ok(val)
    }
}

enum Vp8lHuffTree {
    Single(u16),
    Table {
        nodes: Vec<(i32, i32)>, // (left, right): >=0 child node index, <0 means !(symbol)
    },
}

impl Vp8lHuffTree {
    fn from_code_lengths(lengths: &[u8]) -> Result<Self, String> {
        let mut nonzero: Vec<(u16, u8)> = Vec::new();
        let mut max_len = 0u8;
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 15 {
                return Err("VP8L Huffman code length > 15".to_string());
            }
            if len > 0 {
                nonzero.push((sym as u16, len));
                max_len = max_len.max(len);
            }
        }
        if nonzero.is_empty() {
            return Err("empty VP8L Huffman tree".to_string());
        }
        if nonzero.len() == 1 {
            return Ok(Self::Single(nonzero[0].0));
        }
        let mut space: i64 = 1i64 << max_len;
        let mut bl_count = [0u32; 16];
        for &(_, len) in &nonzero {
            bl_count[usize::from(len)] += 1;
            space -= 1i64 << (max_len - len);
        }
        if space != 0 {
            return Err("VP8L Huffman tree is incomplete or oversubscribed".to_string());
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for bits in 1..=usize::from(max_len) {
            code = (code + bl_count[bits - 1]) << 1;
            next_code[bits] = code;
        }
        let mut nodes = vec![(-1i32, -1i32)];
        // Build binary prefix tree using sentinel EMPTY = i32::MIN
        nodes[0] = (i32::MIN, i32::MIN);
        for &(sym, len) in &nonzero {
            let c = next_code[usize::from(len)];
            next_code[usize::from(len)] += 1;
            let mut cur = 0usize;
            for step in (0..usize::from(len)).rev() {
                let bit = ((c >> step) & 1) as usize;
                let child = if bit == 0 { nodes[cur].0 } else { nodes[cur].1 };
                if step == 0 {
                    if child != i32::MIN {
                        return Err("VP8L Huffman prefix collision".to_string());
                    }
                    let leaf = !(i32::from(sym));
                    if bit == 0 {
                        nodes[cur].0 = leaf;
                    } else {
                        nodes[cur].1 = leaf;
                    }
                } else if child == i32::MIN {
                    let next_idx = nodes.len() as i32;
                    nodes.push((i32::MIN, i32::MIN));
                    if bit == 0 {
                        nodes[cur].0 = next_idx;
                    } else {
                        nodes[cur].1 = next_idx;
                    }
                    cur = next_idx as usize;
                } else if child < 0 {
                    return Err("VP8L Huffman prefix collision".to_string());
                } else {
                    cur = child as usize;
                }
            }
        }
        Ok(Self::Table { nodes })
    }

    fn decode(&self, reader: &mut Vp8lBitReader<'_>) -> Result<u16, String> {
        match self {
            Self::Single(sym) => Ok(*sym),
            Self::Table { nodes } => {
                let mut cur = 0usize;
                loop {
                    let bit = reader.read_bits(1)?;
                    let next = if bit == 0 { nodes[cur].0 } else { nodes[cur].1 };
                    if next == i32::MIN {
                        return Err("invalid VP8L Huffman code".to_string());
                    }
                    if next < 0 {
                        return Ok((!next) as u16);
                    }
                    cur = next as usize;
                }
            }
        }
    }
}

fn read_vp8l_huffman_code(
    reader: &mut Vp8lBitReader<'_>,
    alphabet_size: usize,
) -> Result<Vp8lHuffTree, String> {
    const K_CODE_LENGTH_ORDER: [usize; 19] = [
        17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    ];
    let simple = reader.read_bits(1)?;
    if simple == 1 {
        let num_symbols = reader.read_bits(1)? + 1;
        let is_first_8bits = reader.read_bits(1)?;
        let sym0 = reader.read_bits(if is_first_8bits == 1 { 8 } else { 1 })? as usize;
        if sym0 >= alphabet_size {
            return Err("VP8L simple Huffman symbol out of range".to_string());
        }
        if num_symbols == 1 {
            return Ok(Vp8lHuffTree::Single(sym0 as u16));
        }
        let sym1 = reader.read_bits(8)? as usize;
        if sym1 >= alphabet_size {
            return Err("VP8L simple Huffman second symbol out of range".to_string());
        }
        let mut lengths = vec![0u8; alphabet_size];
        lengths[sym0] = 1;
        lengths[sym1] = 1;
        return Vp8lHuffTree::from_code_lengths(&lengths);
    }

    let num_code_lengths = (reader.read_bits(4)? + 4) as usize;
    let mut cl_lengths = [0u8; 19];
    for &order_idx in K_CODE_LENGTH_ORDER.iter().take(num_code_lengths) {
        cl_lengths[order_idx] = reader.read_bits(3)? as u8;
    }
    let cl_tree = Vp8lHuffTree::from_code_lengths(&cl_lengths)?;

    let max_symbol = if reader.read_bits(1)? == 1 {
        let length_nbits = (2 + 2 * reader.read_bits(3)?) as u8;
        let ms = (2 + reader.read_bits(length_nbits)?) as usize;
        if ms > alphabet_size {
            return Err("VP8L max_symbol exceeds alphabet size".to_string());
        }
        ms
    } else {
        alphabet_size
    };

    let mut lengths = vec![0u8; alphabet_size];
    let mut i = 0usize;
    let mut prev_nonzero = 8u8;
    while i < max_symbol {
        let sym = cl_tree.decode(reader)?;
        match sym {
            0..=15 => {
                lengths[i] = sym as u8;
                if sym > 0 {
                    prev_nonzero = sym as u8;
                }
                i += 1;
            }
            16 => {
                let repeat = (3 + reader.read_bits(2)?) as usize;
                if i + repeat > max_symbol {
                    return Err("VP8L Huffman repeat code exceeds max_symbol".to_string());
                }
                for l in &mut lengths[i..i + repeat] {
                    *l = prev_nonzero;
                }
                i += repeat;
            }
            17 | 18 => {
                let repeat = if sym == 17 {
                    (3 + reader.read_bits(3)?) as usize
                } else {
                    (11 + reader.read_bits(7)?) as usize
                };
                if i + repeat > max_symbol {
                    return Err("VP8L Huffman zero-repeat exceeds max_symbol".to_string());
                }
                i += repeat;
            }
            _ => return Err("invalid VP8L code length symbol".to_string()),
        }
    }
    Vp8lHuffTree::from_code_lengths(&lengths)
}

fn read_vp8l_prefix_val(reader: &mut Vp8lBitReader<'_>, prefix_code: usize) -> Result<usize, String> {
    if prefix_code < 4 {
        return Ok(prefix_code + 1);
    }
    let extra_bits = ((prefix_code - 2) >> 1) as u8;
    let offset = (2 + (prefix_code & 1)) << extra_bits;
    let extra = reader.read_bits(extra_bits)? as usize;
    Ok(offset + extra + 1)
}

fn validate_vp8l_frame(payload: &[u8], expected_dims: Option<(u32, u32)>) -> Result<(), String> {
    if payload.len() < 5 || payload[0] != 0x2F {
        return Err("invalid WebP VP8L header".to_string());
    }
    let version = (payload[4] >> 5) & 0x07;
    if version != 0 {
        return Err("unsupported WebP VP8L version".to_string());
    }
    let b0 = u32::from(payload[1]);
    let b1 = u32::from(payload[2]);
    let b2 = u32::from(payload[3]);
    let b3 = u32::from(payload[4]);
    let w = (b0 | ((b1 & 0x3F) << 8)) + 1;
    let h = ((b1 >> 6) | (b2 << 2) | ((b3 & 0x0F) << 10)) + 1;
    check_dimensions(w, h)?;
    if let Some((ew, eh)) = expected_dims
        && (w != ew || h != eh)
    {
        return Err("WebP VP8L frame dimensions do not match ANMF".to_string());
    }
    let mut reader = Vp8lBitReader::new(&payload[5..]);
    validate_vp8l_stream(&mut reader, w, h, true)?;
    Ok(())
}

fn validate_vp8l_stream(
    reader: &mut Vp8lBitReader<'_>,
    width: u32,
    height: u32,
    is_top_level: bool,
) -> Result<Option<Vec<u16>>, String> {
    let mut cur_w = width;
    if is_top_level {
        let mut seen_transforms = 0u8;
        while reader.read_bits(1)? == 1 {
            let transform_type = reader.read_bits(2)?;
            if seen_transforms & (1 << transform_type) != 0 {
                return Err("duplicate WebP VP8L transform".to_string());
            }
            seen_transforms |= 1 << transform_type;
            match transform_type {
                0 | 1 => {
                    let size_bits = reader.read_bits(3)? + 2;
                    let bw = cur_w.div_ceil(1 << size_bits);
                    let bh = height.div_ceil(1 << size_bits);
                    let _ = validate_vp8l_stream(reader, bw, bh, false)?;
                }
                2 => {}
                3 => {
                    let color_table_size = reader.read_bits(8)? + 1;
                    let _ = validate_vp8l_stream(reader, color_table_size, 1, false)?;
                    let width_bits = if color_table_size <= 2 {
                        3
                    } else if color_table_size <= 4 {
                        2
                    } else if color_table_size <= 16 {
                        1
                    } else {
                        0
                    };
                    cur_w = cur_w.div_ceil(1 << width_bits);
                }
                _ => unreachable!(),
            }
        }
    }

    let color_cache_size = if reader.read_bits(1)? == 1 {
        let bits = reader.read_bits(4)?;
        if !(1..=11).contains(&bits) {
            return Err("invalid WebP VP8L color cache bits".to_string());
        }
        1usize << bits
    } else {
        0usize
    };

    let (meta_bits, meta_w, meta_groups, num_groups) =
        if is_top_level && reader.read_bits(1)? == 1 {
            let h_bits = reader.read_bits(3)? + 2;
            let mw = cur_w.div_ceil(1 << h_bits);
            let mh = height.div_ceil(1 << h_bits);
            let groups = validate_vp8l_stream(reader, mw, mh, false)?
                .ok_or_else(|| "missing VP8L meta-Huffman map".to_string())?;
            let max_g = groups.iter().copied().max().unwrap_or(0) as usize;
            (h_bits, mw, Some(groups), max_g + 1)
        } else {
            (0, 0, None, 1usize)
        };

    let mut groups = Vec::with_capacity(num_groups);
    for _ in 0..num_groups {
        let green = read_vp8l_huffman_code(reader, 256 + 24 + color_cache_size)?;
        let red = read_vp8l_huffman_code(reader, 256)?;
        let blue = read_vp8l_huffman_code(reader, 256)?;
        let alpha = read_vp8l_huffman_code(reader, 256)?;
        let dist = read_vp8l_huffman_code(reader, 40)?;
        groups.push([green, red, blue, alpha, dist]);
    }

    let total_pixels = (cur_w as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "VP8L pixel count overflow".to_string())?;
    let mut meta_out = if is_top_level {
        None
    } else {
        Some(vec![0u16; total_pixels])
    };
    let mut pixels = 0usize;

    while pixels < total_pixels {
        let group_idx = if let Some(ref map) = meta_groups {
            let x = (pixels as u32) % cur_w;
            let y = (pixels as u32) / cur_w;
            let mx = (x >> meta_bits) as usize;
            let my = (y >> meta_bits) as usize;
            usize::from(map[my * (meta_w as usize) + mx])
        } else {
            0
        };
        let trees = &groups[group_idx];
        let g = trees[0].decode(reader)?;
        if g < 256 {
            let r = trees[1].decode(reader)?;
            let _b = trees[2].decode(reader)?;
            let _a = trees[3].decode(reader)?;
            if let Some(ref mut out) = meta_out {
                out[pixels] = (r << 8) | g;
            }
            pixels += 1;
        } else if g < 256 + 24 {
            let copy_len = read_vp8l_prefix_val(reader, usize::from(g - 256))?;
            let dist_sym = trees[4].decode(reader)?;
            let dist_code = read_vp8l_prefix_val(reader, usize::from(dist_sym))?;
            let dist = vp8l_distance_from_code(dist_code, cur_w as usize);
            if dist == 0 || dist > pixels || pixels + copy_len > total_pixels {
                return Err("invalid WebP VP8L LZ77 back-reference".to_string());
            }
            if let Some(ref mut out) = meta_out {
                for k in 0..copy_len {
                    out[pixels + k] = out[pixels + k - dist];
                }
            }
            pixels += copy_len;
        } else {
            let cache_idx = usize::from(g) - (256 + 24);
            if cache_idx >= color_cache_size {
                return Err("VP8L color cache index out of range".to_string());
            }
            pixels += 1;
        }
    }

    Ok(meta_out)
}

fn vp8l_distance_from_code(dist_code: usize, width: usize) -> usize {
    const DISTANCE_MAP: [(i32, i32); 120] = [
        (0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2),
        (2, 1), (-2, 1), (2, 2), (-2, 2), (0, 3), (3, 0), (1, 3), (-1, 3),
        (3, 1), (-3, 1), (2, 3), (-2, 3), (3, 2), (-3, 2), (0, 4), (4, 0),
        (1, 4), (-1, 4), (4, 1), (-4, 1), (3, 3), (-3, 3), (2, 4), (-2, 4),
        (4, 2), (-4, 2), (0, 5), (3, 4), (-3, 4), (4, 3), (-4, 3), (5, 0),
        (1, 5), (-1, 5), (5, 1), (-5, 1), (2, 5), (-2, 5), (5, 2), (-5, 2),
        (4, 4), (-4, 4), (3, 5), (-3, 5), (5, 3), (-5, 3), (0, 6), (6, 0),
        (1, 6), (-1, 6), (6, 1), (-6, 1), (2, 6), (-2, 6), (6, 2), (-6, 2),
        (4, 5), (-4, 5), (5, 4), (-5, 4), (3, 6), (-3, 6), (6, 3), (-6, 3),
        (0, 7), (7, 0), (1, 7), (-1, 7), (5, 5), (-5, 5), (7, 1), (-7, 1),
        (4, 6), (-4, 6), (6, 4), (-6, 4), (2, 7), (-2, 7), (7, 2), (-7, 2),
        (3, 7), (-3, 7), (7, 3), (-7, 3), (5, 6), (-5, 6), (6, 5), (-6, 5),
        (8, 0), (4, 7), (-4, 7), (7, 4), (-7, 4), (8, 1), (8, 2), (6, 6),
        (-6, 6), (8, 3), (5, 7), (-5, 7), (7, 5), (-7, 5), (8, 4), (6, 7),
        (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7),
    ];
    if dist_code > 120 {
        return dist_code - 120;
    }
    let (dx, dy) = DISTANCE_MAP[dist_code - 1];
    let dist = dy * (width as i32) + dx;
    if dist < 1 { 1 } else { dist as usize }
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
            Ok(Event::GeneralRef(e)) => {
                match e.resolve_char_ref() {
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
                }
            }
            Ok(Event::DocType(e)) => {
                let dtd: &str = e.as_ref();
                let lower = dtd.to_ascii_lowercase();
                if dtd.contains('[') || dtd.contains("<!") || lower.contains("system") {
                    return Err("SVG DOCTYPE internal DTD subset or SYSTEM reference is not allowed".to_string());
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
            return Err("SVG CSS url() external or non-fragment reference is not allowed".to_string());
        }
        pos = i + 1;
        if pos >= lower_bytes.len() {
            break;
        }
    }
    Ok(())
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
    let row_bytes = w
        .checked_mul(samples_in_chunk)
        .and_then(|v| v.checked_mul(bps as usize))
        .ok_or_else(|| "TIFF row stride overflow".to_string())?
        .div_ceil(8);
    let total_raw_bytes = h
        .checked_mul(planes_count)
        .and_then(|v| v.checked_mul(row_bytes))
        .ok_or_else(|| "TIFF raw buffer size overflow".to_string())?;
    let total_rgba_bytes = w
        .checked_mul(h)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "TIFF RGBA buffer size overflow".to_string())?;
    if total_raw_bytes > MAX_TIFF_DECOMPRESSED_BYTES
        || total_rgba_bytes > MAX_TIFF_DECOMPRESSED_BYTES
    {
        return Err("TIFF decompressed buffer exceeds hard memory limit".to_string());
    }
    let mut raw_image = vec![0u8; total_raw_bytes];
    let mut cumulative_decompressed = 0usize;

    for plane in 0..planes_count {
        for strip_idx in 0..strips_per_plane {
            let flat_idx = plane * strips_per_plane + strip_idx;
            let off = strip_offsets[flat_idx] as usize;
            let rows_in_this_strip = (h - strip_idx * rows_per_strip).min(rows_per_strip);
            let expected_len = rows_in_this_strip
                .checked_mul(row_bytes)
                .ok_or_else(|| "TIFF strip length overflow".to_string())?;
            cumulative_decompressed = cumulative_decompressed
                .checked_add(expected_len)
                .filter(|&sum| sum <= MAX_TIFF_DECOMPRESSED_BYTES)
                .ok_or_else(|| "TIFF decompressed data exceeds hard byte limit".to_string())?;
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
                    let max_take = expected_len
                        .min(MAX_TIFF_DECOMPRESSED_BYTES)
                        .saturating_add(1);
                    let limit = u64::try_from(max_take).unwrap_or(u64::MAX);
                    let mut dec = ZlibDecoder::new(compressed).take(limit);
                    let mut buf = Vec::with_capacity(expected_len.min(MAX_PREALLOC_STRIP_BYTES));
                    dec.read_to_end(&mut buf)
                        .map_err(|e| format!("TIFF deflate decode failed: {e}"))?;
                    if buf.len() > expected_len || buf.len() > MAX_TIFF_DECOMPRESSED_BYTES {
                        return Err("decompressed TIFF strip exceeds expected length".to_string());
                    }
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

    let mut rgba = vec![255u8; total_rgba_bytes];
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
    if expected_len > MAX_TIFF_DECOMPRESSED_BYTES {
        return Err("TIFF PackBits strip exceeds hard byte limit".to_string());
    }
    let mut out = Vec::with_capacity(expected_len.min(MAX_PREALLOC_STRIP_BYTES));
    let mut i = 0usize;
    while i < src.len() && out.len() < expected_len {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let count = usize::from(n as u8) + 1;
            if i + count > src.len() {
                return Err("truncated PackBits literal run".to_string());
            }
            if out.len().saturating_add(count) > MAX_TIFF_DECOMPRESSED_BYTES {
                return Err("TIFF PackBits output exceeds hard byte limit".to_string());
            }
            let take = count.min(expected_len - out.len());
            out.extend_from_slice(&src[i..i + take]);
            i += count;
        } else if n != -128 {
            let count = usize::from((-n) as u8) + 1;
            if i >= src.len() {
                return Err("truncated PackBits repeat byte".to_string());
            }
            if out.len().saturating_add(count) > MAX_TIFF_DECOMPRESSED_BYTES {
                return Err("TIFF PackBits output exceeds hard byte limit".to_string());
            }
            let take = count.min(expected_len - out.len());
            out.extend(std::iter::repeat_n(src[i], take));
            i += 1;
        }
    }
    Ok(out)
}

fn decode_tiff_lzw(src: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    const CLEAR: u16 = 256;
    const EOI: u16 = 257;

    if expected_len > MAX_TIFF_DECOMPRESSED_BYTES {
        return Err("TIFF LZW strip exceeds hard byte limit".to_string());
    }

    let mut bit_pos = 0usize;
    let total_bits = src
        .len()
        .checked_mul(8)
        .ok_or_else(|| "TIFF LZW stream bit length overflow".to_string())?;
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
    let mut out = Vec::with_capacity(expected_len.min(MAX_PREALLOC_STRIP_BYTES));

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

        if out.len().saturating_add(entry.len()) > MAX_TIFF_DECOMPRESSED_BYTES {
            return Err("TIFF LZW decompressed stream exceeds hard byte limit".to_string());
        }
        let take = entry.len().min(expected_len - out.len());
        out.extend_from_slice(&entry[..take]);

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

    if out.len() == expected_len
        && (bit_pos / 8).saturating_add(2) < src.len()
        && let Some(trailing) = read_bits(&mut bit_pos, code_bits)
        && trailing != EOI
    {
        return Err("decompressed TIFF LZW strip exceeds expected length".to_string());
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

    #[test]
    fn tiff_deflate_bomb_is_bounded_and_rejected_fast() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;
        use std::time::Instant;

        // 16 MiB of zeros compressed into a small zlib stream on a 1x1 RGBA (expected_len = 4) TIFF
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
        let zeros = vec![0u8; 64 * 1024];
        for _ in 0..256 {
            enc.write_all(&zeros).unwrap();
        }
        let compressed = enc.finish().unwrap();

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
            ("jpg", "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAAQABABAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/9oACAEBAAA/AOIooor/2Q=="),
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
