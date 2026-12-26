//! PNGs live in their own workspace directory under the pre-existing, backed-up
//! materials tree. Only a UUID, never an IPC-provided path, selects a file.
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_WORKSPACE_BYTES: i64 = 256 * 1024 * 1024;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

pub(super) fn validate_uuid(id: &str) -> AppResult<()> {
    if id.len() != 36 || !Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id && !u.is_nil()) {
        return Err(AppError::invalid_input("Expected a canonical UUID"));
    }
    Ok(())
}

fn validate_png(bytes: &[u8]) -> AppResult<()> {
    let invalid = || AppError::invalid_input("Invalid or oversized PNG screenshot");
    if bytes.len() < 33
        || bytes.len() > MAX_BYTES
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return Err(invalid());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(invalid());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    reader.decode().map_err(|_| invalid())?;
    Ok(())
}

pub(super) fn decode_upload(data: &str) -> AppResult<Vec<u8>> {
    if data.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(AppError::invalid_input("PNG exceeds 5 MiB"));
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| AppError::invalid_input("Expected base64 PNG data"))?;
    validate_png(&bytes)?;
    Ok(bytes)
}

fn path(root: &Path, id: &str, create: bool) -> AppResult<PathBuf> {
    validate_uuid(id)?;
    let mut dir = root.canonicalize()?;
    for part in ["materials", "quick-notes"] {
        dir.push(part);
        if create && !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.file_type().is_symlink() || dir.canonicalize()? != dir {
            return Err(AppError::invalid_input(
                "Unsafe quick note attachment directory",
            ));
        }
    }
    Ok(dir.join(format!("{id}.png")))
}

#[derive(Default)]
pub(super) struct Pending(Vec<PathBuf>);

impl Pending {
    pub(super) fn store(
        &mut self,
        db: &Connection,
        root: &Path,
        id: &str,
        encoded: &str,
    ) -> AppResult<()> {
        let bytes = decode_upload(encoded)?;
        let used: i64 = db.query_row(
            "SELECT COALESCE(SUM(byte_size),0) FROM learning_quick_note_attachment",
            [],
            |r| r.get(0),
        )?;
        if used.saturating_add(bytes.len() as i64) > MAX_WORKSPACE_BYTES {
            return Err(AppError::invalid_input(
                "Quick note screenshots exceed 256 MiB",
            ));
        }
        let dest = path(root, id, true)?;
        let mut file = File::create_new(&dest)?;
        self.0.push(dest);
        file.write_all(&bytes)?;
        file.sync_all()?;
        db.execute(
            "INSERT INTO learning_quick_note_attachment (id,byte_size,sha256) VALUES (?1,?2,?3)",
            params![
                id,
                bytes.len() as i64,
                format!("{:x}", Sha256::digest(&bytes))
            ],
        )?;
        Ok(())
    }

    pub(super) fn committed(mut self) {
        self.0.clear();
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = fs::remove_file(file);
        }
    }
}

pub(super) fn read(db: &Connection, root: &Path, note_id: &str, id: &str) -> AppResult<Vec<u8>> {
    validate_uuid(note_id)?;
    validate_uuid(id)?;
    let (len, hash): (u32, String) = db.query_row(
        "SELECT a.byte_size,a.sha256 FROM learning_quick_note_attachment a
         JOIN learning_quick_note_ref r ON a.id=r.id WHERE a.id=?1 AND r.note_id=?2 AND r.kind='image'",
        params![id, note_id], |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?.ok_or_else(|| AppError::invalid_input("Attachment does not belong to this note"))?;
    let len = len as usize;
    let unavailable =
        || AppError::new("attachment_unavailable", "Screenshot is missing or damaged");
    let src = path(root, id, false).map_err(|_| unavailable())?;
    let meta = fs::symlink_metadata(&src).map_err(|_| unavailable())?;
    if !meta.is_file() || meta.len() != len as u64 || len > MAX_BYTES || src.canonicalize()? != src
    {
        return Err(unavailable());
    }
    let mut bytes = Vec::with_capacity(len);
    File::open(src)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() != len || format!("{:x}", Sha256::digest(&bytes)) != hash {
        return Err(unavailable());
    }
    validate_png(&bytes).map_err(|_| unavailable())?;
    Ok(bytes)
}
