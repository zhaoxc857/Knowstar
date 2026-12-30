use super::{StudyFilter, StudyRecord, calendar::Calendar, invalid, settings, sweep};
use crate::error::AppResult;
use crate::learning::review::ACTIVE_CARD_MATERIAL_SQL;
use rusqlite::{Connection, OptionalExtension, params};
use std::cmp::Reverse;

pub(super) struct Entry {
    pub record: StudyRecord,
    pub occurrence: Option<String>,
}

pub(super) struct Ledger {
    pub rows: Vec<Entry>,
    // (row, UTC start, UTC end), including owners outside the selected course.
    pub slices: Vec<(usize, i64, i64)>,
}

pub(super) fn selected(filter: &StudyFilter, course: Option<&str>) -> bool {
    filter
        .course_id
        .as_deref()
        .is_none_or(|wanted| wanted == course.unwrap_or_default())
}

pub(super) fn load(
    db: &Connection,
    range: &Calendar,
    now: i64,
    details: bool,
) -> AppResult<Ledger> {
    if range.start() >= range.end() {
        return Ok(Ledger {
            rows: Vec::new(),
            slices: Vec::new(),
        });
    }
    let mut stmt = db.prepare(
        "SELECT s.id,s.revision,s.kind,s.source,s.course_id,s.course_title,s.material_id,
        s.start_ms,s.end_ms,CASE WHEN ?4 THEN s.note END,ss.entity_id
      FROM study_segment s LEFT JOIN study_session ss ON ?4 AND ss.id=s.session_id
      LEFT JOIN course c ON c.id=s.course_id
      WHERE s.deleted_at IS NULL AND s.end_ms>?1 AND s.start_ms<?2 AND s.start_ms<?3
        AND coalesce(c.is_implicit,0)<>2",
    )?;
    let mut rows = stmt
        .query_map(params![range.start(), range.end(), now, details], |r| {
            let kind: String = r.get(2)?;
            let material_id: Option<String> = r.get(6)?;
            let entity: Option<String> = r.get(10)?;
            let link = match kind.as_str() {
                "note" => Some("note"),
                "practice" => Some("question"),
                "review" => Some("review_card"),
                "tutor" => Some("tutor_session"),
                _ => None,
            };
            let (entity_type, entity_id) = match (link, entity) {
                (Some(ty), Some(id)) => (Some(ty.to_owned()), Some(id)),
                _ if material_id.is_some() => (Some("material".into()), material_id.clone()),
                _ => (None, None),
            };
            Ok(Entry {
                record: StudyRecord {
                    id: r.get(0)?,
                    record_type: "segment".into(),
                    revision: r.get(1)?,
                    kind,
                    source: r.get(3)?,
                    course_id: r.get(4)?,
                    course_title: r.get(5)?,
                    material_id,
                    start_ms: r.get(7)?,
                    end_ms: r.get(8)?,
                    note: r.get(9)?,
                    entity_id,
                    entity_type,
                    ..Default::default()
                },
                occurrence: None,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // Keep original timestamps for the detail drawer. Clip only credited
    // intervals so the priority of an owner never changes at a day boundary.
    let spans: Vec<_> = rows
        .iter()
        .map(|entry| {
            let r = &entry.record;
            sweep::Span {
                id: &r.id,
                start: r.start_ms,
                end: r.end_ms.min(now).min(range.end()),
                manual: r.source == "user_reported",
                focus: r.kind == "focus",
                classified: r.course_id.is_some(),
            }
        })
        .collect();
    let mut slices = Vec::new();
    sweep::allocate(&spans, |index, a, b| {
        let a = a.max(range.start());
        if a < b {
            slices.push((index, a, b));
        }
    });
    for &(index, a, b) in &slices {
        rows[index].record.effective_ms += b - a;
    }

    let mut stmt = db.prepare(
        "SELECT e.id,e.revision,e.kind,e.source,e.course_id,e.course_title,e.material_id,
        e.happened_at,e.entity_type,e.entity_id,e.occurrence_id
      FROM study_event e LEFT JOIN course c ON c.id=e.course_id
      WHERE e.deleted_at IS NULL AND e.happened_at>=?1 AND e.happened_at<?2 AND e.happened_at<=?3
        AND coalesce(c.is_implicit,0)<>2",
    )?;
    let events = stmt.query_map(params![range.start(), range.end(), now], |r| {
        let time = r.get(7)?;
        Ok(Entry {
            record: StudyRecord {
                id: r.get(0)?,
                record_type: "event".into(),
                revision: r.get(1)?,
                kind: r.get(2)?,
                source: r.get(3)?,
                course_id: r.get(4)?,
                course_title: r.get(5)?,
                material_id: r.get(6)?,
                start_ms: time,
                end_ms: time,
                entity_type: r.get(8)?,
                entity_id: r.get(9)?,
                ..Default::default()
            },
            occurrence: r.get(10)?,
        })
    })?;
    for event in events {
        rows.push(event?);
    }
    Ok(Ledger { rows, slices })
}

// Historical metadata remains visible even when navigation is unsafe.
// Resolve concrete targets only for the requested page.
fn resolve(db: &Connection, r: &mut StudyRecord) -> AppResult<()> {
    let (Some(ty), Some(id)) = (r.entity_type.as_deref(), r.entity_id.as_deref()) else {
        return Ok(());
    };
    let target = match ty {
        "material" => "SELECT m.id FROM material m JOIN course c ON c.id=m.course_id
            WHERE m.id=?1 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2",
        "question" => "SELECT q.id FROM question q JOIN course c ON c.id=q.course_id
            WHERE q.id=?1 AND q.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2
              AND (q.material_id IS NULL OR EXISTS(SELECT 1 FROM material WHERE id=q.material_id AND deleted_at IS NULL))",
        "note" => "SELECT n.id FROM learning_quick_note n JOIN material m ON m.id=n.material_id
            JOIN course c ON c.id=m.course_id
            WHERE n.id=?1 AND n.deleted_at IS NULL AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2",
        "plan_daily_task" => "SELECT p.id FROM plan_daily_task d JOIN study_plan p ON p.id=d.plan_id
            WHERE d.id=?1 AND d.deleted_at IS NULL AND p.deleted_at IS NULL",
        "review_card" => &format!("SELECT fc.id FROM review_card rc JOIN flashcard fc ON fc.id=rc.flashcard_id AND fc.course_id=rc.course_id
            JOIN course c ON c.id=rc.course_id
            WHERE rc.id=?1 AND rc.deleted_at IS NULL AND fc.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2
              AND {ACTIVE_CARD_MATERIAL_SQL}"),
        "tutor_session" => "SELECT id FROM tutor_session WHERE id=?1",
        _ => return Ok(()),
    };
    let sql = format!("SELECT id FROM ({target}) WHERE
        (?2 IS NULL OR EXISTS(SELECT 1 FROM course WHERE id=?2 AND deleted_at IS NULL AND is_implicit=0))
        AND (?3 IS NULL OR EXISTS(SELECT 1 FROM material m JOIN course c ON m.course_id=c.id
             WHERE m.id=?3 AND m.deleted_at IS NULL AND c.deleted_at IS NULL AND c.is_implicit<>2))");
    let dest = db
        .prepare_cached(&sql)?
        .query_row(params![id, r.course_id, r.material_id], |row| {
            row.get::<_, String>(0)
        })
        .optional()?;
    if let Some(dest) = dest {
        r.entity_type = Some(
            match ty {
                "plan_daily_task" => "plan",
                "review_card" => "flashcard",
                other => other,
            }
            .to_owned(),
        );
        r.entity_id = Some(dest);
        r.available = true;
    }
    Ok(())
}

pub fn records(
    db: &Connection,
    filter: &StudyFilter,
    offset: i64,
    limit: i64,
    now: i64,
) -> AppResult<Vec<StudyRecord>> {
    if offset < 0 || !(1..=100_001).contains(&limit) {
        return Err(invalid());
    }
    let range = Calendar::for_filter(settings::timezone(db)?, filter)?;
    let mut rows = load(db, &range, now, true)?.rows;
    rows.retain(|e| selected(filter, e.record.course_id.as_deref()));
    rows.sort_unstable_by(|a, b| {
        let a = &a.record;
        let b = &b.record;
        (Reverse(a.start_ms), &a.record_type, &a.id).cmp(&(
            Reverse(b.start_ms),
            &b.record_type,
            &b.id,
        ))
    });
    rows.into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .map(|e| {
            let mut r = e.record;
            resolve(db, &mut r)?;
            Ok(r)
        })
        .collect()
}
