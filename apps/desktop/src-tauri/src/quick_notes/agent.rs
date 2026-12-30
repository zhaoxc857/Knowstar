//! Workspace-agent adapters. The coordinator stores the private proposal and
//! receipt, owns the immediate transaction and never exposes either to the model.
mod blocks;
mod study;

use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{QuickNote, QuickNoteSaveInput, QuickNoteSourceStatus, repo};
use crate::db::RESEARCH_LIBRARY_COURSE_ID;
use crate::error::{AppError, AppResult};

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Intent {
    Note {
        expected_revision: i64,
        blocks: Vec<blocks::Patch>,
    },
    AddNote {
        text: String,
    },
    Practice(study::Item),
    Flashcard(study::Item),
}

fn conflict() -> AppError {
    AppError::new(
        "conflict",
        "The source or target has changed. Preview again.",
    )
}

fn invalid() -> AppError {
    AppError::invalid_input("Invalid or unavailable workspace operation")
}

fn digest(value: &impl Serialize) -> AppResult<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

struct Target<'a> {
    course: &'a str,
    material: Option<&'a str>,
    source: Option<repo::Source>,
    page: Option<i32>,
}

impl<'a> Target<'a> {
    fn resolve(db: &Connection, scope: &'a Value) -> AppResult<Self> {
        let [id] = scope["courseIds"]
            .as_array()
            .ok_or_else(invalid)?
            .as_slice()
        else {
            return Err(AppError::invalid_input("Select one study course"));
        };
        let course = id.as_str().ok_or_else(invalid)?;
        repo::valid_id(course)?;
        if course == RESEARCH_LIBRARY_COURSE_ID || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM course WHERE id=?1 AND deleted_at IS NULL AND is_implicit IN (0,1))",
            [course], |r| r.get::<_, bool>(0),
        )? {
            return Err(invalid());
        }
        let material = scope["materialId"].as_str();
        if !scope["materialId"].is_null() && material.is_none() {
            return Err(invalid());
        }
        let source = material.map(|id| repo::source(db, id)).transpose()?;
        if let Some(src) = source.as_ref() {
            if src.course_id != course || src.sha.is_empty() || scope["materialRevision"] != src.sha
            {
                return Err(conflict());
            }
        } else if !scope["materialRevision"].is_null() {
            return Err(invalid());
        }
        let page = if scope["page"].is_null() {
            None
        } else {
            let page = scope["page"]
                .as_i64()
                .and_then(|p| i32::try_from(p).ok())
                .ok_or_else(invalid)?;
            if page < 1 || source.as_ref().is_none_or(|src| page > src.pages) {
                return Err(invalid());
            }
            Some(page)
        };
        Ok(Self {
            course,
            material,
            source,
            page,
        })
    }

    fn note(&self, db: &Connection) -> AppResult<Option<QuickNote>> {
        let note = repo::get(db, self.material.ok_or_else(invalid)?)?;
        if note
            .as_ref()
            .is_some_and(|n| n.meta.course_id != self.course || n.meta.deleted_at.is_some())
        {
            return Err(conflict());
        }
        Ok(note)
    }
}

pub(crate) fn context(db: &Connection, scope: &Value) -> AppResult<Value> {
    let target = Target::resolve(db, scope)?;
    let Some(note) = target.note(db)? else {
        return Ok(json!({"revision":0,"blocks":[]}));
    };
    let blocks = if note.meta.source_status == QuickNoteSourceStatus::Available {
        blocks::list(&note)?
    } else {
        Vec::new()
    };
    Ok(
        json!({"revision":note.meta.revision,"blocks":blocks,"sourceStatus":note.meta.source_status}),
    )
}

enum Operation {
    Note {
        body: String,
        old: Option<QuickNote>,
    },
    Study(study::Draft),
}

fn prepare(
    db: &Connection,
    scope: &Value,
    intent: &Value,
    target: &Target<'_>,
) -> AppResult<(Value, Operation)> {
    if serde_json::to_vec(intent)?.len() > 128 * 1024 {
        return Err(invalid());
    }
    let parsed: Intent = serde_json::from_value(intent.clone()).map_err(|_| invalid())?;
    let (version, changes, op) = match parsed {
        Intent::Note {
            expected_revision,
            blocks,
        } => {
            let note = target.note(db)?.ok_or_else(conflict)?;
            if note.meta.revision != expected_revision
                || note.meta.source_status != QuickNoteSourceStatus::Available
            {
                return Err(conflict());
            }
            let (changes, body) = blocks::rewrite(&note, blocks)?;
            let version = digest(&(scope, &note))?;
            (
                version,
                changes,
                Operation::Note {
                    body,
                    old: Some(note),
                },
            )
        }
        Intent::AddNote { text } => {
            if target.note(db)?.is_some() {
                return Err(conflict());
            }
            blocks::validate_new(&text)?;
            let version = digest(&(scope, &target.source.as_ref().ok_or_else(invalid)?.title))?;
            let changes = json!([{"id":"new","type":"note","before":null,"after":text}]);
            (
                version,
                changes,
                Operation::Note {
                    body: text,
                    old: None,
                },
            )
        }
        Intent::Practice(item) | Intent::Flashcard(item) => {
            let draft = study::Draft::prepare(
                db,
                target,
                scope["planId"].as_str(),
                item,
                intent["kind"] == "practice",
            )?;
            (
                digest(&(scope, &draft.version))?,
                draft.changes(),
                Operation::Study(draft),
            )
        }
    };
    Ok((
        json!({"version":version,"changes":changes,"conflicts":[],"intent":intent}),
        op,
    ))
}

pub(crate) fn preview(
    db: &Connection,
    scope: &Value,
    intent: &Value,
    _now: i64,
) -> AppResult<Value> {
    let target = Target::resolve(db, scope)?;
    Ok(prepare(db, scope, intent, &target)?.0)
}

pub(crate) fn apply(
    tx: &Transaction<'_>,
    scope: &Value,
    preview: &Value,
    now: i64,
) -> AppResult<Value> {
    let target = Target::resolve(tx, scope)?;
    let (fresh, op) = prepare(tx, scope, &preview["intent"], &target)?;
    if &fresh != preview {
        return Err(conflict());
    }
    let mut receipt = match op {
        Operation::Study(draft) => draft.insert(tx, &target, now)?,
        Operation::Note { mut body, old } => {
            let material_id = target.material.ok_or_else(invalid)?.to_owned();
            let mut refs = Vec::new();
            // The page comes only from the frozen, validated reader scope.
            // An edit never creates, moves or replaces an existing reference.
            if old.is_none()
                && let Some(page) = target.page
            {
                let id = Uuid::now_v7().to_string();
                body.push_str(&format!("\n\n[P{page}](ks-note-ref:{id})"));
                refs.push(serde_json::from_value(
                    json!({"id":id,"kind":"page","pageStart":page}),
                )?);
            }
            let title = match &old {
                Some(note) => note.meta.title.clone(),
                None => target
                    .source
                    .as_ref()
                    .ok_or_else(invalid)?
                    .title
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect(),
            };
            let input = QuickNoteSaveInput {
                material_id,
                edit_id: None,
                title,
                expected_revision: old.as_ref().map_or(0, |n| n.meta.revision),
                body_markdown: body.clone(),
                refs,
            };
            let revision = input.expected_revision + 1;
            let saved = repo::save_in_tx(tx, input, now, None)?;
            if saved.body_markdown != body
                || saved.meta.revision != revision
                || (old.is_none() && saved.refs.first().and_then(|r| r.page_start) != target.page)
                || old.as_ref().is_some_and(|n| n.meta.id != saved.meta.id)
            {
                return Err(conflict());
            }
            json!({"refs":[{"type":"note","id":saved.meta.id}],
                "snapshot":digest(&saved)?,"original":old.map(|n|n.body_markdown)})
        }
    };
    receipt["scopeDigest"] = json!(digest(scope)?);
    receipt["changes"] = fresh["changes"].clone();
    Ok(receipt)
}

fn undo_note(
    tx: &Transaction<'_>,
    target: &Target<'_>,
    receipt: &Value,
    now: i64,
    commit: bool,
) -> AppResult<bool> {
    let Some(note) = repo::get(tx, target.material.ok_or_else(invalid)?)? else {
        return Ok(false);
    };
    if note.meta.deleted_at.is_some()
        || note.meta.course_id != target.course
        || receipt["refs"][0]["id"] != note.meta.id
        || receipt["snapshot"] != digest(&note)?
    {
        return Ok(false);
    }
    if commit {
        let revision = note.meta.revision;
        if let Some(original) = receipt["original"].as_str() {
            let input = QuickNoteSaveInput {
                material_id: note.meta.material_id,
                edit_id: None,
                expected_revision: revision,
                title: note.meta.title,
                body_markdown: original.to_owned(),
                refs: Vec::new(),
            };
            let saved = repo::save_in_tx(tx, input, now, None)?;
            if saved.body_markdown != original || saved.meta.revision != revision + 1 {
                return Err(conflict());
            }
        } else {
            let saved = repo::set_deleted_in_tx(tx, &note.meta.id, revision, true, now)?;
            if saved.meta.deleted_at.is_none() || saved.meta.revision != revision + 1 {
                return Err(conflict());
            }
        }
    }
    Ok(true)
}

pub(crate) fn undo(
    tx: &Transaction<'_>,
    scope: &Value,
    receipt: &Value,
    now: i64,
    commit: bool,
) -> AppResult<Value> {
    if receipt["scopeDigest"] != digest(scope)? {
        return Err(conflict());
    }
    let mut changes = receipt["changes"].as_array().ok_or_else(invalid)?.clone();
    for change in &mut changes {
        let before = change["before"].as_str().unwrap_or_default().to_owned();
        change["before"] = change["after"].take();
        change["after"] = json!(before);
    }
    let target = Target::resolve(tx, scope)?;
    let result = match receipt["refs"][0]["type"].as_str() {
        Some("note") => undo_note(tx, &target, receipt, now, commit),
        Some("practice" | "flashcard") => study::undo(tx, &target, receipt, now, commit),
        _ => return Err(invalid()),
    };
    let conflicts = match result {
        Ok(true) => json!([]),
        Ok(false) => json!(["This item has changed or has learning records."]),
        Err(error) => return Err(error),
    };
    Ok(json!({"changes":changes,"refs":receipt["refs"],"conflicts":conflicts}))
}
