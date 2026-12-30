//! Local parser handoff. No source paths supplied by IPC are accepted here.
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;

use crate::error::{AppError, AppResult};
use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_IMAGE: u64 = super::MAX_EXTRACTED_IMAGE_RAW_BYTES as u64;
const MAX_TOTAL: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceManifest {
    pub version: u8,
    pub pages: Vec<SourcePage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SourcePage {
    pub page: i32,
    pub reader_page: Option<i32>,
    pub text: String,
    pub hidden: bool,
    pub warnings: Vec<String>,
    pub figures: Vec<SourceFigure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceFigure {
    pub ord: usize,
    pub file: String,
    pub role: String,
    pub mime: String,
    // Populated only after validating the bytes on disk, never from JSON.
    #[serde(skip)]
    pub sha256: String,
    #[serde(skip)]
    pub byte_len: u64,
}

fn invalid() -> AppError {
    AppError::parse_failed("Invalid source manifest or original image")
}

pub(crate) fn bounded_read(path: &Path, limit: u64) -> AppResult<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid());
    }
    Ok(bytes)
}

pub(crate) fn bitmap_format(ext: &str) -> Option<(ImageFormat, &'static str)> {
    Some(match ext {
        "png" => (ImageFormat::Png, "image/png"),
        "jpg" | "jpeg" => (ImageFormat::Jpeg, "image/jpeg"),
        "gif" => (ImageFormat::Gif, "image/gif"),
        "webp" => (ImageFormat::WebP, "image/webp"),
        "bmp" => (ImageFormat::Bmp, "image/bmp"),
        _ => return None,
    })
}

pub(crate) fn bitmap_mime(bytes: &[u8], ext: &str) -> AppResult<&'static str> {
    let (format, mime) = bitmap_format(ext).ok_or_else(invalid)?;
    if bytes.len() as u64 > MAX_IMAGE || image::guess_format(bytes).ok() != Some(format) {
        return Err(invalid());
    }
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| invalid())?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > super::MAX_EXTRACTED_IMAGE_PIXELS {
        return Err(invalid());
    }
    ImageReader::with_format(Cursor::new(bytes), format)
        .decode()
        .map_err(|_| invalid())?;
    Ok(mime)
}

impl SourceManifest {
    pub(super) fn write(&self, root: &Path) -> AppResult<()> {
        std::fs::write(root.join("source-v1.json"), serde_json::to_vec(self)?)?;
        Ok(())
    }

    pub(crate) fn read(root: &Path) -> AppResult<Self> {
        let root = root.canonicalize()?;
        let mut manifest: Self =
            serde_json::from_slice(&bounded_read(&root.join("source-v1.json"), MAX_MANIFEST)?)
                .map_err(|_| invalid())?;
        if manifest.version != 1 {
            return Err(invalid());
        }
        let mut reader = 0;
        let mut total = 0;
        let mut verified = HashMap::<String, (String, u64, String)>::new();
        for (idx, page) in manifest.pages.iter_mut().enumerate() {
            if page.page as usize != idx + 1
                || page.hidden && page.reader_page.is_some()
                || page.reader_page.is_none() && (!page.text.is_empty() || !page.figures.is_empty())
                || page.warnings.iter().any(|s| {
                    s.is_empty()
                        || s.len() > 96
                        || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                })
            {
                return Err(invalid());
            }
            if let Some(n) = page.reader_page {
                reader += 1;
                if n != reader {
                    return Err(invalid());
                }
            }
            for (ord, fig) in page.figures.iter_mut().enumerate() {
                if fig.ord != ord || !matches!(fig.role.as_str(), "embedded" | "page_render") {
                    return Err(invalid());
                }
                if !verified.contains_key(&fig.file) {
                    let (stem, ext) = fig
                        .file
                        .strip_prefix("figures/")
                        .and_then(|s| s.rsplit_once('.'))
                        .ok_or_else(invalid)?;
                    if stem.is_empty()
                        || !stem
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                        || !ext.bytes().all(|c| c.is_ascii_alphanumeric())
                    {
                        return Err(invalid());
                    }
                    let path = root.join(&fig.file);
                    if path.canonicalize()? != path {
                        return Err(invalid());
                    }
                    let bytes = bounded_read(&path, MAX_IMAGE)?;
                    let len = bytes.len() as u64;
                    total += len;
                    if total > MAX_TOTAL {
                        return Err(invalid());
                    }
                    let mime = bitmap_mime(&bytes, ext)?;
                    verified.insert(
                        fig.file.clone(),
                        (format!("{:x}", Sha256::digest(bytes)), len, mime.into()),
                    );
                }
                let (sha, len, mime) = &verified[&fig.file];
                if mime != &fig.mime {
                    return Err(invalid());
                }
                fig.sha256 = sha.clone();
                fig.byte_len = *len;
            }
        }
        Ok(manifest)
    }
}

#[derive(Default)]
pub(super) struct FigureStore {
    total: u64,
    files: HashMap<String, String>,
}

impl FigureStore {
    pub(super) fn save(
        &mut self,
        root: &Path,
        page: &mut SourcePage,
        path: &str,
        bytes: &[u8],
    ) -> AppResult<()> {
        let ext = path
            .rsplit_once('.')
            .map(|(_, s)| s.to_ascii_lowercase())
            .unwrap_or_default();
        let Ok(mime) = bitmap_mime(bytes, &ext) else {
            page.warnings.push("unsupported_image".into());
            return Ok(());
        };
        let sha = format!("{:x}", Sha256::digest(bytes));
        let file = if let Some(file) = self.files.get(&sha) {
            file.clone()
        } else {
            if self.total + bytes.len() as u64 > MAX_TOTAL {
                page.warnings.push("oversized_image".into());
                return Ok(());
            }
            self.total += bytes.len() as u64;
            std::fs::create_dir_all(root.join("figures"))?;
            let file = format!("figures/{sha}.{ext}");
            std::fs::write(root.join(&file), bytes)?;
            self.files.insert(sha.clone(), file.clone());
            file
        };
        page.figures.push(SourceFigure {
            ord: page.figures.len(),
            file,
            role: "embedded".into(),
            mime: mime.into(),
            sha256: sha,
            byte_len: bytes.len() as u64,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_traversal_bad_ord_spoof_and_over_limit_image() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("figures")).unwrap();
        let file = root.join("figures/a.png");
        let mut manifest = serde_json::json!({"version":1,"pages":[{
            "page":1,"readerPage":1,"text":"","hidden":false,"warnings":[],
            "figures":[{"ord":0,"file":"figures/a.png","mime":"image/png","role":"embedded"}]
        }]});
        let check = |v: &serde_json::Value| {
            std::fs::write(root.join("source-v1.json"), v.to_string()).unwrap();
            crate::sidecar::read_source_manifest(root)
        };
        image::RgbImage::new(2, 2).save(&file).unwrap();
        check(&manifest).unwrap();
        let f = &mut manifest["pages"][0]["figures"][0];
        f["ord"] = 1.into();
        assert!(check(&manifest).is_err());
        manifest["pages"][0]["figures"][0]["ord"] = 0.into();
        manifest["pages"][0]["figures"][0]["file"] = "figures/../figures/a.png".into();
        assert!(check(&manifest).is_err());
        manifest["pages"][0]["figures"][0]["file"] = "figures/a.png".into();
        std::fs::write(&file, b"<svg/>").unwrap();
        assert!(check(&manifest).is_err());
        std::fs::File::create(&file)
            .unwrap()
            .set_len(33 * 1024 * 1024)
            .unwrap();
        assert!(check(&manifest).is_err());
    }
}
