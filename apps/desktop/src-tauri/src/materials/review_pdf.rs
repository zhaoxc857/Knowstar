//! On-demand full-page inputs for imported PDFs, including older revisions.
//! A slide can have nothing but artwork in its embedded raster image list.
//! The renderer, PDF digest and physical page are bound by the quote. No
//! rendered bytes or local paths are serialized into it or kept in the library.
use crate::error::{AppError, AppResult};
use crate::sidecar::ReviewRender;
use crate::state::AppState;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

fn unavailable() -> AppError {
    AppError::new(
        "review_image_unavailable",
        "Cannot render the selected PDF page",
    )
}

pub(crate) struct Pdf {
    name: String,
    sha: String,
    count: i32,
    pub(super) mode: ReviewRender,
}

impl Pdf {
    pub(crate) fn lookup(
        db: &Connection,
        material: &str,
        revision: &str,
    ) -> AppResult<Option<Self>> {
        let value = db
            .query_row(
                "SELECT m.file_path,m.sha256,s.source_sha,s.page_count FROM material m
             JOIN rs_source s ON s.material_id=m.id
             WHERE m.id=?1 AND m.kind='pdf' AND s.revision=?2 AND s.is_current=1",
                params![material, revision],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i32>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((path, sha, source, count)) = value else {
            return Ok(None);
        };
        // Older fixtures and material types without a managed original can
        // still use the pre-existing checked figures. Never follow a DB path.
        let path = Path::new(&path);
        let Some(stem) = path.file_stem().and_then(|v| v.to_str()) else {
            return Ok(None);
        };
        if !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("pdf"))
            || !uuid::Uuid::try_parse(stem).is_ok_and(|id| id.to_string() == stem)
            || sha.len() != 64
            || !sha.bytes().all(|b| b.is_ascii_hexdigit())
            || sha != source
            || count < 1
        {
            return Ok(None);
        }
        Ok(Some(Self {
            name: format!("{stem}.pdf"),
            sha,
            count,
            mode: ReviewRender::Page,
        }))
    }

    pub(super) fn identity(&self, page: i32) -> (&'static str, &str, i32, i32) {
        (self.mode.renderer(), &self.sha, page, self.count)
    }

    fn path(&self, root: &Path) -> AppResult<PathBuf> {
        let path = root.canonicalize()?.join("materials").join(&self.name);
        if path.canonicalize()? != path || !path.symlink_metadata()?.is_file() {
            return Err(unavailable());
        }
        Ok(path)
    }

    // Once per material at quote and confirmation, outside the database lock.
    pub(super) fn verify(&self, root: &Path) -> AppResult<()> {
        const LIMIT: u64 = 512 * 1024 * 1024;
        let file = std::fs::File::open(self.path(root)?)?;
        let mut hash = Sha256::new();
        if file.metadata()?.len() > LIMIT
            || std::io::copy(&mut file.take(LIMIT + 1), &mut hash)? > LIMIT
            || format!("{:x}", hash.finalize()) != self.sha
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(crate) async fn render(&self, state: &AppState, page: i32) -> AppResult<Vec<u8>> {
        self.views(state, page)
            .await?
            .into_iter()
            .next()
            .ok_or_else(unavailable)
    }

    pub(super) async fn views(&self, state: &AppState, page: i32) -> AppResult<Vec<Vec<u8>>> {
        let path = self.path(&state.data_dir).map_err(|_| unavailable())?;
        let views = state
            .sidecar
            .render_review_page(path, self.sha.clone(), page, self.count, self.mode)
            .await
            .map_err(|_| unavailable())?;
        if views.len() != self.mode.image_count() {
            return Err(unavailable());
        }
        Ok(views)
    }
}
