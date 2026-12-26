use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::settings::db_main_file_path;
use crate::state::AppState;

const APPEARANCE_KEY: &str = "appearance";
pub(crate) const WALLPAPERS_KEY: &str = "wallpapers";
const DEFAULT_BUILTIN_WALLPAPER_ID: &str = "aurora-indigo";
pub const MAX_WALLPAPER_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_VIDEO_WALLPAPER_BYTES: u64 = 150 * 1024 * 1024;
const MAX_WORKSHOP_PROJECT_JSON_BYTES: u64 = 512 * 1024;
const MAX_WORKSHOP_VDF_BYTES: u64 = 1024 * 1024;
const MAX_WORKSHOP_SCAN_ITEMS: usize = 500;
const KS_MEDIA_MAX_RANGE_CHUNK: u64 = 2 * 1024 * 1024;
const KS_MEDIA_ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
    "ks-media://localhost",
    "http://ks-media.localhost",
    "https://ks-media.localhost",
];

static APPEARANCE_CACHE: OnceLock<Mutex<HashMap<String, AppearanceSettings>>> = OnceLock::new();

pub(crate) fn invalidate_appearance_cache(conn: &Connection) {
    if let Ok(mut cache) = appearance_cache().lock() {
        cache.remove(&db_main_file_path(conn));
    }
}

pub(crate) fn clear_all_appearance_caches() {
    if let Ok(mut cache) = appearance_cache().lock() {
        cache.clear();
    }
}

fn appearance_cache() -> &'static Mutex<HashMap<String, AppearanceSettings>> {
    APPEARANCE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePresetId {
    #[default]
    #[serde(rename = "ios26-frost")]
    Ios26Frost,
    #[serde(rename = "midnight-aurora")]
    MidnightAurora,
    #[serde(rename = "warm-parchment")]
    WarmParchment,
    #[serde(rename = "ocean-glass")]
    OceanGlass,
    #[serde(rename = "nebula-amethyst")]
    NebulaAmethyst,
    #[serde(rename = "pure-minimal")]
    PureMinimal,
    #[serde(rename = "custom")]
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WallpaperKind {
    #[serde(rename = "none")]
    None,
    #[default]
    #[serde(rename = "builtin")]
    Builtin,
    #[serde(rename = "local")]
    Local,
    #[serde(rename = "workshop")]
    Workshop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WallpaperMediaKind {
    #[default]
    #[serde(rename = "image")]
    Image,
    #[serde(rename = "video")]
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WallpaperFit {
    #[default]
    #[serde(rename = "cover")]
    Cover,
    #[serde(rename = "contain")]
    Contain,
    #[serde(rename = "fill")]
    Fill,
}

fn default_true() -> bool {
    true
}

fn default_playback_rate() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub theme_preset: ThemePresetId,
    pub wallpaper_kind: WallpaperKind,
    pub wallpaper_id: Option<String>,
    pub wallpaper_fit: WallpaperFit,
    pub glass_opacity: f64,
    pub glass_blur_px: f64,
    pub glass_saturate_pct: f64,
    pub wallpaper_dim: f64,
    pub wallpaper_blur_px: f64,
    pub accent_color: Option<String>,
    pub high_contrast_text: bool,
    pub reduced_transparency: bool,
    #[serde(default)]
    pub workshop_custom_dir: Option<String>,
    #[serde(default = "default_true")]
    pub wallpaper_video_muted: bool,
    #[serde(default = "default_playback_rate")]
    pub wallpaper_playback_rate: f64,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme_preset: ThemePresetId::Ios26Frost,
            wallpaper_kind: WallpaperKind::Builtin,
            wallpaper_id: Some(DEFAULT_BUILTIN_WALLPAPER_ID.to_string()),
            wallpaper_fit: WallpaperFit::Cover,
            glass_opacity: 0.72,
            glass_blur_px: 20.0,
            glass_saturate_pct: 160.0,
            wallpaper_dim: 0.22,
            wallpaper_blur_px: 0.0,
            accent_color: None,
            high_contrast_text: true,
            reduced_transparency: false,
            workshop_custom_dir: None,
            wallpaper_video_muted: true,
            wallpaper_playback_rate: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperRecord {
    pub id: String,
    pub name: String,
    pub file_path: String,
    pub mime: String,
    #[serde(default)]
    pub media_kind: WallpaperMediaKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bytes_size: u64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkshopItemType {
    Video,
    Scene,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkshopPlaybackMode {
    NativeVideo,
    PreviewAmbientFallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopWallpaperItem {
    pub id: String,
    pub title: String,
    pub item_type: WorkshopItemType,
    pub playback_mode: WorkshopPlaybackMode,
    pub file: Option<String>,
    pub preview: Option<String>,
    pub preview_path: Option<String>,
    pub has_preview: bool,
    pub content_rating: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperEngineScanResult {
    pub detected_dirs: Vec<String>,
    pub items: Vec<WorkshopWallpaperItem>,
}

fn clamp_finite(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn normalize_accent_color(raw: Option<&str>) -> AppResult<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let bytes = trimmed.as_bytes();
    if bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..].iter().all(|b| b.is_ascii_hexdigit())
    {
        Ok(Some(trimmed.to_ascii_lowercase()))
    } else {
        Err(AppError::invalid_input(format!(
            "Invalid accentColor hex string: {trimmed}"
        )))
    }
}

pub fn normalize_appearance(input: &AppearanceSettings) -> AppResult<AppearanceSettings> {
    let defaults = AppearanceSettings::default();
    let wallpaper_id = input
        .wallpaper_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let normalized_id = match input.wallpaper_kind {
        WallpaperKind::None => None,
        WallpaperKind::Builtin => {
            Some(wallpaper_id.unwrap_or_else(|| DEFAULT_BUILTIN_WALLPAPER_ID.to_string()))
        }
        WallpaperKind::Local | WallpaperKind::Workshop => wallpaper_id,
    };

    let workshop_custom_dir = input
        .workshop_custom_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    Ok(AppearanceSettings {
        theme_preset: input.theme_preset,
        wallpaper_kind: input.wallpaper_kind,
        wallpaper_id: normalized_id,
        wallpaper_fit: input.wallpaper_fit,
        glass_opacity: clamp_finite(input.glass_opacity, 0.35, 0.96, defaults.glass_opacity),
        glass_blur_px: clamp_finite(input.glass_blur_px, 0.0, 40.0, defaults.glass_blur_px),
        glass_saturate_pct: clamp_finite(
            input.glass_saturate_pct,
            100.0,
            220.0,
            defaults.glass_saturate_pct,
        ),
        wallpaper_dim: clamp_finite(input.wallpaper_dim, 0.0, 0.75, defaults.wallpaper_dim),
        wallpaper_blur_px: clamp_finite(
            input.wallpaper_blur_px,
            0.0,
            24.0,
            defaults.wallpaper_blur_px,
        ),
        accent_color: normalize_accent_color(input.accent_color.as_deref())?,
        high_contrast_text: input.high_contrast_text,
        reduced_transparency: input.reduced_transparency,
        workshop_custom_dir,
        wallpaper_video_muted: input.wallpaper_video_muted,
        wallpaper_playback_rate: clamp_finite(
            input.wallpaper_playback_rate,
            0.5,
            1.5,
            defaults.wallpaper_playback_rate,
        ),
    })
}

pub fn get_appearance(conn: &Connection) -> AppResult<AppearanceSettings> {
    let db_path = db_main_file_path(conn);
    if !db_path.is_empty()
        && let Ok(cache) = appearance_cache().lock()
        && let Some(cached) = cache.get(&db_path)
    {
        return Ok(cached.clone());
    }

    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [APPEARANCE_KEY],
            |row| row.get(0),
        )
        .optional()?;

    let parsed = match raw {
        Some(json) => {
            let decoded: AppearanceSettings = serde_json::from_str(&json)?;
            normalize_appearance(&decoded).unwrap_or_default()
        }
        None => AppearanceSettings::default(),
    };

    if !db_path.is_empty()
        && let Ok(mut cache) = appearance_cache().lock()
    {
        cache.insert(db_path, parsed.clone());
    }

    Ok(parsed)
}

pub fn set_appearance(
    conn: &Connection,
    input: &AppearanceSettings,
) -> AppResult<AppearanceSettings> {
    let normalized = normalize_appearance(input)?;
    let json = serde_json::to_string(&normalized)?;
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![APPEARANCE_KEY, json, now],
    )?;

    let db_path = db_main_file_path(conn);
    if !db_path.is_empty()
        && let Ok(mut cache) = appearance_cache().lock()
    {
        cache.insert(db_path, normalized.clone());
    }

    Ok(normalized)
}

fn load_wallpaper_records(conn: &Connection) -> AppResult<Vec<WallpaperRecord>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key = ?1",
            [WALLPAPERS_KEY],
            |row| row.get(0),
        )
        .optional()?;
    match raw {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(Vec::new()),
    }
}

fn save_wallpaper_records(conn: &Connection, records: &[WallpaperRecord]) -> AppResult<()> {
    let json = serde_json::to_string(records)?;
    let now = now_millis();
    conn.execute(
        "INSERT INTO kv (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![WALLPAPERS_KEY, json, now],
    )?;
    Ok(())
}

pub fn wallpaper_list(conn: &Connection) -> AppResult<Vec<WallpaperRecord>> {
    let records = load_wallpaper_records(conn)?;
    let total_before = records.len();
    let existing: Vec<WallpaperRecord> = records
        .into_iter()
        .filter(|rec| Path::new(&rec.file_path).is_file())
        .collect();
    if existing.len() != total_before {
        save_wallpaper_records(conn, &existing)?;
    }
    Ok(existing)
}

pub fn wallpaper_list_from_state(state: &AppState) -> AppResult<Vec<WallpaperRecord>> {
    let records = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        load_wallpaper_records(&conn)?
    };
    let total_before = records.len();
    let existing: Vec<WallpaperRecord> = records
        .into_iter()
        .filter(|rec| Path::new(&rec.file_path).is_file())
        .collect();
    if existing.len() != total_before {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let latest = load_wallpaper_records(&conn)?;
        let existing_ids: HashSet<&str> = existing.iter().map(|r| r.id.as_str()).collect();
        let pruned: Vec<WallpaperRecord> = latest
            .into_iter()
            .filter(|rec| existing_ids.contains(rec.id.as_str()) || Path::new(&rec.file_path).is_file())
            .collect();
        save_wallpaper_records(&conn, &pruned)?;
        return Ok(pruned);
    }
    Ok(existing)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RasterFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Avif,
}

impl RasterFormat {
    fn from_extension(ext: &str) -> AppResult<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            "gif" => Ok(Self::Gif),
            "avif" => Ok(Self::Avif),
            "svg" | "svgz" => Err(AppError::unsupported_format(
                "SVG wallpapers are rejected for security; use PNG, JPG, WebP, GIF, or AVIF",
            )),
            other => Err(AppError::unsupported_format(format!(
                "Unsupported wallpaper image format: {other}"
            ))),
        }
    }

    fn canonical_ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Avif => "avif",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
            Self::Avif => "image/avif",
        }
    }

    fn matches_magic(self, bytes: &[u8]) -> bool {
        match self {
            Self::Png => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
            Self::Jpeg => bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF,
            Self::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
            Self::Webp => {
                bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
            }
            Self::Avif => {
                if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
                    return false;
                }
                let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
                let end = box_size.min(bytes.len());
                if end < 12 {
                    return false;
                }
                let major = &bytes[8..12];
                if major == b"avif" || major == b"avis" {
                    return true;
                }
                let mut pos = 16;
                while pos + 4 <= end {
                    let brand = &bytes[pos..pos + 4];
                    if brand == b"avif" || brand == b"avis" {
                        return true;
                    }
                    pos += 4;
                }
                false
            }
        }
    }
}

fn extract_dimensions(format: RasterFormat, bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    match format {
        RasterFormat::Png => {
            if bytes.len() >= 24 && &bytes[12..16] == b"IHDR" {
                let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
                let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
                return (Some(w), Some(h));
            }
            (None, None)
        }
        RasterFormat::Gif => {
            if bytes.len() >= 10 {
                let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
                let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
                return (Some(w), Some(h));
            }
            (None, None)
        }
        RasterFormat::Jpeg => parse_jpeg_dimensions(bytes),
        RasterFormat::Webp => parse_webp_dimensions(bytes),
        RasterFormat::Avif => parse_avif_dimensions(bytes),
    }
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    let mut i = 2usize;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || (0xD0..=0xD8).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 7 {
            let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return (Some(w), Some(h));
        }
        i += seg_len;
    }
    (None, None)
}

fn parse_webp_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    if bytes.len() < 30 {
        return (None, None);
    }
    let chunk = &bytes[12..16];
    if chunk == b"VP8X" && bytes.len() >= 30 {
        let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
        let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
        return (Some(w), Some(h));
    }
    if chunk == b"VP8 " && bytes.len() >= 30 {
        // Keyframe signature 0x9d 0x01 0x2a at offset 23..26
        if bytes[23] == 0x9D && bytes[24] == 0x01 && bytes[25] == 0x2A {
            let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF) as u32;
            let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF) as u32;
            return (Some(w), Some(h));
        }
    }
    if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
        let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
        let w = (bits & 0x3FFF) + 1;
        let h = ((bits >> 14) & 0x3FFF) + 1;
        return (Some(w), Some(h));
    }
    (None, None)
}

fn parse_avif_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    // Scan ISO BMFF boxes for 'ispe' full-box: [4B size]['ispe'][4B ver/flags][4B width][4B height]
    let needle = b"ispe";
    if let Some(pos) = bytes.windows(4).position(|w| w == needle)
        && pos >= 4
        && pos + 16 <= bytes.len()
    {
        let w = u32::from_be_bytes([bytes[pos + 8], bytes[pos + 9], bytes[pos + 10], bytes[pos + 11]]);
        let h = u32::from_be_bytes([
            bytes[pos + 12],
            bytes[pos + 13],
            bytes[pos + 14],
            bytes[pos + 15],
        ]);
        if w > 0 && h > 0 {
            return (Some(w), Some(h));
        }
    }
    (None, None)
}

fn wallpapers_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("wallpapers")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoFormat {
    Mp4,
    Webm,
}

impl VideoFormat {
    fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "mp4" => Some(Self::Mp4),
            "webm" => Some(Self::Webm),
            _ => None,
        }
    }

    fn canonical_ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::Webm => "video/webm",
        }
    }

    fn matches_magic_header(self, header: &[u8]) -> bool {
        match self {
            Self::Mp4 => {
                if header.len() < 12 || &header[4..8] != b"ftyp" {
                    return false;
                }
                let raw_size =
                    u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
                let box_end = if raw_size >= 12 {
                    raw_size.min(header.len())
                } else {
                    header.len()
                };
                const MP4_BRANDS: &[&[u8; 4]] = &[
                    b"isom", b"iso2", b"iso4", b"iso5", b"iso6", b"mp41", b"mp42", b"avc1",
                    b"M4V ", b"M4V\0", b"dash", b"msdh", b"qt  ", b"f4v ", b"mp71", b"hvc1",
                    b"hev1",
                ];
                let major = &header[8..12];
                if MP4_BRANDS.iter().any(|b| *b == major) {
                    return true;
                }
                let mut pos = 16usize;
                while pos + 4 <= box_end {
                    let brand = &header[pos..pos + 4];
                    if MP4_BRANDS.iter().any(|b| *b == brand) {
                        return true;
                    }
                    pos += 4;
                }
                false
            }
            Self::Webm => {
                if header.len() < 8 || !header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
                    return false;
                }
                header
                    .windows(4)
                    .any(|w| w.eq_ignore_ascii_case(b"webm"))
            }
        }
    }
}

fn read_header_up_to<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..])? {
            0 => break,
            n => filled += n,
        }
    }
    Ok(filled)
}

fn stage_wallpaper_import_file(
    data_dir: &Path,
    source_path: &str,
) -> AppResult<(WallpaperRecord, PathBuf)> {
    let trimmed = source_path.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Wallpaper path cannot be empty"));
    }
    let src = Path::new(trimmed);
    if !src.is_file() {
        return Err(AppError::file_not_found(trimmed));
    }

    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(|| AppError::unsupported_format("Missing wallpaper file extension"))?;

    let display_name = src
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Wallpaper")
        .to_string();

    if let Some(video_fmt) = VideoFormat::from_extension(ext) {
        let meta = std::fs::metadata(src)?;
        if meta.len() == 0 {
            return Err(AppError::invalid_input("Wallpaper video file is empty"));
        }
        if meta.len() > MAX_VIDEO_WALLPAPER_BYTES {
            return Err(AppError::invalid_input(
                "Wallpaper video file exceeds 150 MiB maximum size",
            ));
        }

        let mut src_file = std::fs::File::open(src)?;
        let mut header = [0u8; 64];
        let header_len = read_header_up_to(&mut src_file, &mut header)?;
        if !video_fmt.matches_magic_header(&header[..header_len]) {
            return Err(AppError::unsupported_format(
                "Wallpaper video file signature does not match its extension",
            ));
        }
        src_file.seek(SeekFrom::Start(0))?;

        let dest_dir = wallpapers_dir(data_dir);
        std::fs::create_dir_all(&dest_dir)?;

        let id = Uuid::now_v7().to_string();
        let dest_path = dest_dir.join(format!("{id}.{}", video_fmt.canonical_ext()));
        let tmp_path = dest_dir.join(format!(".{id}.tmp"));

        let copied = {
            let mut tmp_file = std::fs::File::create(&tmp_path)?;
            match std::io::copy(&mut src_file, &mut tmp_file) {
                Ok(n) => {
                    let _ = tmp_file.flush_if_needed();
                    n
                }
                Err(err) => {
                    drop(tmp_file);
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(err.into());
                }
            }
        };

        if copied == 0 || copied > MAX_VIDEO_WALLPAPER_BYTES {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(AppError::invalid_input(
                "Wallpaper video file size is invalid or exceeds 150 MiB",
            ));
        }

        if let Err(err) = std::fs::rename(&tmp_path, &dest_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err.into());
        }

        let record = WallpaperRecord {
            id,
            name: display_name,
            file_path: dest_path.to_string_lossy().into_owned(),
            mime: video_fmt.mime().to_string(),
            media_kind: WallpaperMediaKind::Video,
            width: None,
            height: None,
            bytes_size: copied,
            created_at: now_millis(),
        };

        return Ok((record, dest_path));
    }

    let format = RasterFormat::from_extension(ext)?;

    let meta = std::fs::metadata(src)?;
    if meta.len() == 0 {
        return Err(AppError::invalid_input("Wallpaper file is empty"));
    }
    if meta.len() as usize > MAX_WALLPAPER_BYTES {
        return Err(AppError::invalid_input(
            "Wallpaper file exceeds 25 MiB maximum size",
        ));
    }

    let bytes = std::fs::read(src)?;
    if bytes.is_empty() || bytes.len() > MAX_WALLPAPER_BYTES {
        return Err(AppError::invalid_input(
            "Wallpaper file size is invalid or exceeds 25 MiB",
        ));
    }
    if !format.matches_magic(&bytes) {
        return Err(AppError::unsupported_format(
            "Wallpaper file signature does not match its extension",
        ));
    }

    let (width, height) = extract_dimensions(format, &bytes);
    let dest_dir = wallpapers_dir(data_dir);
    std::fs::create_dir_all(&dest_dir)?;

    let id = Uuid::now_v7().to_string();
    let dest_path = dest_dir.join(format!("{id}.{}", format.canonical_ext()));
    let tmp_path = dest_dir.join(format!(".{id}.tmp"));
    std::fs::write(&tmp_path, &bytes)?;
    if let Err(err) = std::fs::rename(&tmp_path, &dest_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.into());
    }

    let record = WallpaperRecord {
        id,
        name: display_name,
        file_path: dest_path.to_string_lossy().into_owned(),
        mime: format.mime().to_string(),
        media_kind: WallpaperMediaKind::Image,
        width,
        height,
        bytes_size: bytes.len() as u64,
        created_at: now_millis(),
    };

    Ok((record, dest_path))
}

fn commit_wallpaper_record(
    conn: &Connection,
    record: &WallpaperRecord,
    dest_path: &Path,
) -> AppResult<()> {
    let mut records = match load_wallpaper_records(conn) {
        Ok(r) => r,
        Err(err) => {
            let _ = std::fs::remove_file(dest_path);
            return Err(err);
        }
    };
    records.insert(0, record.clone());
    if let Err(err) = save_wallpaper_records(conn, &records) {
        let _ = std::fs::remove_file(dest_path);
        return Err(err);
    }
    Ok(())
}

pub fn wallpaper_import(
    conn: &Connection,
    data_dir: &Path,
    source_path: &str,
) -> AppResult<WallpaperRecord> {
    let (record, dest_path) = stage_wallpaper_import_file(data_dir, source_path)?;
    commit_wallpaper_record(conn, &record, &dest_path)?;
    Ok(record)
}

pub fn wallpaper_import_from_state(
    state: &AppState,
    source_path: &str,
) -> AppResult<WallpaperRecord> {
    let (record, dest_path) = stage_wallpaper_import_file(&state.data_dir, source_path)?;
    let conn = match state.db.lock() {
        Ok(guard) => guard,
        Err(_) => {
            let _ = std::fs::remove_file(&dest_path);
            return Err(AppError::db("DB lock poisoned"));
        }
    };
    commit_wallpaper_record(&conn, &record, &dest_path)?;
    Ok(record)
}

trait FlushExt {
    fn flush_if_needed(&mut self) -> std::io::Result<()>;
}

impl FlushExt for std::fs::File {
    fn flush_if_needed(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        self.flush()
    }
}

fn remove_confined_wallpaper_file(data_dir: &Path, removed_file_path: &str) {
    let dir = wallpapers_dir(data_dir);
    if dir.exists()
        && let Ok(canonical_dir) = std::fs::canonicalize(&dir)
        && let Ok(canonical_file) = std::fs::canonicalize(removed_file_path)
        && canonical_file.starts_with(&canonical_dir)
    {
        let _ = std::fs::remove_file(canonical_file);
    }
}

fn detach_wallpaper_record_in_db(conn: &Connection, trimmed_id: &str) -> AppResult<WallpaperRecord> {
    let mut records = load_wallpaper_records(conn)?;
    let Some(idx) = records.iter().position(|r| r.id == trimmed_id) else {
        return Err(AppError::file_not_found(trimmed_id));
    };
    let removed = records.remove(idx);
    save_wallpaper_records(conn, &records)?;

    let current = get_appearance(conn)?;
    if current.wallpaper_kind == WallpaperKind::Local
        && current.wallpaper_id.as_deref() == Some(trimmed_id)
    {
        let fallback = AppearanceSettings {
            wallpaper_kind: WallpaperKind::Builtin,
            wallpaper_id: Some(DEFAULT_BUILTIN_WALLPAPER_ID.to_string()),
            ..current
        };
        set_appearance(conn, &fallback)?;
    }

    Ok(removed)
}

pub fn wallpaper_delete(conn: &Connection, data_dir: &Path, id: &str) -> AppResult<()> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::invalid_input("Wallpaper id cannot be empty"));
    }
    let removed = detach_wallpaper_record_in_db(conn, trimmed_id)?;
    remove_confined_wallpaper_file(data_dir, &removed.file_path);
    Ok(())
}

pub fn wallpaper_delete_from_state(state: &AppState, id: &str) -> AppResult<()> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::invalid_input("Wallpaper id cannot be empty"));
    }
    let removed = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        detach_wallpaper_record_in_db(&conn, trimmed_id)?
    };
    remove_confined_wallpaper_file(&state.data_dir, &removed.file_path);
    Ok(())
}

fn read_confined_wallpaper_bytes(
    data_dir: &Path,
    record_id: &str,
    record_file_path: &str,
) -> AppResult<Vec<u8>> {
    let dir = wallpapers_dir(data_dir);
    let canonical_dir = std::fs::canonicalize(&dir)
        .map_err(|_| AppError::file_not_found("Wallpapers directory missing"))?;
    let target = PathBuf::from(record_file_path);
    let canonical_target =
        std::fs::canonicalize(&target).map_err(|_| AppError::file_not_found(record_id))?;

    if !canonical_target.starts_with(&canonical_dir) {
        return Err(AppError::invalid_input(
            "Wallpaper file path escapes wallpapers directory",
        ));
    }

    Ok(std::fs::read(&canonical_target)?)
}

pub fn wallpaper_read_bytes(
    conn: &Connection,
    data_dir: &Path,
    id: &str,
) -> AppResult<Vec<u8>> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::invalid_input("Wallpaper id cannot be empty"));
    }

    let records = load_wallpaper_records(conn)?;
    let record = records
        .into_iter()
        .find(|r| r.id == trimmed_id)
        .ok_or_else(|| AppError::file_not_found(trimmed_id))?;

    read_confined_wallpaper_bytes(data_dir, &record.id, &record.file_path)
}

pub fn wallpaper_read_bytes_from_state(state: &AppState, id: &str) -> AppResult<Vec<u8>> {
    let trimmed_id = id.trim();
    if trimmed_id.is_empty() {
        return Err(AppError::invalid_input("Wallpaper id cannot be empty"));
    }

    let record = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let records = load_wallpaper_records(&conn)?;
        records
            .into_iter()
            .find(|r| r.id == trimmed_id)
            .ok_or_else(|| AppError::file_not_found(trimmed_id))?
    };

    read_confined_wallpaper_bytes(&state.data_dir, &record.id, &record.file_path)
}

// ============================================================================
// Steam Wallpaper Engine (431960) Discovery, VDF & project.json Scanner
// ============================================================================

#[derive(Debug, Clone)]
struct VerifiedWorkshopAssets {
    canonical_item_dir: PathBuf,
    media_path: Option<PathBuf>,
    preview_path: Option<PathBuf>,
}

static WORKSHOP_ASSET_CACHE: OnceLock<Mutex<HashMap<String, VerifiedWorkshopAssets>>> =
    OnceLock::new();

fn workshop_asset_cache() -> &'static Mutex<HashMap<String, VerifiedWorkshopAssets>> {
    WORKSHOP_ASSET_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn clear_workshop_asset_cache() {
    if let Ok(mut cache) = workshop_asset_cache().lock() {
        cache.clear();
    }
}

pub fn parse_vdf_library_paths(vdf_text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in vdf_text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('"') else {
            continue;
        };
        let Some((key, after_key)) = rest.split_once('"') else {
            continue;
        };
        if !key.eq_ignore_ascii_case("path") {
            continue;
        }
        let val_part = after_key.trim_start();
        let Some(val_inner) = val_part.strip_prefix('"') else {
            continue;
        };
        let mut unescaped = String::new();
        let mut chars = val_inner.chars();
        let mut closed = false;
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next_c) = chars.next() {
                    unescaped.push(next_c);
                }
            } else if c == '"' {
                closed = true;
                break;
            } else {
                unescaped.push(c);
            }
        }
        if closed {
            let clean = unescaped.trim();
            if !clean.is_empty() && seen.insert(clean.to_string()) {
                out.push(PathBuf::from(clean));
            }
        }
    }
    out
}

fn default_os_steam_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for p in [
            r"C:\Program Files (x86)\Steam",
            r"C:\Program Files\Steam",
            r"D:\Steam",
            r"D:\SteamLibrary",
            r"E:\SteamLibrary",
        ] {
            roots.push(PathBuf::from(p));
        }
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            roots.push(PathBuf::from(pf86).join("Steam"));
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            roots.push(PathBuf::from(pf).join("Steam"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            roots.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("Steam"),
            );
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            roots.push(h.join(".local").join("share").join("Steam"));
            roots.push(h.join(".steam").join("steam"));
        }
    }
    roots
}

#[derive(Debug, Clone)]
enum WorkshopScanTarget {
    CollectionDir(PathBuf),
    SingleItemDir(PathBuf),
}

fn expand_steam_or_custom_root(root: &Path, include_raw_collection: bool) -> Vec<WorkshopScanTarget> {
    let mut targets = Vec::new();
    if !root.exists() {
        return targets;
    }
    if root.join("project.json").is_file() {
        targets.push(WorkshopScanTarget::SingleItemDir(root.to_path_buf()));
        return targets;
    }

    for vdf_candidate in [
        root.join("steamapps").join("libraryfolders.vdf"),
        root.join("libraryfolders.vdf"),
    ] {
        if let Ok(meta) = std::fs::metadata(&vdf_candidate)
            && meta.is_file()
            && meta.len() <= MAX_WORKSHOP_VDF_BYTES
            && let Ok(vdf_text) = std::fs::read_to_string(&vdf_candidate)
        {
            for lib_path in parse_vdf_library_paths(&vdf_text) {
                let w431960 = lib_path
                    .join("steamapps")
                    .join("workshop")
                    .join("content")
                    .join("431960");
                if w431960.is_dir() {
                    targets.push(WorkshopScanTarget::CollectionDir(w431960));
                }
            }
        }
    }

    let candidates = [
        root.join("steamapps")
            .join("workshop")
            .join("content")
            .join("431960"),
        root.join("workshop").join("content").join("431960"),
        root.join("content").join("431960"),
        root.join("431960"),
    ];
    let mut matched_nested = false;
    for cand in candidates {
        if cand.is_dir() {
            matched_nested = true;
            targets.push(WorkshopScanTarget::CollectionDir(cand));
        }
    }

    if include_raw_collection && !matched_nested && root.is_dir() {
        targets.push(WorkshopScanTarget::CollectionDir(root.to_path_buf()));
    }
    targets
}

fn resolve_contained_item_asset(
    canonical_item_dir: &Path,
    raw_rel: &str,
) -> Option<(String, PathBuf)> {
    let trimmed = raw_rel.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.contains(':')
        || trimmed.contains('\0')
    {
        return None;
    }

    let mut clean_parts = Vec::new();
    for seg in trimmed.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return None;
        }
        clean_parts.push(seg);
    }
    if clean_parts.is_empty() {
        return None;
    }

    let mut rel_path = PathBuf::new();
    for part in &clean_parts {
        for comp in Path::new(part).components() {
            match comp {
                Component::Normal(os) => rel_path.push(os),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            }
        }
    }

    let joined = canonical_item_dir.join(&rel_path);
    if !joined.is_file() {
        return None;
    }
    let canonical_asset = std::fs::canonicalize(&joined).ok()?;
    if !canonical_asset.starts_with(canonical_item_dir) {
        return None;
    }
    Some((clean_parts.join("/"), canonical_asset))
}

fn is_supported_preview_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif"
            )
        })
}

fn is_supported_native_video_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "mp4" | "webm"))
}

fn extract_tags_from_value(val: Option<&serde_json::Value>) -> Vec<String> {
    match val {
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        Some(serde_json::Value::String(s)) => s
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn modified_millis(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_workshop_item_dir(
    item_dir: &Path,
    include_mature: bool,
) -> Option<(WorkshopWallpaperItem, VerifiedWorkshopAssets, u64)> {
    let canonical_item_dir = std::fs::canonicalize(item_dir).ok()?;
    let project_json_path = canonical_item_dir.join("project.json");
    let meta = std::fs::metadata(&project_json_path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_WORKSHOP_PROJECT_JSON_BYTES {
        return None;
    }

    let raw_text = std::fs::read_to_string(&project_json_path).ok()?;
    let clean_json = raw_text.trim_start_matches('\u{feff}');
    let parsed: serde_json::Value = serde_json::from_str(clean_json).ok()?;
    let obj = parsed.as_object()?;

    let dir_name = item_dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    if dir_name.contains('/') || dir_name.contains('\\') || dir_name == "." || dir_name == ".." {
        return None;
    }

    let raw_type = obj
        .get("type")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "scene".to_string());

    let item_type = match raw_type.as_str() {
        "video" => WorkshopItemType::Video,
        "scene" => WorkshopItemType::Scene,
        "web" => WorkshopItemType::Web,
        // Skip "application" / executable / unknown types for security
        _ => return None,
    };

    let content_rating = obj
        .get("contentrating")
        .or_else(|| obj.get("contentRating"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Everyone")
        .to_string();

    if !include_mature
        && (content_rating.eq_ignore_ascii_case("Mature")
            || content_rating.eq_ignore_ascii_case("Adult"))
    {
        return None;
    }

    let title = obj
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&dir_name)
        .to_string();

    let tags = extract_tags_from_value(obj.get("tags"));

    let raw_file = obj.get("file").and_then(|v| v.as_str());
    let raw_preview = obj.get("preview").and_then(|v| v.as_str());

    let resolved_file =
        raw_file.and_then(|rel| resolve_contained_item_asset(&canonical_item_dir, rel));
    let resolved_preview = raw_preview
        .and_then(|rel| resolve_contained_item_asset(&canonical_item_dir, rel))
        .filter(|(_, p)| is_supported_preview_ext(p));

    // Notice: if `file` or `preview` was specified in project.json with a traversal attempt like
    // `../../secret.mp4`, reject the suspicious item entirely rather than silently falling back!
    if let Some(rf) = raw_file.map(str::trim).filter(|s| !s.is_empty())
        && (rf.contains("..") || rf.starts_with('/') || rf.starts_with('\\') || rf.contains(':'))
    {
        return None;
    }
    if let Some(rp) = raw_preview.map(str::trim).filter(|s| !s.is_empty())
        && (rp.contains("..") || rp.starts_with('/') || rp.starts_with('\\') || rp.contains(':'))
    {
        return None;
    }

    let (playback_mode, effective_file, media_path) = match item_type {
        WorkshopItemType::Video => {
            if let Some((rel, abs)) = resolved_file
                && is_supported_native_video_ext(&abs)
            {
                (WorkshopPlaybackMode::NativeVideo, Some(rel), Some(abs))
            } else if resolved_preview.is_some() {
                (WorkshopPlaybackMode::PreviewAmbientFallback, None, None)
            } else {
                return None;
            }
        }
        WorkshopItemType::Scene | WorkshopItemType::Web => {
            if resolved_preview.is_some() {
                let rel_only = resolved_file.map(|(r, _)| r);
                (WorkshopPlaybackMode::PreviewAmbientFallback, rel_only, None)
            } else {
                return None;
            }
        }
    };

    let (preview_rel, preview_abs) = match resolved_preview {
        Some((r, p)) => (Some(r), Some(p)),
        None => (None, None),
    };
    let has_preview = preview_abs.is_some();

    let mtime = modified_millis(&project_json_path).max(modified_millis(&canonical_item_dir));

    let item = WorkshopWallpaperItem {
        id: dir_name,
        title,
        item_type,
        playback_mode,
        file: effective_file,
        preview_path: preview_rel.clone(),
        preview: preview_rel,
        has_preview,
        content_rating,
        tags,
    };

    let verified = VerifiedWorkshopAssets {
        canonical_item_dir,
        media_path,
        preview_path: preview_abs,
    };

    Some((item, verified, mtime))
}

pub fn wallpaper_engine_scan_with_roots(
    steam_roots: &[PathBuf],
    custom_dirs: &[PathBuf],
    include_mature: bool,
) -> WallpaperEngineScanResult {
    let mut targets = Vec::new();
    for root in steam_roots {
        targets.extend(expand_steam_or_custom_root(root, false));
    }
    for custom in custom_dirs {
        targets.extend(expand_steam_or_custom_root(custom, true));
    }

    let mut seen_target_dirs = HashSet::new();
    let mut detected_dirs = Vec::new();
    let mut candidate_item_dirs = Vec::new();

    for target in targets {
        match target {
            WorkshopScanTarget::SingleItemDir(dir) => {
                if let Ok(canon) = std::fs::canonicalize(&dir)
                    && seen_target_dirs.insert(canon.clone())
                {
                    detected_dirs.push(dir.to_string_lossy().into_owned());
                    candidate_item_dirs.push((modified_millis(&canon), dir));
                }
            }
            WorkshopScanTarget::CollectionDir(dir) => {
                if let Ok(canon) = std::fs::canonicalize(&dir)
                    && seen_target_dirs.insert(canon)
                {
                    detected_dirs.push(dir.to_string_lossy().into_owned());
                    if let Ok(entries) = std::fs::read_dir(&dir) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            if path.is_dir() && path.join("project.json").is_file() {
                                candidate_item_dirs.push((modified_millis(&path), path));
                            }
                        }
                    }
                }
            }
        }
    }

    candidate_item_dirs.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut seen_ids = HashSet::new();
    let mut parsed_items: Vec<(u64, WorkshopWallpaperItem, VerifiedWorkshopAssets)> = Vec::new();

    for (_, item_dir) in candidate_item_dirs {
        if parsed_items.len() >= MAX_WORKSHOP_SCAN_ITEMS {
            break;
        }
        if let Some((item, verified, mtime)) = parse_workshop_item_dir(&item_dir, include_mature)
            && seen_ids.insert(item.id.clone())
        {
            parsed_items.push((mtime, item, verified));
        }
    }

    parsed_items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));

    let mut items = Vec::with_capacity(parsed_items.len());
    let mut next_cache = HashMap::with_capacity(parsed_items.len());
    for (_, item, verified) in parsed_items {
        next_cache.insert(item.id.clone(), verified);
        items.push(item);
    }
    if let Ok(mut cache) = workshop_asset_cache().lock() {
        *cache = next_cache;
    }

    WallpaperEngineScanResult {
        detected_dirs,
        items,
    }
}

fn collect_workshop_custom_dirs(
    custom_dir: Option<&str>,
    saved_custom_dir: Option<&str>,
) -> Vec<PathBuf> {
    let mut custom_dirs = Vec::new();
    if let Some(dir) = custom_dir.map(str::trim).filter(|s| !s.is_empty()) {
        custom_dirs.push(PathBuf::from(dir));
    }
    if let Some(saved_dir) = saved_custom_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(saved_dir);
        if !custom_dirs.contains(&pb) {
            custom_dirs.push(pb);
        }
    }
    custom_dirs
}

pub fn wallpaper_engine_scan(
    conn: &Connection,
    custom_dir: Option<&str>,
) -> AppResult<WallpaperEngineScanResult> {
    let saved_dir = get_appearance(conn)
        .ok()
        .and_then(|app| app.workshop_custom_dir);
    let custom_dirs = collect_workshop_custom_dirs(custom_dir, saved_dir.as_deref());
    let steam_roots = default_os_steam_roots();
    Ok(wallpaper_engine_scan_with_roots(
        &steam_roots,
        &custom_dirs,
        false,
    ))
}

pub fn wallpaper_engine_scan_from_state(
    state: &AppState,
    custom_dir: Option<&str>,
) -> AppResult<WallpaperEngineScanResult> {
    let saved_dir = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        get_appearance(&conn)
            .ok()
            .and_then(|app| app.workshop_custom_dir)
    };
    let custom_dirs = collect_workshop_custom_dirs(custom_dir, saved_dir.as_deref());
    let steam_roots = default_os_steam_roots();
    Ok(wallpaper_engine_scan_with_roots(
        &steam_roots,
        &custom_dirs,
        false,
    ))
}

// ============================================================================
// `ks-media://` Custom URI Scheme HTTP 206 Partial Content Range Streamer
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum KsMediaRoute {
    Local { id: String },
    Workshop { id: String, preview: bool },
}

fn parse_ks_media_uri(raw_uri: &str) -> Option<KsMediaRoute> {
    let no_frag = raw_uri.split('#').next().unwrap_or(raw_uri);
    let before_query = no_frag.split('?').next().unwrap_or(no_frag);

    let path = if let Some((_, after_scheme)) = before_query.split_once("://") {
        if let Some(rest) = after_scheme.strip_prefix("local/") {
            format!("/local/{rest}")
        } else if let Some(rest) = after_scheme.strip_prefix("workshop/") {
            format!("/workshop/{rest}")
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
        ["local", raw_id] => {
            let id = percent_decode_segment(raw_id)?;
            Some(KsMediaRoute::Local { id })
        }
        ["workshop", raw_id, kind] => {
            let id = percent_decode_segment(raw_id)?;
            let preview = match kind.to_ascii_lowercase().as_str() {
                "media" => false,
                "preview" => true,
                _ => return None,
            };
            Some(KsMediaRoute::Workshop { id, preview })
        }
        ["workshop", raw_id] => {
            let id = percent_decode_segment(raw_id)?;
            Some(KsMediaRoute::Workshop { id, preview: false })
        }
        _ => None,
    }
}

fn mime_for_media_path(path: &Path, fallback: Option<&str>) -> &'static str {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        match ext.to_ascii_lowercase().as_str() {
            "mp4" => return "video/mp4",
            "webm" => return "video/webm",
            "png" => return "image/png",
            "jpg" | "jpeg" => return "image/jpeg",
            "webp" => return "image/webp",
            "gif" => return "image/gif",
            "avif" => return "image/avif",
            _ => {}
        }
    }
    match fallback {
        Some("video/mp4") => "video/mp4",
        Some("video/webm") => "video/webm",
        Some("image/png") => "image/png",
        Some("image/jpeg") => "image/jpeg",
        Some("image/webp") => "image/webp",
        Some("image/gif") => "image/gif",
        Some("image/avif") => "image/avif",
        _ => "application/octet-stream",
    }
}

fn resolve_ks_media_cors_origin(
    req: &tauri::http::Request<Vec<u8>>,
) -> Result<&'static str, ()> {
    if let Some(raw_origin) = req.headers().get("origin") {
        let origin_str = raw_origin.to_str().map_err(|_| ())?.trim().trim_end_matches('/');
        for &allowed in KS_MEDIA_ALLOWED_ORIGINS {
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

fn build_ks_media_error_response(
    cors_origin: Option<&'static str>,
    status: u16,
    msg: &str,
) -> tauri::http::Response<Vec<u8>> {
    let mut builder = tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("X-Content-Type-Options", "nosniff")
        .header("Vary", "Origin");
    if let Some(origin) = cors_origin {
        builder = builder.header("Access-Control-Allow-Origin", origin);
    }
    builder
        .body(msg.as_bytes().to_vec())
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

fn lookup_cached_workshop_asset(workshop_id: &str, want_preview: bool) -> Option<PathBuf> {
    let entry = {
        let cache = workshop_asset_cache().lock().ok()?;
        cache.get(workshop_id)?.clone()
    };
    let candidate = if want_preview {
        entry.preview_path.as_ref()
    } else {
        entry.media_path.as_ref().or(entry.preview_path.as_ref())
    }?;
    let canon_asset = std::fs::canonicalize(candidate).ok()?;
    if canon_asset.is_file() && canon_asset.starts_with(&entry.canonical_item_dir) {
        Some(canon_asset)
    } else {
        None
    }
}

fn resolve_workshop_asset_on_demand_from_state(
    state: &AppState,
    workshop_id: &str,
    want_preview: bool,
) -> Option<PathBuf> {
    if let Some(cached) = lookup_cached_workshop_asset(workshop_id, want_preview) {
        return Some(cached);
    }

    // Cold-start fallback: read saved custom dir under brief DB lock, scan disks unlocked
    let _ = wallpaper_engine_scan_from_state(state, None).ok()?;
    lookup_cached_workshop_asset(workshop_id, want_preview)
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
    let first_range = spec.split(',').next().unwrap_or("").trim();
    let Some((start_str, end_str)) = first_range.split_once('-') else {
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

pub fn handle_ks_media_request(
    state: &AppState,
    req: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    state.with_uri_asset_read(|| handle_ks_media_request_inner(state, req))
}

fn handle_ks_media_request_inner(
    state: &AppState,
    req: &tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let Ok(cors_origin) = resolve_ks_media_cors_origin(req) else {
        return build_ks_media_error_response(None, 403, "Disallowed ks-media request origin");
    };

    if req.method() == tauri::http::Method::OPTIONS {
        return tauri::http::Response::builder()
            .status(204)
            .header("Access-Control-Allow-Origin", cors_origin)
            .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
            .header("Access-Control-Allow-Headers", "Range")
            .header("Accept-Ranges", "bytes")
            .header("Vary", "Origin")
            .body(Vec::new())
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    let uri_str = req.uri().to_string();
    let Some(route) = parse_ks_media_uri(&uri_str) else {
        return build_ks_media_error_response(Some(cors_origin), 400, "Invalid ks-media URI");
    };

    let resolved: Result<(PathBuf, &'static str), (u16, &'static str)> = match route {
        KsMediaRoute::Local { id } => {
            let record = {
                let Ok(conn) = state.db_read() else {
                    return build_ks_media_error_response(
                        Some(cors_origin),
                        500,
                        "Database unavailable",
                    );
                };
                let records = match load_wallpaper_records(&conn) {
                    Ok(r) => r,
                    Err(_) => {
                        return build_ks_media_error_response(
                            Some(cors_origin),
                            500,
                            "Failed to load wallpapers",
                        );
                    }
                };
                match records.into_iter().find(|r| r.id == id) {
                    Some(rec) => rec,
                    None => {
                        return build_ks_media_error_response(
                            Some(cors_origin),
                            404,
                            "Wallpaper not found",
                        );
                    }
                }
            };

            let dir = wallpapers_dir(&state.data_dir);
            let Ok(canonical_dir) = std::fs::canonicalize(&dir) else {
                return build_ks_media_error_response(
                    Some(cors_origin),
                    404,
                    "Wallpapers directory missing",
                );
            };
            let Ok(canonical_target) = std::fs::canonicalize(&record.file_path) else {
                return build_ks_media_error_response(
                    Some(cors_origin),
                    404,
                    "Wallpaper file missing",
                );
            };
            if !canonical_target.starts_with(&canonical_dir) {
                Err((403, "Wallpaper path escapes wallpapers directory"))
            } else {
                let mime = mime_for_media_path(&canonical_target, Some(&record.mime));
                Ok((canonical_target, mime))
            }
        }
        KsMediaRoute::Workshop { id, preview } => {
            match resolve_workshop_asset_on_demand_from_state(state, &id, preview) {
                Some(canonical_asset) => {
                    let mime = mime_for_media_path(&canonical_asset, None);
                    Ok((canonical_asset, mime))
                }
                None => Err((404, "Workshop media asset not found")),
            }
        }
    };

    let (canonical_path, mime) = match resolved {
        Ok(pair) => pair,
        Err((code, msg)) => return build_ks_media_error_response(Some(cors_origin), code, msg),
    };

    let mut file = match std::fs::File::open(&canonical_path) {
        Ok(f) => f,
        Err(_) => {
            return build_ks_media_error_response(Some(cors_origin), 404, "Media file unavailable");
        }
    };
    let total_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => {
            return build_ks_media_error_response(
                Some(cors_origin),
                500,
                "Failed to read media metadata",
            );
        }
    };
    if total_len == 0 {
        return build_ks_media_error_response(Some(cors_origin), 404, "Media file is empty");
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
                        .header("Access-Control-Allow-Origin", cors_origin)
                        .header("Vary", "Origin")
                        .body(Vec::new())
                        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
                }
                let clamped_end = end_opt
                    .unwrap_or(total_len - 1)
                    .min(total_len - 1)
                    .min(s.saturating_add(KS_MEDIA_MAX_RANGE_CHUNK - 1));
                (s, clamped_end)
            }
            ParsedByteRange::Suffix(suffix_len) => {
                let actual = suffix_len.min(total_len).min(KS_MEDIA_MAX_RANGE_CHUNK);
                let s = total_len.saturating_sub(actual);
                (s, total_len - 1)
            }
            ParsedByteRange::Invalid => {
                return tauri::http::Response::builder()
                    .status(416)
                    .header("Accept-Ranges", "bytes")
                    .header("Content-Range", format!("bytes */{total_len}"))
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Access-Control-Allow-Origin", cors_origin)
                    .header("Vary", "Origin")
                    .body(Vec::new())
                    .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
            }
        };

        let slice_len = end - start + 1;
        let mut buf = Vec::new();
        if !is_head {
            if file.seek(SeekFrom::Start(start)).is_err() {
                return build_ks_media_error_response(
                    Some(cors_origin),
                    500,
                    "Failed to seek media file",
                );
            }
            buf.reserve(slice_len as usize);
            if file.take(slice_len).read_to_end(&mut buf).is_err() {
                return build_ks_media_error_response(
                    Some(cors_origin),
                    500,
                    "Failed to read media range",
                );
            }
        }

        return tauri::http::Response::builder()
            .status(206)
            .header("Content-Type", mime)
            .header("Accept-Ranges", "bytes")
            .header("Content-Range", format!("bytes {start}-{end}/{total_len}"))
            .header("Content-Length", slice_len.to_string())
            .header("X-Content-Type-Options", "nosniff")
            .header("Access-Control-Allow-Origin", cors_origin)
            .header("Vary", "Origin")
            .header(
                "Access-Control-Expose-Headers",
                "Accept-Ranges, Content-Range, Content-Length",
            )
            .body(buf)
            .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()));
    }

    let max_unranged_bytes = if mime.starts_with("image/") {
        MAX_WALLPAPER_BYTES as u64
    } else {
        MAX_VIDEO_WALLPAPER_BYTES
    };
    if !is_head && total_len > max_unranged_bytes {
        return build_ks_media_error_response(
            Some(cors_origin),
            413,
            "Media file exceeds maximum size for unranged request",
        );
    }

    let mut buf = Vec::new();
    if !is_head {
        buf.reserve(total_len as usize);
        if file.take(max_unranged_bytes).read_to_end(&mut buf).is_err() {
            return build_ks_media_error_response(
                Some(cors_origin),
                500,
                "Failed to read media file",
            );
        }
    }

    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Accept-Ranges", "bytes")
        .header("Content-Length", total_len.to_string())
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Allow-Origin", cors_origin)
        .header("Vary", "Origin")
        .header(
            "Access-Control-Expose-Headers",
            "Accept-Ranges, Content-Length",
        )
        .body(buf)
        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::db::{open_db, open_memory};

    fn minimal_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        out
    }

    #[test]
    fn appearance_defaults_clamping_and_hex_validation() {
        let conn = open_memory().unwrap();
        let def = get_appearance(&conn).unwrap();
        assert_eq!(def.theme_preset, ThemePresetId::Ios26Frost);
        assert_eq!(def.wallpaper_kind, WallpaperKind::Builtin);
        assert_eq!(def.wallpaper_id.as_deref(), Some("aurora-indigo"));
        assert!((def.glass_opacity - 0.72).abs() < 1e-6);
        assert!(def.high_contrast_text);
        assert!(!def.reduced_transparency);

        let extreme = AppearanceSettings {
            theme_preset: ThemePresetId::Custom,
            wallpaper_kind: WallpaperKind::None,
            wallpaper_id: Some("ignored".to_string()),
            wallpaper_fit: WallpaperFit::Contain,
            glass_opacity: 0.1,
            glass_blur_px: 120.0,
            glass_saturate_pct: 400.0,
            wallpaper_dim: f64::NAN,
            wallpaper_blur_px: -5.0,
            accent_color: Some("  #4F46E5  ".to_string()),
            high_contrast_text: false,
            reduced_transparency: true,
            workshop_custom_dir: Some("   ".to_string()),
            wallpaper_video_muted: false,
            wallpaper_playback_rate: 4.0,
        };
        let saved = set_appearance(&conn, &extreme).unwrap();
        assert_eq!(saved.wallpaper_id, None);
        assert!((saved.glass_opacity - 0.35).abs() < 1e-6);
        assert!((saved.glass_blur_px - 40.0).abs() < 1e-6);
        assert!((saved.glass_saturate_pct - 220.0).abs() < 1e-6);
        assert!((saved.wallpaper_dim - 0.22).abs() < 1e-6);
        assert!((saved.wallpaper_blur_px - 0.0).abs() < 1e-6);
        assert_eq!(saved.accent_color.as_deref(), Some("#4f46e5"));

        let bad_hex = AppearanceSettings {
            accent_color: Some("red".to_string()),
            ..AppearanceSettings::default()
        };
        let err = set_appearance(&conn, &bad_hex).unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    #[test]
    fn appearance_file_cache_invalidates_on_set() {
        let dir = tempdir().unwrap();
        let conn = open_db(&dir.path().join("app.db")).unwrap();
        assert_eq!(get_appearance(&conn).unwrap().theme_preset, ThemePresetId::Ios26Frost);

        set_appearance(
            &conn,
            &AppearanceSettings {
                theme_preset: ThemePresetId::MidnightAurora,
                ..AppearanceSettings::default()
            },
        )
        .unwrap();
        assert_eq!(
            get_appearance(&conn).unwrap().theme_preset,
            ThemePresetId::MidnightAurora
        );
    }

    #[test]
    fn wallpaper_import_rejects_svg_magic_mismatch_and_oversize() {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();

        let svg_path = dir.path().join("evil.svg");
        std::fs::write(&svg_path, "<svg><script>alert(1)</script></svg>").unwrap();
        let err_svg = wallpaper_import(&conn, dir.path(), svg_path.to_str().unwrap()).unwrap_err();
        assert_eq!(err_svg.code, "unsupported_format");

        let fake_png = dir.path().join("fake.png");
        std::fs::write(&fake_png, b"NOT A PNG FILE").unwrap();
        let err_magic = wallpaper_import(&conn, dir.path(), fake_png.to_str().unwrap()).unwrap_err();
        assert_eq!(err_magic.code, "unsupported_format");

        let huge_png = dir.path().join("huge.png");
        let mut big = minimal_png_bytes(100, 100);
        big.resize(MAX_WALLPAPER_BYTES + 1, 0);
        std::fs::write(&huge_png, big).unwrap();
        let err_big = wallpaper_import(&conn, dir.path(), huge_png.to_str().unwrap()).unwrap_err();
        assert_eq!(err_big.code, "invalid_input");
    }

    #[test]
    fn wallpaper_import_read_list_prune_and_delete_fallback() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_memory().unwrap();

        let src_png = dir.path().join("aurora.png");
        let png_bytes = minimal_png_bytes(1920, 1080);
        std::fs::write(&src_png, &png_bytes).unwrap();

        let rec = wallpaper_import(&conn, &data_dir, src_png.to_str().unwrap()).unwrap();
        assert_eq!(rec.name, "aurora");
        assert_eq!(rec.mime, "image/png");
        assert_eq!(rec.width, Some(1920));
        assert_eq!(rec.height, Some(1080));
        assert_eq!(rec.bytes_size, png_bytes.len() as u64);

        let listed = wallpaper_list(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(wallpaper_read_bytes(&conn, &data_dir, &rec.id).unwrap(), png_bytes);

        // Select as active wallpaper, then delete -> falls back to builtin aurora-indigo
        set_appearance(
            &conn,
            &AppearanceSettings {
                wallpaper_kind: WallpaperKind::Local,
                wallpaper_id: Some(rec.id.clone()),
                ..AppearanceSettings::default()
            },
        )
        .unwrap();

        wallpaper_delete(&conn, &data_dir, &rec.id).unwrap();
        assert!(wallpaper_list(&conn).unwrap().is_empty());
        let after = get_appearance(&conn).unwrap();
        assert_eq!(after.wallpaper_kind, WallpaperKind::Builtin);
        assert_eq!(after.wallpaper_id.as_deref(), Some("aurora-indigo"));
    }

    #[test]
    fn wallpaper_read_bytes_blocks_path_traversal_outside_wallpapers_dir() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(data_dir.join("wallpapers")).unwrap();
        let secret = dir.path().join("secret.png");
        std::fs::write(&secret, minimal_png_bytes(10, 10)).unwrap();

        let conn = open_memory().unwrap();
        let injected = vec![WallpaperRecord {
            id: "evil-1".to_string(),
            name: "evil".to_string(),
            file_path: secret.to_string_lossy().into_owned(),
            mime: "image/png".to_string(),
            media_kind: WallpaperMediaKind::Image,
            width: Some(10),
            height: Some(10),
            bytes_size: 33,
            created_at: 1,
        }];
        save_wallpaper_records(&conn, &injected).unwrap();

        let err = wallpaper_read_bytes(&conn, &data_dir, "evil-1").unwrap_err();
        assert_eq!(err.code, "invalid_input");
    }

    fn minimal_mp4_bytes(extra_payload_len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + extra_payload_len);
        out.extend_from_slice(&20u32.to_be_bytes());
        out.extend_from_slice(b"ftyp");
        out.extend_from_slice(b"isom");
        out.extend_from_slice(&0x0000_0200u32.to_be_bytes());
        out.extend_from_slice(b"mp42");
        for i in 0..extra_payload_len {
            out.push((i % 251) as u8);
        }
        out
    }

    fn minimal_webm_bytes() -> Vec<u8> {
        let mut out = vec![0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x82, 0x84];
        out.extend_from_slice(b"webm");
        out.extend_from_slice(&[0x42, 0x87, 0x81, 0x02, 0x00, 0x01, 0x02, 0x03]);
        out
    }

    fn build_test_app_state(conn: Connection, data_dir: PathBuf) -> AppState {
        let http = crate::http_client();
        let llm = std::sync::Arc::new(crate::llm::gateway::LlmGateway::new(http.clone()));
        AppState {
            db: std::sync::Mutex::new(conn),
            secrets: std::sync::Arc::new(crate::secrets::MemoryStore::new()),
            http,
            llm,
            streams: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            tasks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            import_locks: std::sync::Arc::new(std::sync::Mutex::new(HashMap::new())),
            sidecar: std::sync::Arc::new(crate::sidecar::SidecarManager::new(None)),
            data_dir,
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        }
    }

    #[test]
    fn video_wallpaper_import_validates_mp4_webm_and_ks_media_serves_http_206_ranges() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_memory().unwrap();

        // 1. New presets & playback settings round-trip
        let saved_app = set_appearance(
            &conn,
            &AppearanceSettings {
                theme_preset: ThemePresetId::NebulaAmethyst,
                wallpaper_kind: WallpaperKind::Workshop,
                wallpaper_id: Some("999001".to_string()),
                wallpaper_video_muted: false,
                wallpaper_playback_rate: 1.25,
                ..AppearanceSettings::default()
            },
        )
        .unwrap();
        assert_eq!(saved_app.theme_preset, ThemePresetId::NebulaAmethyst);
        assert_eq!(saved_app.wallpaper_kind, WallpaperKind::Workshop);
        assert!(!saved_app.wallpaper_video_muted);
        assert!((saved_app.wallpaper_playback_rate - 1.25).abs() < 1e-6);

        // 2. Fake .mp4 rejected by header check
        let fake_mp4 = dir.path().join("fake.mp4");
        std::fs::write(&fake_mp4, b"NOT_AN_MP4_CONTAINER_HEADER").unwrap();
        assert_eq!(
            wallpaper_import(&conn, &data_dir, fake_mp4.to_str().unwrap())
                .unwrap_err()
                .code,
            "unsupported_format"
        );

        // 3. Real .mp4 and .webm stream-import cleanly
        let mp4_src = dir.path().join("cosmos.mp4");
        let mp4_bytes = minimal_mp4_bytes(4096);
        std::fs::write(&mp4_src, &mp4_bytes).unwrap();
        let mp4_rec = wallpaper_import(&conn, &data_dir, mp4_src.to_str().unwrap()).unwrap();
        assert_eq!(mp4_rec.mime, "video/mp4");
        assert_eq!(mp4_rec.media_kind, WallpaperMediaKind::Video);
        assert_eq!(mp4_rec.bytes_size, mp4_bytes.len() as u64);

        let webm_src = dir.path().join("aurora.webm");
        let webm_bytes = minimal_webm_bytes();
        std::fs::write(&webm_src, &webm_bytes).unwrap();
        let webm_rec = wallpaper_import(&conn, &data_dir, webm_src.to_str().unwrap()).unwrap();
        assert_eq!(webm_rec.mime, "video/webm");
        assert_eq!(webm_rec.media_kind, WallpaperMediaKind::Video);

        // 4. ks-media HTTP 206 Range streaming, 416 out-of-bounds, and 403 traversal block
        let state = build_test_app_state(conn, data_dir.clone());

        let req_206 = tauri::http::Request::builder()
            .method("GET")
            .uri(format!("http://ks-media.localhost/local/{}", mp4_rec.id))
            .header("Range", "bytes=8-127")
            .body(Vec::new())
            .unwrap();
        let resp_206 = handle_ks_media_request(&state, &req_206);
        assert_eq!(resp_206.status().as_u16(), 206);
        assert_eq!(
            resp_206.headers().get("Accept-Ranges").unwrap(),
            "bytes"
        );
        assert_eq!(
            resp_206.headers().get("Content-Range").unwrap(),
            &format!("bytes 8-127/{}", mp4_bytes.len())
        );
        assert_eq!(resp_206.body().as_slice(), &mp4_bytes[8..=127]);

        // Out-of-bounds Range -> 416 Range Not Satisfiable
        let req_416 = tauri::http::Request::builder()
            .method("GET")
            .uri(format!("http://ks-media.localhost/local/{}", mp4_rec.id))
            .header("Range", "bytes=999999-1000000")
            .body(Vec::new())
            .unwrap();
        let resp_416 = handle_ks_media_request(&state, &req_416);
        assert_eq!(resp_416.status().as_u16(), 416);

        // Injected traversal record -> 403 Forbidden
        let secret = dir.path().join("outside.mp4");
        std::fs::write(&secret, minimal_mp4_bytes(32)).unwrap();
        {
            let conn_guard = state.db.lock().unwrap();
            let mut recs = load_wallpaper_records(&conn_guard).unwrap();
            recs.push(WallpaperRecord {
                id: "escape-id".to_string(),
                name: "escape".to_string(),
                file_path: secret.to_string_lossy().into_owned(),
                mime: "video/mp4".to_string(),
                media_kind: WallpaperMediaKind::Video,
                width: None,
                height: None,
                bytes_size: 52,
                created_at: 1,
            });
            save_wallpaper_records(&conn_guard, &recs).unwrap();
        }
        let req_escape = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-media.localhost/local/escape-id")
            .body(Vec::new())
            .unwrap();
        let resp_escape = handle_ks_media_request(&state, &req_escape);
        assert_eq!(resp_escape.status().as_u16(), 403);
    }

    fn workshop_scan_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn wallpaper_engine_scanner_parses_vdf_classifies_items_and_blocks_traversal() {
        let _guard = workshop_scan_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        let steam_root = dir.path().join("SteamMain");
        let secondary_lib = dir.path().join("SteamLibD");
        let workshop_431960 = secondary_lib
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join("431960");
        std::fs::create_dir_all(steam_root.join("steamapps")).unwrap();
        std::fs::create_dir_all(&workshop_431960).unwrap();

        let escaped_lib = secondary_lib
            .to_string_lossy()
            .replace('\\', "\\\\");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n  \"0\"\n  {{\n    \"path\" \"{escaped_lib}\"\n  }}\n}}\n"
        );
        std::fs::write(steam_root.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();

        // Item 1: Valid video wallpaper -> native_video
        let item_vid = workshop_431960.join("1001");
        std::fs::create_dir_all(&item_vid).unwrap();
        std::fs::write(item_vid.join("loop.mp4"), minimal_mp4_bytes(128)).unwrap();
        std::fs::write(item_vid.join("preview.png"), minimal_png_bytes(64, 64)).unwrap();
        std::fs::write(
            item_vid.join("project.json"),
            "\u{feff}{\"title\":\"Starlight Loop\",\"type\":\"Video\",\"file\":\"loop.mp4\",\"preview\":\"preview.png\",\"contentrating\":\"Everyone\",\"tags\":[\"Space\",\"4K\"]}",
        )
        .unwrap();

        // Item 2: Scene wallpaper with preview -> preview_ambient_fallback
        let item_scene = workshop_431960.join("1002");
        std::fs::create_dir_all(&item_scene).unwrap();
        std::fs::write(item_scene.join("preview.png"), minimal_png_bytes(64, 64)).unwrap();
        std::fs::write(
            item_scene.join("project.json"),
            r#"{"title":"Nebula Scene","type":"scene","file":"scene.pkg","preview":"preview.png"}"#,
        )
        .unwrap();

        // Item 3: Executable "application" type -> MUST be skipped
        let item_app = workshop_431960.join("1003");
        std::fs::create_dir_all(&item_app).unwrap();
        std::fs::write(item_app.join("preview.png"), minimal_png_bytes(32, 32)).unwrap();
        std::fs::write(
            item_app.join("project.json"),
            r#"{"title":"EvilExe","type":"application","file":"run.exe","preview":"preview.png"}"#,
        )
        .unwrap();

        // Item 4: "Mature" content rating -> skipped by default
        let item_mature = workshop_431960.join("1004");
        std::fs::create_dir_all(&item_mature).unwrap();
        std::fs::write(item_mature.join("preview.png"), minimal_png_bytes(32, 32)).unwrap();
        std::fs::write(
            item_mature.join("project.json"),
            r#"{"title":"NSFW","type":"scene","preview":"preview.png","contentrating":"Mature"}"#,
        )
        .unwrap();

        // Item 5: Path traversal `../outside.mp4` -> MUST be rejected
        let outside_mp4 = workshop_431960.join("outside.mp4");
        std::fs::write(&outside_mp4, minimal_mp4_bytes(32)).unwrap();
        let item_trav = workshop_431960.join("1005");
        std::fs::create_dir_all(&item_trav).unwrap();
        std::fs::write(item_trav.join("preview.png"), minimal_png_bytes(32, 32)).unwrap();
        std::fs::write(
            item_trav.join("project.json"),
            r#"{"title":"Traversal","type":"video","file":"../outside.mp4","preview":"preview.png"}"#,
        )
        .unwrap();

        let scan = wallpaper_engine_scan_with_roots(&[steam_root], &[], false);
        assert_eq!(scan.detected_dirs.len(), 1);
        assert_eq!(scan.items.len(), 2);

        let by_id: HashMap<String, &WorkshopWallpaperItem> =
            scan.items.iter().map(|i| (i.id.clone(), i)).collect();
        let v = by_id.get("1001").unwrap();
        assert_eq!(v.item_type, WorkshopItemType::Video);
        assert_eq!(v.playback_mode, WorkshopPlaybackMode::NativeVideo);
        assert!(v.has_preview);
        assert_eq!(v.tags, vec!["Space".to_string(), "4K".to_string()]);

        let s = by_id.get("1002").unwrap();
        assert_eq!(s.item_type, WorkshopItemType::Scene);
        assert_eq!(s.playback_mode, WorkshopPlaybackMode::PreviewAmbientFallback);

        // Verify ks-media serves workshop /1001/media (206) and /1002/preview (200)
        let conn = open_memory().unwrap();
        let state = build_test_app_state(conn, dir.path().join("data"));
        let req_w_vid = tauri::http::Request::builder()
            .method("GET")
            .uri("http://ks-media.localhost/workshop/1001/media")
            .header("Range", "bytes=0-15")
            .body(Vec::new())
            .unwrap();
        let resp_w_vid = handle_ks_media_request(&state, &req_w_vid);
        assert_eq!(resp_w_vid.status().as_u16(), 206);
        assert_eq!(resp_w_vid.body().len(), 16);

        let req_w_prev = tauri::http::Request::builder()
            .method("GET")
            .uri("ks-media://localhost/workshop/1002/preview")
            .body(Vec::new())
            .unwrap();
        let resp_w_prev = handle_ks_media_request(&state, &req_w_prev);
        assert_eq!(resp_w_prev.status().as_u16(), 200);
        assert_eq!(resp_w_prev.headers().get("Content-Type").unwrap(), "image/png");
    }

    #[test]
    fn ks_media_serves_full_200_for_large_unranged_static_images_and_restricts_cors_origins() {
        let dir = tempdir().unwrap();
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let conn = open_memory().unwrap();
        let state = build_test_app_state(conn, data_dir);

        // 17 MiB PNG (> old 16 MiB unranged cutoff, <= 25 MiB MAX_WALLPAPER_BYTES)
        let large_len = 17 * 1024 * 1024;
        let mut large_png = minimal_png_bytes(3840, 2160);
        large_png.resize(large_len, 0xAB);
        let src_png = dir.path().join("uhd_wallpaper.png");
        std::fs::write(&src_png, &large_png).unwrap();

        let rec = wallpaper_import_from_state(&state, src_png.to_str().unwrap()).unwrap();
        assert_eq!(rec.bytes_size, large_len as u64);

        let req_img = tauri::http::Request::builder()
            .method("GET")
            .uri(format!("http://ks-media.localhost/local/{}", rec.id))
            .header("Origin", "http://tauri.localhost")
            .body(Vec::new())
            .unwrap();
        let resp_img = handle_ks_media_request(&state, &req_img);
        assert_eq!(resp_img.status().as_u16(), 200);
        assert_eq!(resp_img.body().len(), large_len);
        assert_eq!(
            resp_img.headers().get("Access-Control-Allow-Origin").unwrap(),
            "http://tauri.localhost"
        );

        let req_dev = tauri::http::Request::builder()
            .method("OPTIONS")
            .uri(format!("http://ks-media.localhost/local/{}", rec.id))
            .header("Origin", "http://localhost:1420")
            .body(Vec::new())
            .unwrap();
        let resp_dev = handle_ks_media_request(&state, &req_dev);
        assert_eq!(resp_dev.status().as_u16(), 204);
        assert_eq!(
            resp_dev.headers().get("Access-Control-Allow-Origin").unwrap(),
            "http://localhost:1420"
        );

        for untrusted in ["https://evil.example", "http://ks-sandbox.localhost", "null"] {
            let req_bad = tauri::http::Request::builder()
                .method("GET")
                .uri(format!("http://ks-media.localhost/local/{}", rec.id))
                .header("Origin", untrusted)
                .body(Vec::new())
                .unwrap();
            let resp_bad = handle_ks_media_request(&state, &req_bad);
            assert_eq!(resp_bad.status().as_u16(), 403);
            assert!(resp_bad.headers().get("Access-Control-Allow-Origin").is_none());
        }
    }

    #[test]
    fn workshop_rescan_atomically_replaces_asset_cache_and_evicts_uninstalled_items() {
        let _guard = workshop_scan_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = tempdir().unwrap();
        let custom_root = dir.path().join("custom_workshop");
        let item_a = custom_root.join("2001");
        let item_b = custom_root.join("2002");
        std::fs::create_dir_all(&item_a).unwrap();
        std::fs::create_dir_all(&item_b).unwrap();

        for (item_dir, title) in [(&item_a, "First"), (&item_b, "Second")] {
            std::fs::write(item_dir.join("preview.png"), minimal_png_bytes(32, 32)).unwrap();
            std::fs::write(
                item_dir.join("project.json"),
                format!(r#"{{"title":"{title}","type":"scene","preview":"preview.png"}}"#),
            )
            .unwrap();
        }

        let first_scan =
            wallpaper_engine_scan_with_roots(&[], std::slice::from_ref(&custom_root), false);
        assert_eq!(first_scan.items.len(), 2);
        assert!(workshop_asset_cache().lock().unwrap().contains_key("2001"));

        std::fs::remove_dir_all(&item_a).unwrap();
        let second_scan =
            wallpaper_engine_scan_with_roots(&[], std::slice::from_ref(&custom_root), false);
        assert_eq!(second_scan.items.len(), 1);
        assert_eq!(second_scan.items[0].id, "2002");
        assert!(!workshop_asset_cache().lock().unwrap().contains_key("2001"));
    }
}
