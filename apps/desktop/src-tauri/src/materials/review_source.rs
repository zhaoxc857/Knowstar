//! Read physical pages and occurrences in one SQLite snapshot. No parser or
//! filesystem is needed to quote or select a range.
use super::source_store;
pub(crate) use super::source_store::valid_image_entry;
use crate::error::{AppError, AppResult};
use crate::parsers::source_manifest::SourceFigure;
use crate::review_contract::{SourceRange, SourceUnit};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceListReq {
    pub material_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSummary {
    pub material_id: String,
    pub revision: String,
    pub title: String,
    pub page_count: i32,
    pub pages: Vec<PageSummary>,
    pub chapters: Vec<ChapterSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_preview: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageSummary {
    pub page: i32,
    pub reader_page: Option<i32>,
    pub state: String,
    pub image_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recognized: Option<bool>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterSummary {
    pub id: String,
    pub title: String,
    pub start_page: i32,
    pub end_page: i32,
    pub origin: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageReq {
    pub material_id: String,
    pub revision: String,
    pub image_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageResult {
    pub data_uri: String,
}

pub(crate) struct ImageDescriptor(SourceFigure);

fn invalid() -> AppError {
    AppError::new(
        "review_scope_invalid",
        "Invalid physical page range or source",
    )
}
fn unavailable() -> AppError {
    AppError::new("review_image_unavailable", "Original image unavailable")
}

fn snapshot<T>(conn: &Connection, read: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
    if !conn.is_autocommit() {
        return read(conn);
    }
    let tx = conn.unchecked_transaction()?;
    let value = read(&tx)?;
    tx.commit()?;
    Ok(value)
}

fn header(conn: &Connection, id: &str) -> AppResult<SourceSummary> {
    conn.query_row(
        "SELECT m.title,COALESCE(s.revision,''),COALESCE(s.page_count,0),
         CASE WHEN m.kind='pdf' AND m.page_count=s.page_count AND m.sha256=s.source_sha
           AND length(m.sha256)=64 AND m.sha256 NOT GLOB '*[^a-fA-F0-9]*' THEN 1 END
        FROM material m JOIN course c ON c.id=m.course_id
        LEFT JOIN rs_source s ON s.material_id=m.id AND s.is_current=1 AND s.page_count>0
        WHERE m.id=?1 AND m.deleted_at IS NULL AND m.parse_status='ready'
          AND c.deleted_at IS NULL AND c.is_implicit<>2",
        [id],
        |r| {
            Ok(SourceSummary {
                material_id: id.to_string(),
                title: r.get(0)?,
                revision: r.get(1)?,
                page_count: r.get(2)?,
                pdf_preview: r.get(3)?,
                chapters: Vec::new(),
                pages: Vec::new(),
            })
        },
    )
    .optional()?
    .ok_or_else(invalid)
}

// A page render is input for opt-in recognition only. It cannot stand in for
// an original figure or alter its position among repeated occurrences.
fn original_ids(
    conn: &Connection,
    id: &str,
    rev: &str,
    page: i32,
    state: &str,
) -> AppResult<Vec<String>> {
    if state == "hidden" {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT image_id FROM rs_page_image WHERE material_id=?1
       AND revision=?2 AND page=?3 AND role='embedded' ORDER BY ord",
    )?;
    Ok(stmt
        .query_map(params![id, rev, page], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}

pub(crate) fn source_list(conn: &Connection, req: SourceListReq) -> AppResult<Vec<SourceSummary>> {
    snapshot(conn, |conn| {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for id in req.material_ids {
            if id.trim().is_empty() {
                return Err(invalid());
            }
            if !seen.insert(id.clone()) {
                continue;
            }
            let mut item = header(conn, &id)?;
            if item.revision.is_empty() {
                result.push(item);
                continue;
            }
            let can_render = super::review_pdf::Pdf::lookup(conn, &id, &item.revision)?.is_some();
            let mut stmt = conn.prepare_cached(
                "SELECT page,reader_page,state,warnings_json,
                 CASE WHEN state IN ('ready','partial') AND length(trim(recognition_text))>0 THEN 1 END
                FROM rs_page WHERE material_id=?1 AND revision=?2 ORDER BY page",
            )?;
            let mut rows = stmt.query(params![id, item.revision])?;
            let mut last_reader = 0;
            while let Some(row) = rows.next()? {
                let page: i32 = row.get(0)?;
                let reader_page: Option<i32> = row.get(1)?;
                let state: String = row.get(2)?;
                if page != item.pages.len() as i32 + 1 || page > item.page_count {
                    return Err(invalid());
                }
                if let Some(n) = reader_page {
                    if state == "hidden" || n != last_reader + 1 || n > page {
                        return Err(invalid());
                    }
                    last_reader = n;
                }
                let mut warnings: Vec<String> =
                    serde_json::from_str(&row.get::<_, String>(3)?).map_err(|_| invalid())?;
                if can_render
                    && reader_page == Some(page)
                    && state != "hidden"
                    && !warnings.iter().any(|w| w == "page_render")
                {
                    // This is an available recognition input, never an original figure.
                    warnings.push("pdf_page_render".to_string());
                }
                item.pages.push(PageSummary {
                    page,
                    reader_page,
                    image_ids: original_ids(conn, &id, &item.revision, page, &state)?,
                    recognized: row.get(4)?,
                    warnings,
                    state,
                });
            }
            if item.pages.len() != item.page_count as usize {
                return Err(invalid());
            }
            let mut chapters = conn.prepare_cached(
                "SELECT id,title,start_page,end_page,origin FROM rs_chapter
                WHERE material_id=?1 AND revision=?2 ORDER BY ord,id",
            )?;
            item.chapters = chapters
                .query_map(params![id, item.revision], |row| {
                    Ok(ChapterSummary {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        start_page: row.get(2)?,
                        end_page: row.get(3)?,
                        origin: row.get(4)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            if item
                .chapters
                .iter()
                .any(|c| c.end_page > item.page_count || c.title.trim().is_empty())
            {
                return Err(invalid());
            }
            result.push(item);
        }
        Ok(result)
    })
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChapterReq {
    pub material_id: String,
    pub revision: String,
    pub title: String,
    pub start_page: i32,
    pub end_page: i32,
}

// A page index is cheap and contains no OCR text. Retrieve a single visible
// transcript only after the user asks to compare it with the source.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscriptReq {
    pub material_id: String,
    pub revision: String,
    pub page: i32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptResult {
    pub material_id: String,
    pub revision: String,
    pub page: i32,
    pub text: String,
    pub edited: bool,
}

fn current_transcript(
    conn: &Connection,
    req: &TranscriptReq,
) -> AppResult<(TranscriptResult, bool)> {
    let source = header(conn, &req.material_id)?;
    if source.revision != req.revision {
        return Err(AppError::new(
            "review_source_stale",
            "Source revision has changed",
        ));
    }
    if req.revision.is_empty() || req.page < 1 || req.page > source.page_count {
        return Err(invalid());
    }
    let (text, json, mapped): (String, String, bool) = conn
        .query_row(
            "SELECT p.recognition_text,p.warnings_json,p.reader_page IS p.page
         FROM rs_page p JOIN rs_source s USING(material_id,revision)
         JOIN material m ON m.id=s.material_id
         WHERE p.material_id=?1 AND p.revision=?2 AND p.page=?3 AND s.is_current=1
           AND s.source_sha=m.sha256 AND p.state IN ('ready','partial')
           AND length(trim(p.recognition_text))>0",
            params![req.material_id, req.revision, req.page],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(invalid)?;
    let warnings: Vec<String> = serde_json::from_str(&json).map_err(|_| invalid())?;
    Ok((
        TranscriptResult {
            material_id: req.material_id.clone(),
            revision: req.revision.clone(),
            page: req.page,
            text,
            edited: warnings.iter().any(|s| s == source_store::EDITED),
        },
        mapped && source.pdf_preview == Some(true),
    ))
}

pub(crate) fn transcript_get(
    conn: &Connection,
    req: &TranscriptReq,
) -> AppResult<TranscriptResult> {
    snapshot(conn, |conn| {
        current_transcript(conn, req).map(|(item, _)| item)
    })
}

pub(crate) fn transcript_save(
    conn: &mut Connection,
    req: TranscriptReq,
    text: &str,
) -> AppResult<TranscriptResult> {
    let text = text.trim();
    if text.is_empty()
        || text.len() > 65_536
        || text.contains('\0')
        || text.eq_ignore_ascii_case("[unclear]")
    {
        return Err(invalid());
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (mut item, pdf_page) = current_transcript(&tx, &req)?;
    if item.text.trim() != text {
        item.revision = fork_revision(&tx, &req.material_id, &req.revision)?;
        source_store::write_transcript(
            &tx,
            &req.material_id,
            &item.revision,
            req.page,
            text,
            pdf_page,
            true,
        )?;
        item.text = text.to_owned();
        item.edited = true;
    }
    tx.commit()?;
    Ok(item)
}

// Reuse the same immutable base for manual edits and confirmed preparation.
// Only unclaimed quotes expire. A running owner checks its base before publishing.
pub(super) fn fork_revision(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    base: &str,
) -> AppResult<String> {
    let next = uuid::Uuid::now_v7().to_string();
    if tx.execute(
        "UPDATE rs_source SET is_current=0 WHERE material_id=?1 AND revision=?2 AND is_current=1",
        params![id, base],
    )? != 1
    {
        return Err(AppError::new(
            "review_source_stale",
            "Source revision has changed",
        ));
    }
    tx.execute("INSERT INTO rs_source(material_id,revision,parent_revision,source_sha,parser_version,page_count,is_current,created_at)
        SELECT material_id,?3,revision,source_sha,parser_version,page_count,1,?4 FROM rs_source
        WHERE material_id=?1 AND revision=?2",params![id,base,next,crate::db::now_millis()])?;
    tx.execute("INSERT INTO rs_page(material_id,revision,page,reader_page,state,local_text,recognition_text,page_digest,chunk_ids_json,warnings_json)
        SELECT material_id,?3,page,reader_page,state,local_text,recognition_text,page_digest,chunk_ids_json,warnings_json
        FROM rs_page WHERE material_id=?1 AND revision=?2",params![id,base,next])?;
    tx.execute("INSERT INTO rs_page_image(material_id,revision,page,ord,image_id,role)
        SELECT material_id,?3,page,ord,image_id,role FROM rs_page_image WHERE material_id=?1 AND revision=?2",params![id,base,next])?;
    tx.execute("INSERT INTO rs_chapter(material_id,revision,id,origin,title,start_page,end_page,ord)
        SELECT material_id,?3,id,origin,title,start_page,end_page,ord FROM rs_chapter WHERE material_id=?1 AND revision=?2",params![id,base,next])?;
    tx.execute("UPDATE rs_prepare_quote SET state='expired' WHERE state='quoted'
        AND quote_id IN (SELECT quote_id FROM rs_prepare_item WHERE material_id=?1 AND revision=?2)",params![id,base])?;
    Ok(next)
}

pub(crate) fn chapter_save(conn: &mut Connection, req: ChapterReq) -> AppResult<SourceSummary> {
    let title = req.title.trim();
    if title.is_empty()
        || req.start_page < 1
        || req.start_page > req.end_page
        || req.revision.trim().is_empty()
    {
        return Err(invalid());
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let summary = || {
        source_list(
            &tx,
            SourceListReq {
                material_ids: vec![req.material_id.clone()],
            },
        )?
        .pop()
        .ok_or_else(invalid)
    };
    let old = summary()?;
    if old.revision != req.revision {
        return Err(AppError::new(
            "review_source_stale",
            "Source revision has changed",
        ));
    }
    if req.end_page > old.page_count
        || old.pages[(req.start_page - 1) as usize..req.end_page as usize]
            .iter()
            .all(|p| p.state == "hidden")
    {
        return Err(invalid());
    }
    if old.chapters.iter().any(|c| {
        c.origin == "manual"
            && c.title == title
            && c.start_page == req.start_page
            && c.end_page == req.end_page
    }) {
        tx.commit()?;
        return Ok(old);
    }
    let revision = fork_revision(&tx, &req.material_id, &req.revision)?;
    tx.execute(
        "INSERT INTO rs_chapter(material_id,revision,id,origin,title,start_page,end_page,ord)
        SELECT ?1,?2,?3,'manual',?4,?5,?6,COALESCE(MAX(ord)+1,0) FROM rs_chapter
        WHERE material_id=?1 AND revision=?2",
        params![
            req.material_id,
            revision,
            uuid::Uuid::now_v7().to_string(),
            title,
            req.start_page,
            req.end_page
        ],
    )?;
    let updated = summary()?;
    tx.commit()?;
    Ok(updated)
}

pub(crate) fn resolve_sources(
    conn: &Connection,
    ranges: &[SourceRange],
) -> AppResult<Vec<SourceUnit>> {
    snapshot(conn, |conn| {
        for r in ranges {
            if !r.valid() {
                return Err(invalid());
            }
            let source = header(conn, &r.material_id)?;
            if source.revision != r.revision {
                return Err(AppError::new(
                    "review_source_stale",
                    "Source revision has changed",
                ));
            }
            if r.end_page > source.page_count {
                return Err(invalid());
            }
        }
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        let mut pages=conn.prepare("SELECT page,reader_page,state,page_digest,local_text,recognition_text,chunk_ids_json,warnings_json
            FROM rs_page WHERE material_id=?1 AND revision=?2 AND page BETWEEN ?3 AND ?4 ORDER BY page")?;
        for r in ranges {
            let mut rows =
                pages.query(params![r.material_id, r.revision, r.start_page, r.end_page])?;
            for page in r.start_page..=r.end_page {
                let row = rows.next()?.ok_or_else(invalid)?;
                if row.get::<_, i32>(0)? != page {
                    return Err(invalid());
                }
                if !seen.insert((&r.material_id, page)) {
                    continue;
                }
                let state: String = row.get(2)?;
                let (mut text, mut chunk_ids) = (String::new(), Vec::new());
                if state != "hidden" {
                    text = row.get(4)?;
                    if let Some(extra) = row
                        .get::<_, Option<String>>(5)?
                        .filter(|s| !s.trim().is_empty())
                    {
                        let warnings: Vec<String> = serde_json::from_str(&row.get::<_, String>(7)?)
                            .map_err(|_| invalid())?;
                        if warnings.iter().any(|s| s == source_store::EDITED) {
                            text.push_str("\n\n");
                            text.push_str(source_store::CORRECTION_LABEL);
                        } else {
                            text.push_str("\n\n[Supplemental recognition]\n");
                        }
                        text.push_str(&extra);
                    }
                    chunk_ids =
                        serde_json::from_str(&row.get::<_, String>(6)?).map_err(|_| invalid())?;
                }
                result.push(SourceUnit {
                    material_id: r.material_id.clone(),
                    revision: r.revision.clone(),
                    page,
                    reader_page: row.get(1)?,
                    page_digest: row.get(3)?,
                    text,
                    chunk_ids,
                    image_ids: original_ids(conn, &r.material_id, &r.revision, page, &state)?,
                    state,
                });
            }
        }
        if result.iter().all(|p| p.state == "hidden") {
            return Err(invalid());
        }
        Ok(result)
    })
}

pub(crate) fn image_descriptor(conn: &Connection, req: ImageReq) -> AppResult<ImageDescriptor> {
    let descriptor = conn
        .query_row(
            "SELECT i.rel_path,pi.role,i.mime,i.sha256,i.byte_len
       FROM rs_page_image pi JOIN rs_image i USING(material_id,image_id)
       JOIN rs_page p USING(material_id,revision,page)
       JOIN rs_source s USING(material_id,revision)
       JOIN material m ON m.id=pi.material_id JOIN course c ON c.id=m.course_id
       WHERE pi.material_id=?1 AND pi.revision=?2 AND pi.image_id=?3
         AND pi.role='embedded' AND p.state<>'hidden' AND p.page<=s.page_count
         AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2 LIMIT 1",
            params![req.material_id, req.revision, req.image_id],
            |r| {
                Ok(ImageDescriptor(SourceFigure {
                    file: r.get(0)?,
                    role: r.get(1)?,
                    mime: r.get(2)?,
                    sha256: r.get(3)?,
                    byte_len: r.get::<_, u32>(4)? as u64,
                    ord: 0,
                }))
            },
        )
        .map_err(|_| unavailable())?;
    let fig = &descriptor.0;
    if !valid_image_entry(&fig.file, &fig.sha256, &fig.mime, fig.byte_len as i64)
        || fig.file.split('/').nth(3) != Some(fig.role.as_str())
    {
        return Err(unavailable());
    }
    Ok(descriptor)
}

pub(crate) fn read_image(root: &Path, descriptor: &ImageDescriptor) -> AppResult<ImageResult> {
    let fig = &descriptor.0;
    let bytes = source_store::checked_image(root, fig).map_err(|_| unavailable())?;
    Ok(ImageResult {
        data_uri: format!("data:{};base64,{}", fig.mime, STANDARD.encode(&bytes)),
    })
}

#[cfg(test)]
pub(crate) fn image_get(conn: &Connection, root: &Path, req: ImageReq) -> AppResult<ImageResult> {
    read_image(root, &image_descriptor(conn, req)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::review_contract::SourceRange;
    use rusqlite::Connection;
    use sha2::{Digest, Sha256};

    fn fixture() -> Connection {
        let db = open_memory().unwrap();
        seed(&db);
        db
    }

    #[test]
    fn pdf_preview_requires_an_exact_current_material_and_page_map() {
        let db = fixture();
        let available =
            || serde_json::to_value(header(&db, "m").unwrap()).unwrap()["pdfPreview"] == true;
        assert!(!available());
        let hash = "a".repeat(64);
        db.execute(
            "UPDATE material SET sha256=?1,page_count=5 WHERE id='m'",
            [&hash],
        )
        .unwrap();
        assert!(!available());
        db.execute(
            "UPDATE rs_source SET source_sha=?1 WHERE material_id='m'",
            [&hash],
        )
        .unwrap();
        assert!(available());
        db.execute_batch("UPDATE material SET page_count=3 WHERE id='m'")
            .unwrap();
        assert!(!available());
        db.execute_batch("UPDATE material SET page_count=5,kind='pptx' WHERE id='m'")
            .unwrap();
        assert!(!available());
    }

    fn seed(db: &Connection) {
        db.execute_batch("
          INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('c','Course',0,0,0);
          INSERT INTO material(id,course_id,kind,title,file_path,sha256,page_count,parse_status,created_at,updated_at)
            VALUES('m','c','pdf','First','a.pdf','abc',3,'ready',0,0),('old','c','pdf','Legacy','b.pdf','def',1,'ready',0,0);
          INSERT INTO rs_source VALUES('m','v',NULL,'abc','version',5,1,0);
          INSERT INTO rs_page VALUES
            ('m','v',1,1,'ready','local','recognition','a','[]','[]'),
            ('m','v',2,NULL,'hidden','secret',NULL,'b','[\"secret\"]','[]'),
            ('m','v',3,NULL,'unreadable','',NULL,'c','[]','[\"missing_slide\"]'),
            ('m','v',4,2,'ready','',NULL,'d','[\"shared\"]','[]'),
            ('m','v',5,3,'ready','UNIQUE_SENTINEL',NULL,'e','[\"shared\"]','[]');
          INSERT INTO rs_chapter VALUES('m','v','chapter','local','Start',1,4,0);
          INSERT INTO rs_image VALUES('m','a','sha','path','image/png',1),('m','b','sha','path','image/png',1),('m','r','sha','path','image/png',1);
          INSERT INTO rs_page_image VALUES('m','v',4,0,'b','embedded'),('m','v',4,1,'a','embedded'),('m','v',4,2,'r','page_render');
        ").unwrap();
        db.execute(
            "UPDATE rs_page SET local_text=?1 WHERE page=4",
            ["讲".repeat(40000)],
        )
        .unwrap();
    }

    fn reading(page: i32) -> TranscriptReq {
        TranscriptReq {
            material_id: "m".into(),
            revision: "v".into(),
            page,
        }
    }

    #[test]
    fn transcript_is_limited_to_one_current_visible_page_with_a_receipt() {
        let mut db = fixture();
        db.execute_batch("UPDATE rs_page SET recognition_text='hidden-private' WHERE page=2")
            .unwrap();
        let result = transcript_get(&db, &reading(1)).unwrap();
        assert_eq!(result.text, "recognition");
        assert!(!result.edited);
        for page in [-1, 0, 2, 3, 4, 5, 6] {
            assert!(transcript_get(&db, &reading(page)).is_err());
            assert!(transcript_save(&mut db, reading(page), "typed").is_err());
        }
        for text in ["", " \t", "[unclear]", "A\0B", &"字".repeat(22000)] {
            assert!(transcript_save(&mut db, reading(1), text).is_err());
        }
        assert_eq!(
            transcript_save(&mut db, reading(1), "recognition")
                .unwrap()
                .revision,
            "v"
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM rs_source", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        db.execute_batch("UPDATE course SET deleted_at=1 WHERE id='c'")
            .unwrap();
        assert!(transcript_get(&db, &reading(1)).is_err());
        assert!(transcript_save(&mut db, reading(1), "typed").is_err());
    }

    #[test]
    fn transcript_correction_forks_once_preserves_history_and_rejects_a_stale_editor() {
        let mut db = fixture();
        db.execute_batch(
            "INSERT INTO rs_prepare_quote VALUES('q','d','c','quoted',1,2);
            INSERT INTO rs_prepare_item(quote_id,ord,material_id,revision,kind,plan_json,state)
            VALUES('q',0,'m','v','outline','{}','pending');",
        )
        .unwrap();
        let before = resolve_sources(&db, &[range(1, 5)]).unwrap();
        let corrected = r"LED[2] E14. $Q_3^{n+1}=\overline{Q_3^n}$";
        let result = transcript_save(&mut db, reading(1), corrected).unwrap();
        assert_ne!(result.revision, "v");
        assert!(result.edited);
        assert_eq!(result.page, 1);
        let current = TranscriptReq {
            revision: result.revision.clone(),
            ..reading(1)
        };
        assert_eq!(transcript_get(&db, &current).unwrap().text, corrected);
        assert_eq!(
            transcript_get(&db, &reading(1)).unwrap_err().code,
            "review_source_stale"
        );
        assert_eq!(
            transcript_save(&mut db, reading(1), "old edit")
                .unwrap_err()
                .code,
            "review_source_stale"
        );
        let historical: String = db
            .query_row(
                "SELECT recognition_text FROM rs_page WHERE revision='v' AND page=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(historical, "recognition");
        let quote: String = db
            .query_row(
                "SELECT state FROM rs_prepare_quote WHERE quote_id='q'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(quote, "expired");
        let after = resolve_sources(
            &db,
            &[SourceRange {
                revision: result.revision,
                ..range(1, 5)
            }],
        )
        .unwrap();
        assert_ne!(before[0].page_digest, after[0].page_digest);
        assert_eq!(
            after[0].text,
            format!("local\n\n[Learner-corrected transcription]\n{corrected}")
        );
        for (old, new) in before.iter().zip(&after).skip(1) {
            assert_eq!(old.page_digest, new.page_digest);
            assert_eq!(old.text, new.text);
            assert_eq!(old.image_ids, new.image_ids);
        }
        assert_eq!(header(&db, "m").unwrap().revision, current.revision);
    }

    fn chapter() -> ChapterReq {
        ChapterReq {
            material_id: "m".into(),
            revision: "v".into(),
            title: "  第四页  ".into(),
            start_page: 4,
            end_page: 4,
        }
    }

    #[test]
    fn chapter_contract_matches_fixture() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../src/lib/review-fixtures/prepare.json"
        ))
        .unwrap();
        let mut value = fixture["chapter"].clone();
        let req = serde_json::from_value::<ChapterReq>(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(req).unwrap(), value);
        value["path"] = "secret".into();
        assert!(serde_json::from_value::<ChapterReq>(value).is_err());
    }

    #[test]
    fn chapter_invalidates_quote_only() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("chapter.db");
        let mut db = crate::db::open_db(&path).unwrap();
        seed(&db);
        db.execute_batch(
            "INSERT INTO rs_prepare_quote VALUES ('q','d','c','quoted',1,2);
         INSERT INTO rs_prepare_item(quote_id,ord,material_id,revision,kind,plan_json,state)
         VALUES ('q',0,'m','v','outline','{}','pending');",
        )
        .unwrap();
        let before = resolve_sources(&db, &[range(1, 5)]).unwrap();
        let saved = chapter_save(&mut db, chapter()).unwrap();
        assert_ne!(saved.revision, "v");
        assert_eq!(saved.chapters.len(), 2);
        assert_eq!(saved.chapters[1].origin, "manual");
        assert_eq!(saved.chapters[1].title, "第四页");
        drop(db);
        let mut db = crate::db::open_db(&path).unwrap();
        let current = source_list(
            &db,
            SourceListReq {
                material_ids: vec!["m".into()],
            },
        )
        .unwrap()
        .remove(0);
        assert_eq!(current.revision, saved.revision);
        assert_eq!(current.chapters[1].id, saved.chapters[1].id);
        assert_eq!(
            db.query_row(
                "SELECT state FROM rs_prepare_quote WHERE quote_id='q'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "expired"
        );
        assert_eq!(
            resolve_sources(&db, &[range(4, 4)]).unwrap_err().code,
            "review_source_stale"
        );
        let after = resolve_sources(
            &db,
            &[SourceRange {
                revision: saved.revision.clone(),
                ..range(1, 5)
            }],
        )
        .unwrap();
        for (old, new) in before.iter().zip(&after) {
            assert_eq!(old.page_digest, new.page_digest);
            assert_eq!(old.image_ids, new.image_ids);
            assert_eq!(old.text, new.text);
        }
        let duplicate = chapter_save(
            &mut db,
            ChapterReq {
                revision: saved.revision.clone(),
                ..chapter()
            },
        )
        .unwrap();
        assert_eq!(saved.revision, duplicate.revision);
        assert_eq!(saved.chapters.len(), duplicate.chapters.len());
    }

    #[test]
    fn chapter_invalid_or_interrupted_save_preserves_current_version() {
        let mut db = fixture();
        for req in [
            ChapterReq {
                title: " ".into(),
                ..chapter()
            },
            ChapterReq {
                start_page: 0,
                ..chapter()
            },
            ChapterReq {
                end_page: 6,
                ..chapter()
            },
            ChapterReq {
                end_page: 3,
                ..chapter()
            },
            ChapterReq {
                start_page: 2,
                end_page: 2,
                ..chapter()
            },
        ] {
            assert_eq!(
                chapter_save(&mut db, req).unwrap_err().code,
                "review_scope_invalid"
            );
        }
        db.execute_batch("CREATE TRIGGER reject_insert BEFORE INSERT ON rs_chapter WHEN NEW.origin='manual' BEGIN SELECT RAISE(ABORT,'abort');END;").unwrap();
        assert!(chapter_save(&mut db, chapter()).is_err());
        assert_eq!(
            source_store::current(&db, "m").unwrap().as_deref(),
            Some("v")
        );
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM rs_source", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn concurrent_chapter_save_has_one_winner() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("chapter.db");
        let db = crate::db::open_db(&path).unwrap();
        seed(&db);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let workers = ["first", "second"].map(|name| {
            let mut db = crate::db::open_db(&path).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                chapter_save(
                    &mut db,
                    ChapterReq {
                        title: name.into(),
                        ..chapter()
                    },
                )
                .map_err(|e| e.code)
            })
        });
        let results = workers.map(|worker| worker.join().unwrap());
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results
                .into_iter()
                .filter_map(Result::err)
                .collect::<Vec<_>>(),
            ["review_source_stale"]
        );
    }

    fn range(start_page: i32, end_page: i32) -> SourceRange {
        SourceRange {
            material_id: "m".into(),
            revision: "v".into(),
            start_page,
            end_page,
        }
    }

    #[test]
    fn resolves_physical_pages_once_in_request_order_without_neighbor_text() {
        let mut db = fixture();
        let tx = db.transaction().unwrap();
        let pages = resolve_sources(&tx, &[range(2, 4), range(4, 4), range(1, 1)]).unwrap();
        assert_eq!(
            pages.iter().map(|p| p.page).collect::<Vec<_>>(),
            [2, 3, 4, 1]
        );
        assert_eq!(pages[0].state, "hidden");
        assert!(
            pages[0].text.is_empty()
                && pages[0].chunk_ids.is_empty()
                && pages[0].image_ids.is_empty()
        );
        assert_eq!(pages[1].state, "unreadable");
        assert_eq!(pages[1].reader_page, None);
        assert_eq!(pages[2].text.chars().count(), 40000);
        assert!(!pages[2].text.contains("UNIQUE_SENTINEL"));
        assert_eq!(pages[2].chunk_ids, ["shared"]);
        assert_eq!(pages[2].image_ids, ["b", "a"]);
        assert_eq!(pages[2].reader_page, Some(2));
        assert!(pages[3].text.starts_with("local") && pages[3].text.ends_with("recognition"));
        let list = source_list(
            &tx,
            SourceListReq {
                material_ids: vec!["old".into(), "m".into()],
            },
        )
        .unwrap();
        assert_eq!(list[0].revision, "");
        assert_eq!(list[0].page_count, 0);
        assert!(list[0].pages.is_empty() && list[0].chapters.is_empty());
        assert_eq!(list[1].page_count, 5);
        let listed = serde_json::to_value(&list[1].pages).unwrap();
        assert_eq!(listed[0]["recognized"], true);
        assert!(listed[1].get("recognized").is_none());
        assert!(listed[3].get("recognized").is_none());
        assert!(!listed.to_string().contains("recognition"));
        assert_eq!(list[1].pages[2].warnings, ["missing_slide"]);
        assert_eq!(list[1].pages[3].image_ids, ["b", "a"]);
        assert_eq!(list[1].chapters[0].end_page, 4);
        assert_eq!(
            serde_json::to_value(&list[1]).unwrap()["pages"][3]["readerPage"],
            2
        );
    }

    #[test]
    fn rejects_invalid_stale_deleted_or_incomplete_ranges() {
        let db = fixture();
        for bad in [
            vec![],
            vec![range(2, 2)],
            vec![range(0, 1)],
            vec![range(5, 1)],
            vec![range(4, 6)],
            vec![SourceRange {
                revision: "".into(),
                ..range(1, 1)
            }],
        ] {
            assert_eq!(
                resolve_sources(&db, &bad).unwrap_err().code,
                "review_scope_invalid"
            );
        }
        let stale = SourceRange {
            revision: "older".into(),
            ..range(1, 1)
        };
        assert_eq!(
            resolve_sources(&db, &[range(1, 2), stale])
                .unwrap_err()
                .code,
            "review_source_stale"
        );
        db.execute("DELETE FROM rs_page WHERE page=3", []).unwrap();
        assert!(resolve_sources(&db, &[range(1, 4)]).is_err());
        assert!(
            source_list(
                &db,
                SourceListReq {
                    material_ids: vec!["m".into()]
                }
            )
            .is_err()
        );
        db.execute("UPDATE material SET deleted_at=1 WHERE id='m'", [])
            .unwrap();
        assert!(resolve_sources(&db, &[range(4, 5)]).is_err());
    }

    #[test]
    fn validates_backup_entries_without_accessing_files() {
        let sha = "ab".repeat(32);
        let run = uuid::Uuid::now_v7().to_string();
        let file = format!("materials/{run}/figures/embedded/{sha}.png");
        let max = crate::parsers::source_manifest::MAX_IMAGE as i64;
        assert!(valid_image_entry(&file, &sha, "image/png", max));
        let render = file
            .replace("embedded", "page_render")
            .replace(".png", ".jpeg");
        assert!(valid_image_entry(&render, &sha, "image/jpeg", 1));
        assert!(!valid_image_entry(&file, &sha, "image/jpeg", 2));
        assert!(!valid_image_entry(&file, &sha, "image/png", max + 1));
        assert!(!valid_image_entry(&file, &sha, "image/png", 0));
        assert!(!valid_image_entry(&file, &sha, "image/png", -1));
        assert!(!valid_image_entry(&file, &"ff".repeat(32), "image/png", 1));
        for bad in [
            file.replace(&run, ".."),
            file.replace(&run, "nonsense"),
            file.replace("figures", "slides"),
            file.replace("embedded", "staging"),
            file.replace(".png", ".gif"),
            file.replace(".png", ".svg"),
            file.replace("/", "\\"),
            format!("../{file}"),
            format!("{file}:suffix"),
        ] {
            assert!(!valid_image_entry(&bad, &sha, "image/png", 2));
        }
    }

    #[test]
    fn reads_only_verified_historical_occurrences() {
        let db = fixture();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = format!("materials/{}/figures/embedded", uuid::Uuid::now_v7());
        std::fs::create_dir_all(root.join(&dir)).unwrap();
        let png = root.join("sample.png");
        image::RgbImage::new(2, 2).save(&png).unwrap();
        let bytes = std::fs::read(&png).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        let file = format!("{dir}/{sha}.png");
        std::fs::write(root.join(&file), &bytes).unwrap();
        db.execute(
            "UPDATE rs_image SET rel_path=?1,byte_len=?2,sha256=?3 WHERE image_id='a'",
            rusqlite::params![file, bytes.len() as i64, sha],
        )
        .unwrap();
        db.execute_batch(
            "UPDATE rs_source SET is_current=0;
          INSERT INTO rs_source VALUES('m','v2','v','abc','version',5,1,1);",
        )
        .unwrap();
        let req = |id: &str, revision: &str| ImageReq {
            material_id: id.into(),
            revision: revision.into(),
            image_id: "a".into(),
        };
        let get = || image_get(&db, root, req("m", "v"));
        assert!(
            get()
                .unwrap()
                .data_uri
                .starts_with("data:image/png;base64,")
        );
        for bad in [req("m", "v2"), req("old", "v")] {
            assert_eq!(
                image_get(&db, root, bad).unwrap_err().code,
                "review_image_unavailable"
            );
        }
        db.execute(
            "UPDATE rs_image SET mime='image/jpeg' WHERE image_id='a'",
            [],
        )
        .unwrap();
        assert_eq!(get().unwrap_err().code, "review_image_unavailable");
        db.execute(
            "UPDATE rs_image SET mime='image/png',rel_path='../sample.png' WHERE image_id='a'",
            [],
        )
        .unwrap();
        assert_eq!(get().unwrap_err().code, "review_image_unavailable");
        db.execute(
            "UPDATE rs_image SET rel_path=?1 WHERE image_id='a'",
            [&file],
        )
        .unwrap();
        std::fs::write(root.join(&file), vec![0; bytes.len()]).unwrap();
        assert_eq!(get().unwrap_err().code, "review_image_unavailable");
        std::fs::write(root.join(&file), &bytes).unwrap();
        db.execute("UPDATE material SET deleted_at=1 WHERE id='m'", [])
            .unwrap();
        assert_eq!(get().unwrap_err().code, "review_image_unavailable");
    }
}
