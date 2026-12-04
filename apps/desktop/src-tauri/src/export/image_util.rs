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
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                sof = Some(parse_jpeg_sof(marker, payload)?);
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
    if !matches!(precision, 8 | 12 | 16)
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
            if sos.se > 0 && sos.ah == 0 && ac_tables[c.ac_id].is_none() {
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
                if self.pos >= self.data.len() {
                    return Err("truncated VP8 frame header".to_string());
                }
                self.value |= u32::from(self.data[self.pos]);
                self.pos += 1;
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

fn validate_vp8_frame(payload: &[u8], expected_dims: Option<(u32, u32)>) -> Result<(), String> {
    if payload.len() < 10 || payload[3..6] != [0x9D, 0x01, 0x2A] {
        return Err("invalid WebP VP8 keyframe".to_string());
    }
    let frame_tag = u32::from_le_bytes([payload[0], payload[1], payload[2], 0]);
    if (frame_tag & 1) != 0 {
        return Err("WebP VP8 frame is not a keyframe".to_string());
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
    if dec.read_literal(1)? == 1 {
        let update_map = dec.read_literal(1)?;
        let update_data = dec.read_literal(1)?;
        if update_data == 1 {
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
        if update_map == 1 {
            for _ in 0..3 {
                if dec.read_literal(1)? == 1 {
                    let _ = dec.read_literal(8)?;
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
    for p in 0..(n_part - 1) {
        let b = &payload[part0_end + p * 3..part0_end + p * 3 + 3];
        let p_size = (u32::from(b[0]) | (u32::from(b[1]) << 8) | (u32::from(b[2]) << 16)) as usize;
        off = off
            .checked_add(p_size)
            .filter(|&end| end < payload.len())
            .ok_or_else(|| "truncated WebP VP8 DCT partition".to_string())?;
    }
    if off >= payload.len() {
        return Err("missing WebP VP8 final DCT partition".to_string());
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
                if style_depth > 0 {
                    let css = quick_xml::escape::unescape(e.as_ref())
                        .map_err(|err| format!("invalid SVG <style> text: {err}"))?;
                    validate_svg_css_urls(&css)?;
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

fn validate_svg_element_attrs(
    local_name: &str,
    attrs: quick_xml::events::attributes::Attributes<'_>,
) -> Result<(), String> {
    let is_image = local_name.eq_ignore_ascii_case("image");
    let is_fe_image = local_name.eq_ignore_ascii_case("feimage");
    let is_use = local_name.eq_ignore_ascii_case("use");

    for attr_res in attrs {
        let attr = attr_res.map_err(|e| format!("invalid SVG XML attribute: {e}"))?;
        let key_q = attr.key.local_name();
        let key_local: &str = key_q.as_ref();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| format!("invalid SVG attribute value: {e}"))?;

        if key_local.eq_ignore_ascii_case("style") {
            validate_svg_css_urls(&val)?;
        } else if key_local.eq_ignore_ascii_case("href") {
            if is_image || is_fe_image {
                validate_svg_image_href(&val, is_fe_image)?;
            } else if is_use {
                validate_svg_use_href(&val)?;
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
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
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

fn validate_svg_css_urls(css: &str) -> Result<(), String> {
    let stripped = strip_css_comments(css);
    let lower = stripped.to_ascii_lowercase();
    if lower.contains("@import") {
        return Err("SVG CSS @import is not allowed".to_string());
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
                    i += 2;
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
            i += 1;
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
        if !arg.starts_with('#') || arg.len() < 2 || arg[1..].chars().any(char::is_whitespace) {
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
                    let limit = u64::try_from(expected_len.saturating_add(1)).unwrap_or(u64::MAX);
                    let mut dec = ZlibDecoder::new(compressed).take(limit);
                    let mut buf = Vec::with_capacity(expected_len);
                    dec.read_to_end(&mut buf)
                        .map_err(|e| format!("TIFF deflate decode failed: {e}"))?;
                    if buf.len() > expected_len {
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
}
