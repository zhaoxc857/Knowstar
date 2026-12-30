use std::collections::HashSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use uuid::Uuid;

use super::{
    Metadata, QuickNote, QuickNoteListInput, QuickNoteRef, QuickNoteRefKind, QuickNoteSaveInput,
    QuickNoteSourceStatus, QuickNoteSummary, assets,
};
use crate::db::now_millis;
use crate::error::{AppError, AppResult};

const MAX_REFS: usize = 4096;
const META: &str = "n.id,n.material_id,n.material_title_snapshot,n.course_id,
    COALESCE(c.title,n.course_title_snapshot),n.title,n.revision,n.created_at,n.updated_at,n.deleted_at,
    m.id IS NULL OR c.id IS NULL,
    m.sha256 IS NOT n.material_sha256 OR EXISTS (
      SELECT 1 FROM learning_quick_note_ref x WHERE x.note_id=n.id AND x.source_material_id=m.id
      AND m.page_count>0 AND x.page_end>m.page_count
    )";
const FROM_NOTES: &str = "FROM learning_quick_note n
    LEFT JOIN material m ON m.id=n.material_id AND m.deleted_at IS NULL
    LEFT JOIN course c ON c.id=m.course_id AND c.deleted_at IS NULL AND c.is_implicit IN (0,1)";

fn status(missing: bool, changed: bool) -> QuickNoteSourceStatus {
    if missing {
        QuickNoteSourceStatus::Missing
    } else if changed {
        QuickNoteSourceStatus::Changed
    } else {
        QuickNoteSourceStatus::Available
    }
}

fn metadata(row: &Row<'_>) -> rusqlite::Result<Metadata> {
    Ok(Metadata {
        id: row.get(0)?,
        material_id: row.get(1)?,
        material_title_snapshot: row.get(2)?,
        course_id: row.get(3)?,
        course_title: row.get(4)?,
        title: row.get(5)?,
        revision: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
        deleted_at: row.get(9)?,
        source_status: status(row.get(10)?, row.get(11)?),
    })
}

fn conflict() -> AppError {
    AppError::new(
        "conflict",
        "Quick note was changed or removed. Reload before saving.",
    )
}

pub(super) fn valid_id(id: &str) -> AppResult<()> {
    if id.is_empty()
        || id.len() > 256
        || id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(AppError::invalid_input("Invalid source identifier"));
    }
    Ok(())
}

pub(super) fn list(db: &Connection, input: QuickNoteListInput) -> AppResult<Vec<QuickNoteSummary>> {
    let query = input.query.as_deref().unwrap_or_default().trim();
    if query.len() > 4096 || query.contains('\0') {
        return Err(AppError::invalid_input("Invalid search query"));
    }
    let mut stmt = db.prepare(&format!(
        "SELECT {META},substr(n.body_markdown,1,180) {FROM_NOTES}
         WHERE (n.deleted_at IS NOT NULL)=?1
           AND (?2 IS NULL OR n.material_id=?2) AND (?3 IS NULL OR n.course_id=?3)
           AND (?4='' OR instr(lower(n.title),lower(?4)) OR instr(lower(n.body_markdown),lower(?4))
               OR instr(lower(n.material_title_snapshot),lower(?4))
               OR EXISTS (SELECT 1 FROM learning_quick_note_ref q WHERE q.note_id=n.id
                          AND instr(lower(q.quote_snapshot),lower(?4))))
         ORDER BY n.updated_at DESC,n.id LIMIT ?5 OFFSET ?6"
    ))?;
    let rows = stmt.query_map(
        params![
            input.deleted,
            input.material_id,
            input.course_id,
            query,
            input.limit.unwrap_or(100).clamp(1, 500),
            input.offset.unwrap_or(0)
        ],
        |r| {
            Ok(QuickNoteSummary {
                meta: metadata(r)?,
                excerpt: r.get(12)?,
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn get(db: &Connection, material_id: &str) -> AppResult<Option<QuickNote>> {
    // Keep the revision, Markdown and reference collection on one WAL snapshot.
    if !db.is_autocommit() {
        return get_in_snapshot(db, material_id);
    }
    let tx = db.unchecked_transaction()?;
    let note = get_in_snapshot(&tx, material_id)?;
    tx.commit()?;
    Ok(note)
}

fn get_in_snapshot(db: &Connection, material_id: &str) -> AppResult<Option<QuickNote>> {
    valid_id(material_id)?;
    let id: Option<String> = db
        .query_row(
            "SELECT id FROM learning_quick_note WHERE material_id=?1",
            [material_id],
            |r| r.get(0),
        )
        .optional()?;
    id.map(|id| load(db, &id)).transpose()
}

pub(super) fn get_by_id(db: &Connection, id: &str) -> AppResult<QuickNote> {
    assets::validate_uuid(id)?;
    let tx = db.unchecked_transaction()?;
    let note = load(&tx, id)?;
    tx.commit()?;
    Ok(note)
}

fn load(db: &Connection, id: &str) -> AppResult<QuickNote> {
    let mut note = db
        .query_row(
            &format!("SELECT {META},n.body_markdown {FROM_NOTES} WHERE n.id=?1"),
            [id],
            |r| {
                Ok(QuickNote {
                    meta: metadata(r)?,
                    body_markdown: r.get(12)?,
                    refs: Vec::new(),
                })
            },
        )
        .optional()?
        .ok_or_else(|| AppError::invalid_input("Note not found"))?;
    let mut stmt = db.prepare(
        "SELECT r.id,r.kind,r.source_material_id,r.source_title_snapshot,r.page_start,r.page_end,
         r.quote_snapshot,r.conversation_id,r.message_id,r.citations_json,r.rect_json,r.chunk_id,
         a.id,
         CASE WHEN r.kind='tutor' THEN NOT EXISTS(
            SELECT 1 FROM tutor_message t WHERE t.id=r.message_id AND t.session_id=r.conversation_id
         ) ELSE m.id IS NULL OR c.id IS NULL END,
         m.sha256 IS NOT r.source_sha256 OR COALESCE(m.page_count>0 AND r.page_end>m.page_count,0)
         FROM learning_quick_note_ref r
         LEFT JOIN material m ON m.id=r.source_material_id AND m.deleted_at IS NULL
         LEFT JOIN course c ON c.id=m.course_id AND c.deleted_at IS NULL AND c.is_implicit IN (0,1)
         LEFT JOIN learning_quick_note_attachment a ON a.id=r.id
         WHERE r.note_id=?1 ORDER BY r.rowid",
    )?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        let kind = match row.get::<_, String>(1)?.as_str() {
            "page" => QuickNoteRefKind::Page,
            "quote" => QuickNoteRefKind::Quote,
            "image" => QuickNoteRefKind::Image,
            "tutor" => QuickNoteRefKind::Tutor,
            _ => return Err(AppError::db("Invalid reference kind")),
        };
        let rect = row
            .get::<_, Option<String>>(10)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        note.refs.push(QuickNoteRef {
            id: row.get(0)?,
            kind,
            source_material_id: row.get(2)?,
            source_title_snapshot: row.get(3)?,
            page_start: row.get(4)?,
            page_end: row.get(5)?,
            quote_snapshot: row.get(6)?,
            conversation_id: row.get(7)?,
            message_id: row.get(8)?,
            citations_json: row.get(9)?,
            rect,
            chunk_id: row.get(11)?,
            attachment_id: row.get(12)?,
            png_base64: None,
            source_status: Some(status(row.get(13)?, row.get(14)?)),
        });
    }
    Ok(note)
}

pub(super) struct Source {
    pub(super) title: String,
    pub(super) sha: String,
    pub(super) course_id: String,
    course_title: String,
    pub(super) pages: i32,
}

pub(super) fn source(db: &Connection, id: &str) -> AppResult<Source> {
    valid_id(id)?;
    db.query_row(
        "SELECT m.title,m.sha256,c.id,c.title,m.page_count FROM material m JOIN course c ON m.course_id=c.id
         WHERE m.id=?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit IN (0,1)",
        [id],
        |r| Ok(Source {
            title: r.get(0)?,
            sha: r.get(1)?,
            course_id: r.get(2)?,
            course_title: r.get(3)?,
            pages: r.get(4)?,
        }),
    )
    .optional()?
    .ok_or_else(|| AppError::material_not_found(id))
}

pub(super) fn save(
    db: &mut Connection,
    root: &Path,
    input: QuickNoteSaveInput,
) -> AppResult<QuickNote> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut pending = assets::Pending::default();
    // Only this user-facing entry point can attest to an editing session.
    // Agent patches and undo deliberately call save_in_tx directly.
    let edit = input
        .edit_id
        .as_deref()
        .filter(|_| {
            if !input.refs.is_empty() {
                return true;
            }
            if input.body_markdown.trim().is_empty() {
                return false;
            }
            input.expected_revision == 0 || tx.query_row(
            "SELECT title<>?1 OR body_markdown<>?2 FROM learning_quick_note WHERE material_id=?3",
            params![input.title.trim(), input.body_markdown, input.material_id],
            |row| row.get(0),
        ).unwrap_or(false)
        })
        .map(str::to_owned);
    let saved = save_in_tx(&tx, input, now_millis(), Some((root, &mut pending)))?;
    if let Some(id) = edit {
        crate::learning_activity::events::note(&tx, &saved.meta.id, &id);
    }
    tx.commit()?;
    pending.committed();
    Ok(saved)
}

/// The caller owns the transaction and keeps new files pending until commit.
/// Without an upload context even a malformed patch cannot create a file.
pub(super) fn save_in_tx(
    tx: &Transaction<'_>,
    input: QuickNoteSaveInput,
    now: i64,
    mut uploads: Option<(&Path, &mut assets::Pending)>,
) -> AppResult<QuickNote> {
    valid_id(&input.material_id)?;
    let title = input.title.trim();
    if title.is_empty()
        || title.chars().count() > 200
        || title.chars().any(char::is_control)
        || input.body_markdown.contains('\0')
        || input.body_markdown.chars().count() > 1_000_000
        || input.refs.len() > MAX_REFS
        || input.expected_revision < 0
    {
        return Err(AppError::invalid_input(
            "Invalid title, Markdown, reference count or revision",
        ));
    }
    let id = if input.expected_revision == 0 {
        if input.body_markdown.trim().is_empty() && input.refs.is_empty() {
            return Err(AppError::invalid_input(
                "An empty draft does not create a note",
            ));
        }
        let src = source(tx, &input.material_id)?;
        let id = Uuid::now_v7().to_string();
        let inserted = tx.execute(
            "INSERT INTO learning_quick_note(id,material_id,material_title_snapshot,material_sha256,course_id,
             course_title_snapshot,title,body_markdown,revision,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,1,?9,?9) ON CONFLICT(material_id) DO NOTHING",
            params![
                id, input.material_id, src.title, src.sha, src.course_id,
                src.course_title, title, input.body_markdown, now,
            ],
        )?;
        if inserted == 0 {
            return Err(conflict());
        }
        id
    } else {
        tx.query_row(
            "UPDATE learning_quick_note SET title=?1,body_markdown=?2,revision=revision+1,updated_at=?3
             WHERE material_id=?4 AND revision=?5 AND deleted_at IS NULL RETURNING id",
            params![title, input.body_markdown, now, input.material_id, input.expected_revision],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(conflict)?
    };
    // Never destroy a detached reference: undo and older text can still refer to it.
    let mut seen = HashSet::new();
    for reference in &input.refs {
        if !seen.insert(&reference.id) {
            return Err(AppError::invalid_input("Duplicate reference"));
        }
        append(tx, &id, &input.material_id, reference, &mut uploads, now)?;
    }
    if !input.refs.is_empty() {
        let (count, bytes): (i64, i64) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(COALESCE(length(CAST(quote_snapshot AS BLOB)),0)
             +COALESCE(length(CAST(citations_json AS BLOB)),0)),0) FROM learning_quick_note_ref WHERE note_id=?1",
            [&id], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count > MAX_REFS as i64 || bytes > 16 * 1024 * 1024 {
            return Err(AppError::invalid_input("Note reference quota exceeded"));
        }
    }
    load(tx, &id)
}

fn append(
    db: &Connection,
    note_id: &str,
    material_id: &str,
    r: &QuickNoteRef,
    uploads: &mut Option<(&Path, &mut assets::Pending)>,
    now: i64,
) -> AppResult<()> {
    use QuickNoteRefKind::*;
    assets::validate_uuid(&r.id)?;
    let kind = match r.kind {
        Page => "page",
        Quote => "quote",
        Image => "image",
        Tutor => "tutor",
    };
    // Accept a complete snapshot as well as an append-only delta. The owning note
    // and original reference kind cannot change, even after the source is deleted.
    if let Some((owner, old_kind)) = db
        .query_row(
            "SELECT note_id,kind FROM learning_quick_note_ref WHERE id=?1",
            [&r.id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if owner != note_id || old_kind != kind {
            return Err(AppError::invalid_input("Reference identity conflict"));
        }
        return Ok(());
    }
    let invalid = || AppError::invalid_input("Invalid quick note reference");
    let quote = r.quote_snapshot.as_deref().unwrap_or_default();
    if quote.contains('\0')
        || quote.chars().count() > 100_000
        || (matches!(r.kind, Tutor | Quote) && quote.trim().is_empty())
        || r.source_title_snapshot
            .as_ref()
            .is_some_and(|x| x.len() > 4096 || x.contains('\0'))
    {
        return Err(invalid());
    }
    if let Some(raw) = &r.citations_json
        && (raw.len() > 65536
            || !matches!(
                serde_json::from_str::<serde_json::Value>(raw),
                Ok(serde_json::Value::Object(_) | serde_json::Value::Array(_))
            ))
    {
        return Err(invalid());
    }
    if let Some(rect) = &r.rect
        && (!(0.0..=1.0).contains(&rect.x)
            || !(0.0..=1.0).contains(&rect.y)
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width <= 0.0
            || rect.height <= 0.0
            || rect.x + rect.width > 1.0 + f64::EPSILON
            || rect.y + rect.height > 1.0 + f64::EPSILON)
    {
        return Err(invalid());
    }
    if r.kind != Image && (r.png_base64.is_some() || r.attachment_id.is_some()) {
        return Err(invalid());
    }
    let end = r.page_end.or(r.page_start);
    let (source_id, title, sha) = if r.kind == Tutor {
        if r.page_start.is_some()
            || end.is_some()
            || r.rect.is_some()
            || r.chunk_id.is_some()
            || r.source_material_id.is_some()
        {
            return Err(invalid());
        }
        valid_id(r.conversation_id.as_deref().ok_or_else(invalid)?)?;
        valid_id(r.message_id.as_deref().ok_or_else(invalid)?)?;
        (None, r.source_title_snapshot.clone(), None)
    } else {
        if r.conversation_id.is_some() || r.message_id.is_some() {
            return Err(invalid());
        }
        let id = r.source_material_id.as_deref().unwrap_or(material_id);
        let src = source(db, id)?;
        let start = r.page_start.ok_or_else(invalid)?;
        let last = end.ok_or_else(invalid)?;
        // A rendered page may precede the importer's page_count update. Recheck
        // the stored range on every read once the material's count is known.
        if start < 1
            || last < start
            || last > 1_000_000
            || (src.pages > 0 && last > src.pages)
            || (r.kind == Image
                && (last != start
                    || r.rect.is_none()
                    || r.attachment_id.as_ref().is_some_and(|a| a != &r.id)))
        {
            return Err(invalid());
        }
        if let Some(chunk) = &r.chunk_id {
            valid_id(chunk)?;
            if !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM chunk WHERE id=?1 AND material_id=?2
                 AND page_start<=?3 AND page_end>=?4)",
                params![chunk, id, last, start],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(invalid());
            }
        }
        (Some(id), Some(src.title), Some(src.sha))
    };
    db.execute(
        "INSERT INTO learning_quick_note_ref(id,note_id,kind,source_material_id,source_title_snapshot,source_sha256,
        page_start,page_end,quote_snapshot,conversation_id,message_id,citations_json,rect_json,chunk_id,created_at)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        params![
            r.id, note_id, kind, source_id, title, sha, r.page_start, end, r.quote_snapshot,
            r.conversation_id, r.message_id, r.citations_json,
            r.rect.as_ref().map(serde_json::to_string).transpose()?, r.chunk_id, now,
        ],
    )?;
    if r.kind == Image {
        let (root, pending) = uploads.as_mut().ok_or_else(invalid)?;
        pending.store(
            db,
            root,
            &r.id,
            r.png_base64.as_deref().ok_or_else(invalid)?,
        )?;
    }
    Ok(())
}

pub(super) fn set_deleted(
    db: &mut Connection,
    id: &str,
    revision: i64,
    deleted: bool,
) -> AppResult<QuickNote> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let note = set_deleted_in_tx(&tx, id, revision, deleted, now_millis())?;
    tx.commit()?;
    Ok(note)
}

pub(super) fn set_deleted_in_tx(
    tx: &Transaction<'_>,
    id: &str,
    revision: i64,
    deleted: bool,
    now: i64,
) -> AppResult<QuickNote> {
    assets::validate_uuid(id)?;
    let count = tx.execute(
        "UPDATE learning_quick_note SET deleted_at=?1,updated_at=?2,revision=revision+1
         WHERE id=?3 AND revision=?4 AND (deleted_at IS NULL)=?5",
        params![deleted.then_some(now), now, id, revision, deleted],
    )?;
    if count != 1 {
        return Err(conflict());
    }
    load(tx, id)
}
