//! A PDF circuit can contain separate glyph bitmaps, transparent masks and
//! vector wires. Use the verified physical page for those figures and for
//! pages explicitly selected for vision. Keep the original assets as fallback.
use super::{ArtifactDetail, ReviewMeta, ReviewRef, SourceBlock, directives, grouped_pages};
use crate::materials::review_pdf::Pdf;
use crate::state::AppState;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, params};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

type Page<'a> = (&'a str, &'a str, i32);
pub(super) type Sheets<'a> = HashMap<Page<'a>, String>;

#[derive(Deserialize)]
struct Manifest {
    refs: Vec<ReviewRef>,
    pages: Vec<Snapshot>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    material_id: String,
    revision: String,
    page: i32,
    reader_page: Option<i32>,
    page_digest: String,
    keys: Vec<String>,
}

// Require the same authorization as the published page. In particular, no
// page numbers, paths or image bytes are taken from generated Markdown.
pub(super) fn plan<'a>(
    db: &Connection,
    art: &ArtifactDetail,
    meta: &'a ReviewMeta,
) -> rusqlite::Result<Vec<(Page<'a>, Pdf)>> {
    use rusqlite::OptionalExtension;
    let source: Option<String> = db
        .query_row(
            "SELECT source_json FROM rs_review_version WHERE artifact_id=?1 AND digest=?2",
            params![art.summary.id, meta.digest],
            |r| r.get(0),
        )
        .optional()?;
    let Some(manifest) = source
        .and_then(|s| serde_json::from_str::<Manifest>(&s).ok())
        .filter(|s| s.refs == meta.refs)
    else {
        return Ok(Vec::new());
    };
    let refs: HashMap<_, _> = meta.refs.iter().map(|r| (r.key.as_str(), r)).collect();
    let mut requested: HashMap<Page<'_>, HashSet<&str>> = HashMap::new();
    for (_, kind, body) in directives(&art.content_md) {
        if kind != ":::review-source" {
            continue;
        }
        let Some(block) = SourceBlock::read(body, &refs) else {
            continue;
        };
        for group in grouped_pages(&block.keys, &refs) {
            let r = group[0];
            let key = (r.material_id.as_str(), r.revision.as_str(), r.page);
            requested
                .entry(key)
                .or_default()
                .extend(group.iter().map(|v| v.key.as_str()));
        }
    }
    if requested.is_empty() {
        return Ok(Vec::new());
    }
    let mut check = db.prepare(
        "SELECT length(trim(coalesce(p.recognition_text,'')))>0, p.warnings_json,
          (SELECT count(DISTINCT i.image_id) FROM rs_page_image i
            WHERE i.material_id=p.material_id AND i.revision=p.revision AND i.page=p.page
             AND i.role='embedded' AND (SELECT count(DISTINCT x.page) FROM rs_page_image x
               WHERE x.material_id=i.material_id AND x.image_id=i.image_id
                 AND x.revision=i.revision AND x.role='embedded')<4)
        FROM rs_page p JOIN material m ON p.material_id=m.id
        WHERE p.material_id=?1 AND p.revision=?2 AND p.page=?3 AND p.reader_page=p.page
          AND p.page_digest=?4 AND p.state IN ('ready','partial') AND m.deleted_at IS NULL
          AND (m.course_id=?5 OR (?5 IS NULL AND EXISTS
            (SELECT 1 FROM plan_material WHERE plan_id=?6 AND material_id=m.id)))",
    )?;
    let mut pages = Vec::new();
    let mut fragments = Vec::new();
    for p in &manifest.pages {
        let Some(&r) = p.keys.first().and_then(|k| refs.get(k.as_str())) else {
            continue;
        };
        let id = (r.material_id.as_str(), r.revision.as_str(), r.page);
        let Some(keys) = requested.remove(&id) else {
            continue;
        };
        if id != (p.material_id.as_str(), p.revision.as_str(), p.page)
            || p.reader_page != Some(p.page)
            || p.keys.len() != keys.len()
            || !p.keys.iter().all(|k| keys.contains(k.as_str()))
        {
            continue;
        }
        let row = check
            .query_row(
                params![
                    id.0,
                    id.1,
                    id.2,
                    p.page_digest,
                    art.summary.course_id,
                    art.summary.plan_id
                ],
                |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i32>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((recognized, warnings, count)) = row else {
            continue;
        };
        let masked = serde_json::from_str::<Vec<String>>(&warnings)
            .is_ok_and(|v| v.iter().any(|w| w == "image_mask"));
        if !recognized && !masked && count < 3 {
            continue;
        }
        if let Ok(Some(pdf)) = Pdf::lookup(db, id.0, id.1) {
            if recognized {
                pages.push((id, pdf));
            } else {
                fragments.push((id, pdf));
            }
        }
    }
    pages.extend(fragments);
    Ok(pages)
}

// A combined export shares one budget. Exhaustion, missing sidecar, old
// revisions and a changed original all fall back to the embedded figures.
pub(in crate::export) struct Budget {
    attempts: usize,
    remaining: usize,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            attempts: 128,
            remaining: 32 * 1024 * 1024,
        }
    }
}
impl Budget {
    pub(super) async fn prepare<'a>(
        &mut self,
        state: &AppState,
        art: &ArtifactDetail,
        meta: &'a ReviewMeta,
    ) -> Sheets<'a> {
        let mut sheets = Sheets::new();
        let plan = {
            let Ok(db) = state.db_read() else {
                return sheets;
            };
            plan(&db, art, meta).unwrap_or_default()
        };
        let mut unavailable = HashSet::new();
        for (key, pdf) in plan {
            if self.attempts == 0 || self.remaining == 0 {
                break;
            }
            if unavailable.contains(&(key.0, key.1)) {
                continue;
            }
            self.attempts -= 1;
            let Ok(png) = pdf.render(state, key.2).await else {
                unavailable.insert((key.0, key.1));
                continue;
            };
            if png.len() > self.remaining {
                continue;
            }
            let uri = format!("data:image/png;base64,{}", STANDARD.encode(&png));
            if let Ok(uri) = super::super::image_util::inspect_raster_uri(&uri, |_| {}) {
                self.remaining -= png.len();
                sheets.insert(key, uri);
            }
        }
        sheets
    }
}
