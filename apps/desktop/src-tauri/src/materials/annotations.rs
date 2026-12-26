use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tauri::State;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

const NAMED_COLORS: &[&str] = &["amber", "emerald", "sky", "rose"];
const MAX_ANNOTATION_TEXT_LEN: usize = 20_000;
const MAX_RECTS_COUNT: usize = 256;
const MAX_DRAWING_POINTS: usize = 4096;

const KS_MATERIAL_MAX_RANGE_CHUNK: u64 = 4 * 1024 * 1024;
const KS_MATERIAL_MAX_UNRANGED_BYTES: u64 = 256 * 1024 * 1024;
const KS_MATERIAL_ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
    "ks-material://localhost",
    "http://ks-material.localhost",
    "https://ks-material.localhost",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnnotationKind {
    Highlight,
    Note,
    Bookmark,
}

impl AnnotationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Highlight => "highlight",
            Self::Note => "note",
            Self::Bookmark => "bookmark",
        }
    }

    pub fn from_db(raw: &str) -> AppResult<Self> {
        match raw {
            "highlight" => Ok(Self::Highlight),
            "note" => Ok(Self::Note),
            "bookmark" => Ok(Self::Bookmark),
            other => Err(AppError::db(format!(
                "Unknown material annotation kind: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialAnnotation {
    pub id: String,
    pub material_id: String,
    pub page: i32,
    pub kind: AnnotationKind,
    pub color: String,
    pub quote_text: String,
    pub note_text: String,
    pub rects_json: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialAnnotationCreateInput {
    pub material_id: String,
    pub page: i32,
    pub kind: AnnotationKind,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub quote_text: Option<String>,
    #[serde(default)]
    pub note_text: Option<String>,
    #[serde(default)]
    pub rects_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialAnnotationUpdateInput {
    pub id: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub quote_text: Option<String>,
    #[serde(default)]
    pub note_text: Option<String>,
    #[serde(default)]
    pub rects_json: Option<String>,
    #[serde(default)]
    pub page: Option<i32>,
}

fn normalize_color(raw: Option<&str>) -> AppResult<String> {
    let lower = raw.unwrap_or("amber").trim().to_ascii_lowercase();
    let is_rgb = lower
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    if NAMED_COLORS.contains(&lower.as_str()) || is_rgb {
        Ok(lower)
    } else {
        Err(AppError::invalid_input(
            "Unsupported annotation color; expected amber, emerald, sky, rose or #RRGGBB",
        ))
    }
}

fn validate_page(page: i32) -> AppResult<i32> {
    if page < 1 {
        return Err(AppError::invalid_input(
            "Annotation page number must be >= 1",
        ));
    }
    Ok(page)
}

fn validate_text_field(raw: Option<&str>, field_name: &str) -> AppResult<String> {
    let trimmed = raw.unwrap_or("").trim();
    if trimmed.chars().count() > MAX_ANNOTATION_TEXT_LEN {
        return Err(AppError::invalid_input(format!(
            "Annotation {field_name} exceeds maximum length of {MAX_ANNOTATION_TEXT_LEN} characters"
        )));
    }
    Ok(trimmed.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Drawing {
    v: u8,
    tool: String,
    width: u8,
    points: Vec<[f64; 2]>,
}

fn validate_drawing(raw: &str, kind: AnnotationKind, note_text: &str) -> AppResult<()> {
    let drawing: Drawing = serde_json::from_str(raw)
        .map_err(|e| AppError::invalid_input(format!("Invalid rectsJson drawing: {e}")))?;
    if drawing.v != 1 || !(1..=3).contains(&drawing.width) {
        return Err(AppError::invalid_input(
            "Drawing requires v = 1 and width of 1, 2 or 3",
        ));
    }

    let count = drawing.points.len();
    let valid_count = match drawing.tool.as_str() {
        "pen" | "marker" => (1..=MAX_DRAWING_POINTS).contains(&count),
        "line" | "arrow" | "rect" | "ellipse" => count == 2,
        "text" => count == 1,
        _ => return Err(AppError::invalid_input("Unsupported drawing tool")),
    };
    if !valid_count {
        return Err(AppError::invalid_input(
            "Invalid point count for drawing tool",
        ));
    }
    if drawing
        .points
        .iter()
        .flatten()
        .any(|c| !c.is_finite() || !(0.0..=1.0).contains(c))
    {
        return Err(AppError::invalid_input(
            "Drawing coordinates must be within [0, 1]",
        ));
    }

    if drawing.tool == "text" {
        if kind != AnnotationKind::Note || note_text.trim().is_empty() {
            return Err(AppError::invalid_input(
                "Text drawings require a note with non-empty noteText",
            ));
        }
    } else if kind != AnnotationKind::Highlight {
        return Err(AppError::invalid_input(
            "Non-text drawings require a highlight annotation",
        ));
    }
    Ok(())
}

fn resolve_annotation_geometry(
    raw: Option<String>,
    existing: Option<String>,
    kind: AnnotationKind,
    note_text: &str,
) -> AppResult<Option<String>> {
    // Recheck existing text drawings on note-only edits, without rewriting legacy arrays.
    if let Some(json) = raw.as_ref().or(existing.as_ref()) {
        if json.trim_start().starts_with('{') {
            validate_drawing(json, kind, note_text)?;
        } else if raw.is_some() {
            return validate_and_normalize_rects_json(raw.as_deref());
        }
    }
    Ok(raw.or(existing))
}

fn is_valid_unit_coord(v: f64) -> bool {
    v.is_finite() && (-0.001..=1.001).contains(&v)
}

fn validate_and_normalize_rects_json(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|e| AppError::invalid_input(format!("Invalid rectsJson payload: {e}")))?;
    let arr = value
        .as_array()
        .ok_or_else(|| AppError::invalid_input("rectsJson must be an array or a drawing"))?;
    if arr.len() > MAX_RECTS_COUNT {
        return Err(AppError::invalid_input(format!(
            "rectsJson exceeds maximum of {MAX_RECTS_COUNT} rectangles"
        )));
    }

    let mut normalized = Vec::with_capacity(arr.len());
    for item in arr {
        let rect = if let Some(obj) = item.as_object() {
            let x = obj
                .get("x")
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| AppError::invalid_input("Rect missing finite numeric 'x'"))?;
            let y = obj
                .get("y")
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| AppError::invalid_input("Rect missing finite numeric 'y'"))?;
            let width = obj
                .get("width")
                .or_else(|| obj.get("w"))
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| AppError::invalid_input("Rect missing finite numeric 'width'"))?;
            let height = obj
                .get("height")
                .or_else(|| obj.get("h"))
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| AppError::invalid_input("Rect missing finite numeric 'height'"))?;
            if !is_valid_unit_coord(x)
                || !is_valid_unit_coord(y)
                || !width.is_finite()
                || !height.is_finite()
                || width <= 0.0
                || height <= 0.0
                || x + width > 1.002
                || y + height > 1.002
            {
                return Err(AppError::invalid_input(
                    "Normalized rect coordinates must be within [0, 1] with positive width/height",
                ));
            }
            NormalizedRect {
                x: x.clamp(0.0, 1.0),
                y: y.clamp(0.0, 1.0),
                width: width.clamp(0.0, 1.0),
                height: height.clamp(0.0, 1.0),
            }
        } else if let Some(tuple) = item.as_array() {
            if tuple.len() != 4 {
                return Err(AppError::invalid_input(
                    "Tuple rect in rectsJson must have 4 coordinates [x0, y0, x1, y1]",
                ));
            }
            let x0 = tuple[0]
                .as_f64()
                .ok_or_else(|| AppError::invalid_input("Tuple rect x0 must be numeric"))?;
            let y0 = tuple[1]
                .as_f64()
                .ok_or_else(|| AppError::invalid_input("Tuple rect y0 must be numeric"))?;
            let x1 = tuple[2]
                .as_f64()
                .ok_or_else(|| AppError::invalid_input("Tuple rect x1 must be numeric"))?;
            let y1 = tuple[3]
                .as_f64()
                .ok_or_else(|| AppError::invalid_input("Tuple rect y1 must be numeric"))?;
            if !is_valid_unit_coord(x0)
                || !is_valid_unit_coord(y0)
                || !is_valid_unit_coord(x1)
                || !is_valid_unit_coord(y1)
                || x1 <= x0
                || y1 <= y0
            {
                return Err(AppError::invalid_input(
                    "Tuple rect coordinates must satisfy 0 <= x0 < x1 <= 1 and 0 <= y0 < y1 <= 1",
                ));
            }
            let cx0 = x0.clamp(0.0, 1.0);
            let cy0 = y0.clamp(0.0, 1.0);
            let cx1 = x1.clamp(0.0, 1.0);
            let cy1 = y1.clamp(0.0, 1.0);
            NormalizedRect {
                x: cx0,
                y: cy0,
                width: (cx1 - cx0).max(0.0),
                height: (cy1 - cy0).max(0.0),
            }
        } else {
            return Err(AppError::invalid_input(
                "Each entry in rectsJson must be a rect object or 4-number tuple",
            ));
        };
        normalized.push(rect);
    }

    if normalized.is_empty() {
        Ok(None)
    } else {
        Ok(Some(serde_json::to_string(&normalized)?))
    }
}

fn ensure_active_material_exists(conn: &Connection, material_id: &str) -> AppResult<()> {
    let trimmed = material_id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("materialId cannot be empty"));
    }
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1
                FROM material m
                JOIN course c ON c.id = m.course_id
                WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL
             )",
            [trimmed],
            |r| r.get::<_, i64>(0),
        )
        .map(|v| v != 0)?;
    if !exists {
        return Err(AppError::material_not_found(trimmed));
    }
    Ok(())
}

fn map_annotation_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MaterialAnnotation> {
    let kind_raw: String = row.get(3)?;
    let kind = AnnotationKind::from_db(&kind_raw).unwrap_or(AnnotationKind::Highlight);
    Ok(MaterialAnnotation {
        id: row.get(0)?,
        material_id: row.get(1)?,
        page: row.get(2)?,
        kind,
        color: row.get(4)?,
        quote_text: row.get(5)?,
        note_text: row.get(6)?,
        rects_json: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn get_annotation(conn: &Connection, id: &str) -> AppResult<MaterialAnnotation> {
    let row: Option<MaterialAnnotation> = conn
        .query_row(
            "SELECT a.id, a.material_id, a.page, a.kind, a.color, a.quote_text, a.note_text,
                    a.rects_json, a.created_at, a.updated_at
             FROM material_annotation a
             JOIN material m ON m.id = a.material_id
             JOIN course c ON c.id = m.course_id
             WHERE a.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
            [id],
            map_annotation_row,
        )
        .optional()?;
    row.ok_or_else(|| AppError::invalid_input(format!("Material annotation not found: {id}")))
}

pub fn list_annotations(conn: &Connection, material_id: &str) -> AppResult<Vec<MaterialAnnotation>> {
    ensure_active_material_exists(conn, material_id)?;
    let mut stmt = conn.prepare(
        "SELECT a.id, a.material_id, a.page, a.kind, a.color, a.quote_text, a.note_text,
                a.rects_json, a.created_at, a.updated_at
         FROM material_annotation a
         WHERE a.material_id = ?1
         ORDER BY a.page ASC, a.created_at ASC, a.id ASC",
    )?;
    let rows = stmt.query_map([material_id.trim()], map_annotation_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn create_annotation(
    conn: &Connection,
    input: MaterialAnnotationCreateInput,
) -> AppResult<MaterialAnnotation> {
    let material_id = input.material_id.trim().to_string();
    ensure_active_material_exists(conn, &material_id)?;

    let page = validate_page(input.page)?;
    let color = normalize_color(input.color.as_deref())?;
    let quote_text = validate_text_field(input.quote_text.as_deref(), "quoteText")?;
    let note_text = validate_text_field(input.note_text.as_deref(), "noteText")?;
    let rects_json = resolve_annotation_geometry(input.rects_json, None, input.kind, &note_text)?;

    match input.kind {
        AnnotationKind::Highlight => {
            if quote_text.is_empty() && rects_json.is_none() {
                return Err(AppError::invalid_input(
                    "Highlight annotation requires non-empty quoteText or rectsJson",
                ));
            }
        }
        AnnotationKind::Note => {
            if note_text.is_empty() && quote_text.is_empty() {
                return Err(AppError::invalid_input(
                    "Note annotation requires non-empty noteText or quoteText",
                ));
            }
        }
        AnnotationKind::Bookmark => {}
    }

    let id = Uuid::now_v7().to_string();
    let now = now_millis();

    conn.execute(
        "INSERT INTO material_annotation (
            id, material_id, page, kind, color, quote_text, note_text, rects_json, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
        params![
            id,
            material_id,
            page,
            input.kind.as_str(),
            color,
            quote_text,
            note_text,
            rects_json,
            now
        ],
    )?;

    get_annotation(conn, &id)
}

pub fn update_annotation(
    conn: &Connection,
    input: MaterialAnnotationUpdateInput,
) -> AppResult<MaterialAnnotation> {
    let id = input.id.trim().to_string();
    if id.is_empty() {
        return Err(AppError::invalid_input("Annotation id cannot be empty"));
    }
    let existing = get_annotation(conn, &id)?;

    let next_page = match input.page {
        Some(p) => validate_page(p)?,
        None => existing.page,
    };
    let next_color = match input.color {
        Some(ref c) => normalize_color(Some(c))?,
        None => existing.color,
    };
    let next_quote = match input.quote_text {
        Some(ref q) => validate_text_field(Some(q), "quoteText")?,
        None => existing.quote_text,
    };
    let next_note = match input.note_text {
        Some(ref n) => validate_text_field(Some(n), "noteText")?,
        None => existing.note_text,
    };
    let next_rects = resolve_annotation_geometry(
        input.rects_json,
        existing.rects_json,
        existing.kind,
        &next_note,
    )?;

    if existing.kind == AnnotationKind::Note && next_note.is_empty() && next_quote.is_empty() {
        return Err(AppError::invalid_input(
            "Note annotation requires non-empty noteText or quoteText",
        ));
    }

    let now = now_millis();
    conn.execute(
        "UPDATE material_annotation
         SET page = ?1, color = ?2, quote_text = ?3, note_text = ?4, rects_json = ?5, updated_at = ?6
         WHERE id = ?7",
        params![next_page, next_color, next_quote, next_note, next_rects, now, id],
    )?;

    get_annotation(conn, &id)
}

pub fn delete_annotation(conn: &Connection, id: &str) -> AppResult<bool> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Annotation id cannot be empty"));
    }
    let changed = conn.execute("DELETE FROM material_annotation WHERE id = ?1", [trimmed])?;
    Ok(changed > 0)
}

// ============================================================================
// Tauri IPC Commands
// ============================================================================

#[tauri::command]
pub fn material_annotations_list(
    state: State<'_, Arc<AppState>>,
    material_id: String,
) -> AppResult<Vec<MaterialAnnotation>> {
    let conn = state.db_read()?;
    list_annotations(&conn, &material_id)
}

#[tauri::command]
pub fn material_annotation_create(
    state: State<'_, Arc<AppState>>,
    input: MaterialAnnotationCreateInput,
) -> AppResult<MaterialAnnotation> {
    let conn = state.db_write()?;
    create_annotation(&conn, input)
}

#[tauri::command]
pub fn material_annotation_update(
    state: State<'_, Arc<AppState>>,
    input: MaterialAnnotationUpdateInput,
) -> AppResult<MaterialAnnotation> {
    let conn = state.db_write()?;
    update_annotation(&conn, input)
}

#[tauri::command]
pub fn material_annotation_delete(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> AppResult<bool> {
    let conn = state.db_write()?;
    delete_annotation(&conn, &id)
}

// ============================================================================
// `ks-material://` Custom URI Scheme HTTP 206 Partial Content Range Streamer
// ============================================================================

fn percent_decode_segment(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.is_empty()
        || decoded == "."
        || decoded == ".."
        || decoded.contains('/')
        || decoded.contains('\\')
        || decoded.contains('\0')
    {
        return None;
    }
    Some(decoded)
}

fn parse_ks_material_uri(raw_uri: &str) -> Option<String> {
    let no_frag = raw_uri.split('#').next().unwrap_or(raw_uri);
    let before_query = no_frag.split('?').next().unwrap_or(no_frag);

    let path = if let Some((_, after_scheme)) = before_query.split_once("://") {
        if let Some(rest) = after_scheme.strip_prefix("file/") {
            format!("/file/{rest}")
        } else {
            let slash_idx = after_scheme.find('/')?;
            after_scheme[slash_idx..].to_string()
        }
    } else {
        before_query.to_string()
    };

    let trimmed = path.trim_matches('/');
    let parts: Vec<&str> = trimmed.split('/').collect();
    match parts.as_slice() {
        ["file", raw_id] => percent_decode_segment(raw_id),
        _ => None,
    }
}

fn resolve_ks_material_cors_origin(
    req: &tauri::http::Request<Vec<u8>>,
) -> Result<&'static str, ()> {
    if let Some(raw_origin) = req.headers().get("origin") {
        let origin_str = raw_origin
            .to_str()
            .map_err(|_| ())?
            .trim()
            .trim_end_matches('/');
        for &allowed in KS_MATERIAL_ALLOWED_ORIGINS {
            if origin_str.eq_ignore_ascii_case(allowed) {
                return Ok(allowed);
            }
        }
        return Err(());
    }
    let uri_str = req.uri().to_string();
    if uri_str.starts_with("http://") || uri_str.starts_with("https://") {
        Ok("http://tauri.localhost")
    } else {
        Ok("tauri://localhost")
    }
}

fn build_ks_material_error_response(
    cors_origin: Option<&'static str>,
    status: u16,
    msg: &str,
) -> tauri::http::Response<Vec<u8>> {
    let mut builder = tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Vary", "Origin");
    if let Some(origin) = cors_origin {
        builder = builder.header("Access-Control-Allow-Origin", origin);
    }
    builder
        .body(msg.as_bytes().to_vec())
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedByteRange {
    FromTo(u64, Option<u64>),
    Suffix(u64),
    Invalid,
}

fn parse_http_range_header(raw: &str) -> ParsedByteRange {
    let trimmed = raw.trim();
    let Some(spec) = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
    else {
        return ParsedByteRange::Invalid;
    };
    if spec.contains(',') {
        // Multi-range requests are not supported; reject clearly with 416.
        return ParsedByteRange::Invalid;
    }
    let Some((start_str, end_str)) = spec.trim().split_once('-') else {
        return ParsedByteRange::Invalid;
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        let Ok(suffix_len) = end_str.parse::<u64>() else {
            return ParsedByteRange::Invalid;
        };
        if suffix_len == 0 {
            return ParsedByteRange::Invalid;
        }
        return ParsedByteRange::Suffix(suffix_len);
    }

    let Ok(start) = start_str.parse::<u64>() else {
        return ParsedByteRange::Invalid;
    };
    if end_str.is_empty() {
        ParsedByteRange::FromTo(start, None)
    } else if let Ok(end) = end_str.parse::<u64>() {
        if end < start {
            ParsedByteRange::Invalid
        } else {
            ParsedByteRange::FromTo(start, Some(end))
        }
    } else {
        ParsedByteRange::Invalid
    }
}

fn content_type_for_material(kind: &str, path: &Path) -> &'static str {
    if kind.eq_ignore_ascii_case("pdf") {
        return "application/pdf";
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "pdf" => return "application/pdf",
            "md" | "markdown" => return "text/markdown; charset=utf-8",
            "txt" => return "text/plain; charset=utf-8",
            "epub" => return "application/epub+zip",
            _ => {}
        }
    }
    "application/octet-stream"
}

fn resolve_confined_material_path(
    data_dir: &Path,
    raw_file_path: &str,
) -> Result<PathBuf, (u16, &'static str)> {
    let raw_path = Path::new(raw_file_path);
    let sym_meta = match std::fs::symlink_metadata(raw_path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err((404, "Material file missing"));
        }
        Err(_) => return Err((403, "Material file metadata unavailable")),
    };
    if sym_meta.file_type().is_symlink() {
        return Err((403, "Symlink material paths are forbidden"));
    }
    if !sym_meta.file_type().is_file() {
        return Err((403, "Material path is not a regular file"));
    }

    let materials_dir = data_dir.join("materials");
    if let Ok(mat_dir_meta) = std::fs::symlink_metadata(&materials_dir)
        && mat_dir_meta.file_type().is_symlink()
    {
        return Err((403, "Symlink materials directory is forbidden"));
    }
    let Ok(canonical_materials_dir) = std::fs::canonicalize(&materials_dir) else {
        return Err((403, "Materials directory unavailable"));
    };
    let Ok(canonical_target) = std::fs::canonicalize(raw_path) else {
        return Err((404, "Material file missing"));
    };
    if !canonical_target.starts_with(&canonical_materials_dir) {
        return Err((403, "Material path escapes materials directory"));
    }

    // Also ensure no intermediate component inside materials directory is a symlink.
    if let Ok(rel) = raw_path.strip_prefix(&materials_dir) {
        let mut cursor = materials_dir.clone();
        for comp in rel.components() {
            cursor.push(comp);
            if let Ok(comp_meta) = std::fs::symlink_metadata(&cursor)
                && comp_meta.file_type().is_symlink()
            {
                return Err((403, "Symlink path component inside materials directory is forbidden"));
            }
        }
    }

    if !canonical_target.is_file() {
        return Err((403, "Material path is not a regular file"));
    }
    Ok(canonical_target)
}

pub fn handle_ks_material_request(
    state: &AppState,
    req: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    state.with_uri_asset_read(|| handle_ks_material_request_inner(state, req))
}

fn handle_ks_material_request_inner(
    state: &AppState,
    req: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let Ok(cors_origin) = resolve_ks_material_cors_origin(req) else {
        return build_ks_material_error_response(None, 403, "Disallowed ks-material request origin");
    };

    if req.method() == tauri::http::Method::OPTIONS {
        return tauri::http::Response::builder()
            .status(204)
            .header("Access-Control-Allow-Origin", cors_origin)
            .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
            .header("Access-Control-Allow-Headers", "Range")
            .header(
                "Access-Control-Expose-Headers",
                "Accept-Ranges, Content-Range, Content-Length",
            )
            .header("Accept-Ranges", "bytes")
            .header("Vary", "Origin")
            .body(Vec::new())
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    if req.method() != tauri::http::Method::GET && req.method() != tauri::http::Method::HEAD {
        return build_ks_material_error_response(Some(cors_origin), 405, "Method not allowed");
    }

    let uri_str = req.uri().to_string();
    let Some(material_id) = parse_ks_material_uri(&uri_str) else {
        return build_ks_material_error_response(Some(cors_origin), 400, "Invalid ks-material URI");
    };

    // Query active material path via the WAL read pool (falling back to writer lock in :memory:
    // tests), then immediately release before disk I/O.
    let record: Option<(String, String)> = {
        let Ok(conn) = state.db_read() else {
            return build_ks_material_error_response(
                Some(cors_origin),
                500,
                "Database unavailable",
            );
        };
        match conn
            .query_row(
                "SELECT m.file_path, m.kind
                 FROM material m
                 JOIN course c ON c.id = m.course_id
                 WHERE m.id = ?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL",
                [material_id.as_str()],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
        {
            Ok(row) => row,
            Err(_) => {
                return build_ks_material_error_response(
                    Some(cors_origin),
                    500,
                    "Failed to query material",
                );
            }
        }
    };

    let Some((raw_file_path, kind)) = record else {
        return build_ks_material_error_response(Some(cors_origin), 404, "Material not found");
    };

    let canonical_path = match resolve_confined_material_path(&state.data_dir, &raw_file_path) {
        Ok(path) => path,
        Err((code, msg)) => return build_ks_material_error_response(Some(cors_origin), code, msg),
    };

    let content_type = content_type_for_material(&kind, &canonical_path);

    let mut file = match std::fs::File::open(&canonical_path) {
        Ok(f) => f,
        Err(_) => {
            return build_ks_material_error_response(
                Some(cors_origin),
                404,
                "Material file unavailable",
            );
        }
    };
    let meta = match file.metadata() {
        Ok(m) => m,
        Err(_) => {
            return build_ks_material_error_response(
                Some(cors_origin),
                500,
                "Failed to read material metadata",
            );
        }
    };
    if !meta.is_file() {
        return build_ks_material_error_response(
            Some(cors_origin),
            403,
            "Material path is not a regular file",
        );
    }
    let total_len = meta.len();
    if total_len == 0 {
        return build_ks_material_error_response(Some(cors_origin), 404, "Material file is empty");
    }

    let is_head = req.method() == tauri::http::Method::HEAD;
    let range_header = req
        .headers()
        .get("range")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    if let Some(raw_range) = range_header {
        let (start, end) = match parse_http_range_header(&raw_range) {
            ParsedByteRange::FromTo(s, end_opt) => {
                if s >= total_len {
                    return tauri::http::Response::builder()
                        .status(416)
                        .header("Accept-Ranges", "bytes")
                        .header("Content-Range", format!("bytes */{total_len}"))
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Cache-Control", "no-store")
                        .header("Access-Control-Allow-Origin", cors_origin)
                        .header(
                            "Access-Control-Expose-Headers",
                            "Accept-Ranges, Content-Range, Content-Length",
                        )
                        .header("Vary", "Origin")
                        .body(Vec::new())
                        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
                }
                let clamped_end = end_opt
                    .unwrap_or(total_len - 1)
                    .min(total_len - 1)
                    .min(s.saturating_add(KS_MATERIAL_MAX_RANGE_CHUNK - 1));
                (s, clamped_end)
            }
            ParsedByteRange::Suffix(suffix_len) => {
                let actual = suffix_len.min(total_len).min(KS_MATERIAL_MAX_RANGE_CHUNK);
                let s = total_len.saturating_sub(actual);
                (s, total_len - 1)
            }
            ParsedByteRange::Invalid => {
                return tauri::http::Response::builder()
                    .status(416)
                    .header("Accept-Ranges", "bytes")
                    .header("Content-Range", format!("bytes */{total_len}"))
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Cache-Control", "no-store")
                    .header("Access-Control-Allow-Origin", cors_origin)
                    .header(
                        "Access-Control-Expose-Headers",
                        "Accept-Ranges, Content-Range, Content-Length",
                    )
                    .header("Vary", "Origin")
                    .body(Vec::new())
                    .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
            }
        };

        let slice_len = end - start + 1;
        let mut buf = Vec::new();
        if !is_head {
            if file.seek(SeekFrom::Start(start)).is_err() {
                return build_ks_material_error_response(
                    Some(cors_origin),
                    500,
                    "Failed to seek material file",
                );
            }
            buf.reserve(slice_len as usize);
            if file.take(slice_len).read_to_end(&mut buf).is_err() {
                return build_ks_material_error_response(
                    Some(cors_origin),
                    500,
                    "Failed to read material range",
                );
            }
        }

        return tauri::http::Response::builder()
            .status(206)
            .header("Content-Type", content_type)
            .header("Accept-Ranges", "bytes")
            .header("Content-Range", format!("bytes {start}-{end}/{total_len}"))
            .header("Content-Length", slice_len.to_string())
            .header("X-Content-Type-Options", "nosniff")
            .header("Cache-Control", "no-store")
            .header("Access-Control-Allow-Origin", cors_origin)
            .header("Vary", "Origin")
            .header(
                "Access-Control-Expose-Headers",
                "Accept-Ranges, Content-Range, Content-Length",
            )
            .body(buf)
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    if !is_head && total_len > KS_MATERIAL_MAX_UNRANGED_BYTES {
        return build_ks_material_error_response(
            Some(cors_origin),
            413,
            "Material file exceeds maximum size for unranged request",
        );
    }

    let mut buf = Vec::new();
    if !is_head {
        buf.reserve(total_len as usize);
        if file
            .take(KS_MATERIAL_MAX_UNRANGED_BYTES)
            .read_to_end(&mut buf)
            .is_err()
        {
            return build_ks_material_error_response(
                Some(cors_origin),
                500,
                "Failed to read material file",
            );
        }
    }

    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", content_type)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", total_len.to_string())
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Access-Control-Allow-Origin", cors_origin)
        .header("Vary", "Origin")
        .header(
            "Access-Control-Expose-Headers",
            "Accept-Ranges, Content-Range, Content-Length",
        )
        .body(buf)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use tempfile::tempdir;

    use super::*;
    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::materials::course_create;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;

    fn make_test_state(conn: Connection, data_dir: PathBuf) -> AppState {
        let http = crate::http_client();
        AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.3.0".to_string(),
        }
    }

    fn seed_material(conn: &Connection, id: &str, file_path: &Path, deleted_at: Option<i64>) {
        let now = now_millis();
        let course = course_create(conn, "Linear Algebra", None).unwrap();
        conn.execute(
            "INSERT INTO material (
                id, course_id, kind, title, file_path, sha256, page_count, parse_status,
                created_at, updated_at, deleted_at
             ) VALUES (?1, ?2, 'pdf', 'Lecture.pdf', ?3, ?4, 10, 'ready', ?5, ?5, ?6)",
            params![
                id,
                course.id,
                file_path.to_string_lossy().as_ref(),
                format!("sha-{id}"),
                now,
                deleted_at
            ],
        )
        .unwrap();
    }

    #[test]
    fn annotation_color_persists_custom_rgb_on_create_and_update() {
        let conn = open_memory().unwrap();
        seed_material(&conn, "m1", Path::new("m1.pdf"), None);
        let created = create_annotation(
            &conn,
            MaterialAnnotationCreateInput {
                material_id: "m1".into(),
                page: 1,
                kind: AnnotationKind::Highlight,
                color: Some(" #0aB9F2 ".into()),
                quote_text: Some("Linear map".into()),
                note_text: None,
                rects_json: None,
            },
        )
        .unwrap();
        assert_eq!(created.color, "#0ab9f2");

        let edit = |color: Option<&str>| {
            update_annotation(
                &conn,
                MaterialAnnotationUpdateInput {
                    id: created.id.clone(),
                    color: color.map(str::to_owned),
                    quote_text: None,
                    note_text: Some("Review".into()),
                    rects_json: None,
                    page: None,
                },
            )
        };
        assert_eq!(edit(None).unwrap().color, "#0ab9f2");
        assert_eq!(edit(Some("ROSE")).unwrap().color, "rose");
        assert_eq!(edit(Some("#ABC123")).unwrap().color, "#abc123");
        assert_eq!(edit(Some("#ABCG23")).unwrap_err().code, "invalid_input");
        assert_eq!(list_annotations(&conn, "m1").unwrap()[0].color, "#abc123");
    }

    #[test]
    fn annotation_color_rejects_non_rgb_and_unknown_names() {
        for invalid in [
            "#abc",
            "#abcd",
            "#abcde",
            "#11223344",
            "112233",
            "#12345g",
            "#ab cd1",
            "#+12345",
            "rgb(1,2,3)",
            "transparent",
            "red",
            "",
            "  ",
        ] {
            assert_eq!(
                normalize_color(Some(invalid)).unwrap_err().code,
                "invalid_input",
                "{invalid:?}"
            );
        }
    }

    #[test]
    fn annotation_crud_validation_and_sorting() {
        let dir = tempdir().unwrap();
        let pdf_path = dir.path().join("materials").join("m1.pdf");
        std::fs::create_dir_all(pdf_path.parent().unwrap()).unwrap();
        std::fs::write(&pdf_path, b"%PDF-1.4 demo").unwrap();

        let conn = open_memory().unwrap();
        seed_material(&conn, "m1", &pdf_path, None);
        seed_material(&conn, "m_del", &pdf_path, Some(now_millis()));

        // Reject missing & soft-deleted material
        assert_eq!(
            list_annotations(&conn, "missing").unwrap_err().code,
            "material_not_found"
        );
        assert_eq!(
            list_annotations(&conn, "m_del").unwrap_err().code,
            "material_not_found"
        );

        // Reject invalid inputs
        assert_eq!(
            create_annotation(
                &conn,
                MaterialAnnotationCreateInput {
                    material_id: "m1".to_string(),
                    page: 0,
                    kind: AnnotationKind::Bookmark,
                    color: None,
                    quote_text: None,
                    note_text: None,
                    rects_json: None,
                },
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
        assert_eq!(
            create_annotation(
                &conn,
                MaterialAnnotationCreateInput {
                    material_id: "m1".to_string(),
                    page: 2,
                    kind: AnnotationKind::Highlight,
                    color: Some("purple".to_string()),
                    quote_text: Some("Theorem 1".to_string()),
                    note_text: None,
                    rects_json: None,
                },
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );
        assert_eq!(
            create_annotation(
                &conn,
                MaterialAnnotationCreateInput {
                    material_id: "m1".to_string(),
                    page: 2,
                    kind: AnnotationKind::Highlight,
                    color: Some("sky".to_string()),
                    quote_text: Some("Out of bounds".to_string()),
                    note_text: None,
                    rects_json: Some(r#"[{"x":0.5,"y":0.5,"width":0.8,"height":0.1}]"#.to_string()),
                },
            )
            .unwrap_err()
            .code,
            "invalid_input"
        );

        // Create highlight on page 5, bookmark on page 2, note on page 2
        let hl = create_annotation(
            &conn,
            MaterialAnnotationCreateInput {
                material_id: "m1".to_string(),
                page: 5,
                kind: AnnotationKind::Highlight,
                color: Some("EMERALD".to_string()),
                quote_text: Some("  Eigenvalues are invariant under similarity.  ".to_string()),
                note_text: Some("Remember proof".to_string()),
                rects_json: Some(r#"[{"x":0.1,"y":0.2,"width":0.4,"height":0.03}]"#.to_string()),
            },
        )
        .unwrap();
        assert_eq!(hl.color, "emerald");
        assert_eq!(hl.quote_text, "Eigenvalues are invariant under similarity.");
        assert_eq!(hl.note_text, "Remember proof");
        assert!(hl.rects_json.is_some());

        let bm = create_annotation(
            &conn,
            MaterialAnnotationCreateInput {
                material_id: "m1".to_string(),
                page: 2,
                kind: AnnotationKind::Bookmark,
                color: None,
                quote_text: None,
                note_text: None,
                rects_json: None,
            },
        )
        .unwrap();
        assert_eq!(bm.color, "amber");
        assert_eq!(bm.kind, AnnotationKind::Bookmark);

        // Tuple rect format is accepted and normalized to object JSON
        let note = create_annotation(
            &conn,
            MaterialAnnotationCreateInput {
                material_id: "m1".to_string(),
                page: 2,
                kind: AnnotationKind::Note,
                color: Some("rose".to_string()),
                quote_text: None,
                note_text: Some("Key derivation step".to_string()),
                rects_json: Some(r#"[[0.1, 0.2, 0.5, 0.3]]"#.to_string()),
            },
        )
        .unwrap();
        let parsed_rects: Vec<NormalizedRect> =
            serde_json::from_str(note.rects_json.as_deref().unwrap()).unwrap();
        assert_eq!(parsed_rects.len(), 1);
        assert!((parsed_rects[0].width - 0.4).abs() < 1e-6);

        // Listed ordered by page ASC, created_at ASC
        let listed = list_annotations(&conn, "m1").unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].page, 2);
        assert_eq!(listed[1].page, 2);
        assert_eq!(listed[2].page, 5);

        // Update color & note_text
        let updated = update_annotation(
            &conn,
            MaterialAnnotationUpdateInput {
                id: hl.id.clone(),
                color: Some("sky".to_string()),
                quote_text: None,
                note_text: Some("Updated margin note".to_string()),
                rects_json: None,
                page: None,
            },
        )
        .unwrap();
        assert_eq!(updated.color, "sky");
        assert_eq!(updated.note_text, "Updated margin note");
        assert_eq!(updated.quote_text, hl.quote_text);
        assert_eq!(updated.rects_json, hl.rects_json);

        // Delete
        assert!(delete_annotation(&conn, &bm.id).unwrap());
        assert!(!delete_annotation(&conn, &bm.id).unwrap());
        assert_eq!(list_annotations(&conn, "m1").unwrap().len(), 2);
    }

    #[test]
    fn drawings_round_trip_and_keep_geometry_on_note_edits() {
        let conn = open_memory().unwrap();
        seed_material(&conn, "m1", Path::new("m1.pdf"), None);
        for (tool, width, count) in [
            ("pen", 1, 1),
            ("marker", 2, MAX_DRAWING_POINTS),
            ("line", 3, 2),
            ("arrow", 1, 2),
            ("rect", 2, 2),
            ("ellipse", 3, 2),
            ("text", 1, 1),
        ] {
            let mut points = vec![[0.0, 1.0]; count];
            points[0] = [1.0, 0.0];
            let json =
                serde_json::json!({"v":1, "tool":tool, "width":width, "points":points}).to_string();
            let is_text = tool == "text";
            let created = create_annotation(
                &conn,
                MaterialAnnotationCreateInput {
                    material_id: "m1".into(),
                    page: 1,
                    kind: if is_text {
                        AnnotationKind::Note
                    } else {
                        AnnotationKind::Highlight
                    },
                    color: None,
                    quote_text: None,
                    note_text: is_text.then(|| "Original".into()),
                    rects_json: Some(json.clone()),
                },
            )
            .unwrap();
            assert_eq!(created.rects_json.as_ref(), Some(&json));
            let updated = update_annotation(
                &conn,
                MaterialAnnotationUpdateInput {
                    id: created.id,
                    color: None,
                    quote_text: None,
                    note_text: Some("  Edited  ".into()),
                    rects_json: None,
                    page: None,
                },
            )
            .unwrap();
            assert_eq!(updated.note_text, "Edited");
            assert_eq!(updated.rects_json.as_ref(), Some(&json));
        }
        assert_eq!(list_annotations(&conn, "m1").unwrap().len(), 7);
    }

    #[test]
    fn drawing_kind_and_effective_note_are_checked_before_writing() {
        use AnnotationKind::{Bookmark, Highlight, Note};
        let conn = open_memory().unwrap();
        seed_material(&conn, "m1", Path::new("m1.pdf"), None);
        let text = r#"{"v":1,"tool":"text","width":1,"points":[[0,1]]}"#;
        let pen = r#"{"v":1,"tool":"pen","width":2,"points":[[1,0]]}"#;
        let create = |kind, json: &str, note: &str| {
            create_annotation(
                &conn,
                MaterialAnnotationCreateInput {
                    material_id: "m1".into(),
                    page: 1,
                    kind,
                    color: None,
                    quote_text: Some("Quoted passage".into()),
                    note_text: Some(note.into()),
                    rects_json: Some(json.into()),
                },
            )
        };
        for (kind, json, note) in [
            (Note, text, "  "),
            (Highlight, text, "A"),
            (Bookmark, text, "A"),
            (Note, pen, "A"),
            (Bookmark, pen, "A"),
        ] {
            assert_eq!(create(kind, json, note).unwrap_err().code, "invalid_input");
        }
        let max_text = "\u{5b57}".repeat(MAX_ANNOTATION_TEXT_LEN);
        let created = create(Note, text, &max_text).unwrap();
        let update = |json: Option<&str>, note: Option<&str>| {
            update_annotation(
                &conn,
                MaterialAnnotationUpdateInput {
                    id: created.id.clone(),
                    color: None,
                    quote_text: None,
                    note_text: note.map(str::to_owned),
                    rects_json: json.map(str::to_owned),
                    page: None,
                },
            )
        };
        assert_eq!(update(None, Some("\n ")).unwrap_err().code, "invalid_input");
        assert_eq!(
            update(None, Some(&format!("{max_text}a")))
                .unwrap_err()
                .code,
            "invalid_input"
        );
        assert_eq!(update(Some(pen), None).unwrap_err().code, "invalid_input");
        assert_eq!(update(Some("{}"), None).unwrap_err().code, "invalid_input");
        assert_eq!(
            list_annotations(&conn, "m1").unwrap(),
            vec![created.clone()]
        );
        let moved = r#"{"v":1,"tool":"text","width":3,"points":[[0.3,0.2]]}"#;
        let updated = update(Some(moved), None).unwrap();
        assert_eq!(updated.rects_json.as_deref(), Some(moved));
        assert_eq!(updated.note_text, max_text);
    }

    #[test]
    fn drawings_reject_invalid_fields_points_and_counts() {
        use AnnotationKind::{Highlight, Note};
        for raw in [
            r#"{"v":1,"tool":"pen","width":1,"points":[[0,1]],"extra":1}"#,
            r#"{"v":1,"v":1,"tool":"pen","width":1,"points":[[0,1]]}"#,
            r#"{"tool":"pen","width":1,"points":[[0,1]]}"#,
            r#"{"v":2,"tool":"pen","width":1,"points":[[0,1]]}"#,
            r#"{"v":1,"tool":"Pen","width":1,"points":[[0,1]]}"#,
            r#"{"v":1,"tool":"pen","width":0,"points":[[0,1]]}"#,
            r#"{"v":1,"tool":"pen","width":4,"points":[[0,1]]}"#,
            r#"{"v":1,"tool":"pen","width":"1","points":[[0,1]]}"#,
            r#"{"v":1,"tool":"pen","width":1.5,"points":[[0,1]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[[0]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[[0,1,2]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[[-0.0001,0]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[[0,1.0001]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[[0,1e999]]}"#,
            r#"{"v":1,"tool":"pen","width":1,"points":[["0",1]]}"#,
        ] {
            assert_eq!(
                validate_drawing(raw, Highlight, "").unwrap_err().code,
                "invalid_input",
                "{raw}"
            );
        }
        for (tool, count) in [
            ("pen", 0),
            ("marker", MAX_DRAWING_POINTS + 1),
            ("line", 1),
            ("arrow", 3),
            ("rect", 1),
            ("ellipse", 3),
            ("text", 2),
        ] {
            let points = vec![[0, 0]; count];
            let raw = serde_json::json!({"v":1,"tool":tool,"width":1,"points":points}).to_string();
            let kind = if tool == "text" { Note } else { Highlight };
            assert_eq!(
                validate_drawing(&raw, kind, "A").unwrap_err().code,
                "invalid_input",
                "{tool}"
            );
        }
    }

    #[test]
    fn ks_material_uri_parser_accepts_valid_and_rejects_traversal() {
        assert_eq!(
            parse_ks_material_uri("ks-material://localhost/file/mat-123"),
            Some("mat-123".to_string())
        );
        assert_eq!(
            parse_ks_material_uri("http://ks-material.localhost/file/mat%2D456?v=1#p=2"),
            Some("mat-456".to_string())
        );
        assert_eq!(
            parse_ks_material_uri("ks-material://file/mat_789"),
            Some("mat_789".to_string())
        );
        assert_eq!(parse_ks_material_uri("ks-material://localhost/file/.."), None);
        assert_eq!(
            parse_ks_material_uri("ks-material://localhost/file/..%2Fsecret"),
            None
        );
        assert_eq!(
            parse_ks_material_uri("ks-material://localhost/other/mat-1"),
            None
        );
        assert_eq!(parse_ks_material_uri("ks-material://localhost/file/"), None);
    }

    #[test]
    fn ks_material_http_206_range_streaming_and_security_guards() {
        let dir = tempdir().unwrap();
        let outside_dir = tempdir().unwrap();
        let materials_dir = dir.path().join("materials");
        std::fs::create_dir_all(&materials_dir).unwrap();

        let payload = b"%PDF-1.7\n0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ\n%%EOF\n";
        let inside_pdf = materials_dir.join("inside.pdf");
        std::fs::write(&inside_pdf, payload).unwrap();

        let outside_pdf = outside_dir.path().join("secret.pdf");
        std::fs::write(&outside_pdf, b"%PDF-1.7 SECRET").unwrap();

        let data_root_db = dir.path().join("knowstar.db");
        std::fs::write(&data_root_db, b"SQLite format 3\0secret").unwrap();

        let subdir = materials_dir.join("folder_not_file");
        std::fs::create_dir_all(&subdir).unwrap();

        let conn = open_memory().unwrap();
        seed_material(&conn, "m_ok", &inside_pdf, None);
        seed_material(&conn, "m_deleted", &inside_pdf, Some(now_millis()));
        seed_material(&conn, "m_escape", &outside_pdf, None);
        seed_material(&conn, "m_data_root_db", &data_root_db, None);
        seed_material(&conn, "m_dir", &subdir, None);

        // Also seed symlink test if OS allows creating symlinks
        let symlink_path = materials_dir.join("sym_escape.pdf");
        #[cfg(unix)]
        let symlink_created = std::os::unix::fs::symlink(&outside_pdf, &symlink_path).is_ok();
        #[cfg(windows)]
        let symlink_created = std::os::windows::fs::symlink_file(&outside_pdf, &symlink_path).is_ok();
        if symlink_created {
            seed_material(&conn, "m_sym", &symlink_path, None);
        }

        let state = make_test_state(conn, dir.path().to_path_buf());

        // 1. Valid 206 Partial Content byte range
        let req_range = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "http://tauri.localhost")
            .header("Range", "bytes=0-8")
            .body(Vec::new())
            .unwrap();
        let resp_range = handle_ks_material_request(&state, &req_range);
        assert_eq!(resp_range.status().as_u16(), 206);
        assert_eq!(
            resp_range.headers().get("content-type").unwrap().to_str().unwrap(),
            "application/pdf"
        );
        assert_eq!(
            resp_range.headers().get("accept-ranges").unwrap().to_str().unwrap(),
            "bytes"
        );
        assert_eq!(
            resp_range.headers().get("content-range").unwrap().to_str().unwrap(),
            format!("bytes 0-8/{}", payload.len())
        );
        assert_eq!(
            resp_range.headers().get("content-length").unwrap().to_str().unwrap(),
            "9"
        );
        assert_eq!(resp_range.body().as_slice(), &payload[0..9]);

        // 2. Suffix range
        let req_suffix = tauri::http::Request::builder()
            .method("GET")
            .uri("ks-material://localhost/file/m_ok")
            .header("Origin", "tauri://localhost")
            .header("Range", "bytes=-6")
            .body(Vec::new())
            .unwrap();
        let resp_suffix = handle_ks_material_request(&state, &req_suffix);
        assert_eq!(resp_suffix.status().as_u16(), 206);
        assert_eq!(resp_suffix.body().as_slice(), &payload[payload.len() - 6..]);

        // 3. HEAD request returns headers with empty body
        let req_head = tauri::http::Request::builder()
            .method("HEAD")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        let resp_head = handle_ks_material_request(&state, &req_head);
        assert_eq!(resp_head.status().as_u16(), 200);
        assert!(resp_head.body().is_empty());
        assert_eq!(
            resp_head.headers().get("content-length").unwrap().to_str().unwrap(),
            payload.len().to_string()
        );

        // 4. Full unranged GET returns 200
        let req_full = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "http://localhost:1420")
            .body(Vec::new())
            .unwrap();
        let resp_full = handle_ks_material_request(&state, &req_full);
        assert_eq!(resp_full.status().as_u16(), 200);
        assert_eq!(resp_full.body().as_slice(), payload);

        // 5. Invalid / out-of-bounds / inverted Range headers -> 416
        for bad_range in [
            "bytes=999999-",
            "bytes=20-10",
            "bytes=-0",
            "bytes=abc-def",
            "items=0-5",
            "bytes=0-1, 2-3",
        ] {
            let req_bad = tauri::http::Request::builder()
                .method("GET")
                .uri("http://ks-material.localhost/file/m_ok")
                .header("Origin", "http://tauri.localhost")
                .header("Range", bad_range)
                .body(Vec::new())
                .unwrap();
            let resp_bad = handle_ks_material_request(&state, &req_bad);
            assert_eq!(
                resp_bad.status().as_u16(),
                416,
                "Expected 416 for Range: {bad_range}"
            );
            assert_eq!(
                resp_bad.headers().get("content-range").unwrap().to_str().unwrap(),
                format!("bytes */{}", payload.len())
            );
        }

        // 6. Disallowed origin -> 403
        let req_evil_origin = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "https://evil.example.com")
            .body(Vec::new())
            .unwrap();
        let resp_evil = handle_ks_material_request(&state, &req_evil_origin);
        assert_eq!(resp_evil.status().as_u16(), 403);
        assert!(resp_evil.headers().get("access-control-allow-origin").is_none());

        // 7. Soft-deleted material -> 404
        let req_deleted = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_deleted")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(handle_ks_material_request(&state, &req_deleted).status().as_u16(), 404);

        // 8. Path escaping materials directory (outside data_dir OR directly under data_dir like knowstar.db) -> 403
        let req_escape = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_escape")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(handle_ks_material_request(&state, &req_escape).status().as_u16(), 403);

        let req_data_root_db = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_data_root_db")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(
            handle_ks_material_request(&state, &req_data_root_db)
                .status()
                .as_u16(),
            403
        );

        // 9. Directory instead of regular file -> 403
        let req_dir = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_dir")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(handle_ks_material_request(&state, &req_dir).status().as_u16(), 403);

        // 10. Symlink escape -> 403
        if symlink_created {
            let req_sym = tauri::http::Request::builder()
                .method("GET")
                .uri("http://ks-material.localhost/file/m_sym")
                .header("Origin", "http://tauri.localhost")
                .body(Vec::new())
                .unwrap();
            assert_eq!(handle_ks_material_request(&state, &req_sym).status().as_u16(), 403);
        }

        // 11. OPTIONS preflight -> 204 & POST -> 405
        let req_opt = tauri::http::Request::builder()
            .method("OPTIONS")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(handle_ks_material_request(&state, &req_opt).status().as_u16(), 204);

        let req_post = tauri::http::Request::builder()
            .method("POST")
            .uri("http://ks-material.localhost/file/m_ok")
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        assert_eq!(handle_ks_material_request(&state, &req_post).status().as_u16(), 405);
    }

    #[test]
    fn ks_material_and_annotations_read_use_wal_read_pool_without_blocking_on_writer() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("knowstar.db");
        let materials_dir = dir.path().join("materials");
        std::fs::create_dir_all(&materials_dir).unwrap();

        let payload = b"%PDF-1.7\nWAL-READ-POOL-STREAMING-TEST\n%%EOF\n";
        let pdf_path = materials_dir.join("wal_test.pdf");
        std::fs::write(&pdf_path, payload).unwrap();

        let conn = crate::db::open_db(&db_path).unwrap();
        seed_material(&conn, "m_wal", &pdf_path, None);
        create_annotation(
            &conn,
            MaterialAnnotationCreateInput {
                material_id: "m_wal".to_string(),
                page: 1,
                kind: AnnotationKind::Bookmark,
                color: None,
                quote_text: None,
                note_text: Some("WAL read test".to_string()),
                rects_json: None,
            },
        )
        .unwrap();

        let state = make_test_state(conn, dir.path().to_path_buf());
        state.init_read_pool(&db_path).unwrap();
        assert!(state.has_read_pool());

        // Hold the writer mutex while serving both ks-material Range requests and annotation reads.
        let _writer_guard = state.db.lock().unwrap();

        let read_conn = state.db_read().unwrap();
        let anns = list_annotations(&read_conn, "m_wal").unwrap();
        assert_eq!(anns.len(), 1);
        assert_eq!(anns[0].note_text, "WAL read test");
        drop(read_conn);

        let req = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-material.localhost/file/m_wal")
            .header("Origin", "http://tauri.localhost")
            .header("Range", "bytes=0-7")
            .body(Vec::new())
            .unwrap();
        let resp = handle_ks_material_request(&state, &req);
        assert_eq!(resp.status().as_u16(), 206);
        assert_eq!(resp.body().as_slice(), &payload[0..8]);
    }
}
