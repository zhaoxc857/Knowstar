//! The DB row owns the image. No external files or pending assets survive cancellation.
use super::types::{LocalProfile, ProfileInput};
use crate::error::{AppError, AppResult};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, Limits};
use rusqlite::{Connection, params};
use std::io::Cursor;

const MAX: usize = 5 * 1024 * 1024;

fn data_url(png: Vec<u8>) -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(png))
}

fn sanitize(input: &str) -> AppResult<Vec<u8>> {
    let bad = || AppError::new("profile_avatar", "Invalid or oversized local image");
    let (mime, data) = input.split_once(',').ok_or_else(bad)?;
    let expected = match mime {
        "data:image/png;base64" => ImageFormat::Png,
        "data:image/jpeg;base64" => ImageFormat::Jpeg,
        "data:image/webp;base64" => ImageFormat::WebP,
        _ => return Err(bad()),
    };
    if data.len() > MAX.div_ceil(3) * 4 {
        return Err(bad());
    }
    let bytes = STANDARD.decode(data).map_err(|_| bad())?;
    if bytes.len() > MAX || image::guess_format(&bytes).ok() != Some(expected) {
        return Err(bad());
    }
    let reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(&bytes), expected);
        let mut limits = Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        reader
    };
    let (w, h) = reader().into_dimensions().map_err(|_| bad())?;
    let side = w.min(h);
    if side == 0 || u64::from(w) * u64::from(h) > 16 * 1024 * 1024 {
        return Err(bad());
    }
    let cropped =
        reader()
            .decode()
            .map_err(|_| bad())?
            .crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let icon = if side > 512 {
        cropped.thumbnail_exact(512, 512)
    } else {
        cropped
    };
    let mut out = Cursor::new(Vec::new());
    icon.to_rgba8()
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|_| bad())?;
    Ok(out.into_inner())
}

pub fn prepare(input: &str) -> AppResult<String> {
    sanitize(input).map(data_url)
}

pub fn get(c: &Connection) -> AppResult<LocalProfile> {
    Ok(c.query_row("SELECT workspace_id,nickname,signature,avatar,revision,created_at,updated_at FROM local_profile WHERE id=1",[],|r| {
        Ok(LocalProfile{workspace_id:r.get(0)?,nickname:r.get(1)?,signature:r.get(2)?,
        avatar:r.get::<_,Option<Vec<u8>>>(3)?.map(data_url),revision:r.get(4)?,created_at:r.get(5)?,updated_at:r.get(6)?})
    })?)
}

pub fn save(c: &Connection, p: &ProfileInput, now: i64) -> AppResult<LocalProfile> {
    let name = p.nickname.trim();
    if !(1..=24).contains(&name.chars().count())
        || p.signature.chars().count() > 120
        || p.nickname
            .chars()
            .chain(p.signature.chars())
            .any(char::is_control)
    {
        return Err(AppError::new(
            "profile_invalid",
            "Invalid nickname or signature",
        ));
    }
    let avatar = p.avatar.as_deref().map(sanitize).transpose()?;
    if c.execute("UPDATE local_profile SET nickname=?1,signature=?2,avatar=?3,updated_at=?4,revision=revision+1
        WHERE id=1 AND revision=?5",params![name,p.signature,avatar,now,p.expected_revision])?!=1 {
        return Err(AppError::new("study_stale","Profile changed in another window"));
    }
    get(c)
}
