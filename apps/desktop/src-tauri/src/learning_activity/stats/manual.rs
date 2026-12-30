use super::{calendar, invalid, settings, types::*};
use crate::error::{AppError, AppResult};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn stale() -> AppError {
    AppError::new("study_stale", "")
}

struct Candidate {
    start: i64,
    end: i64,
    title: Option<String>,
    preview: ManualPreview,
}

fn validate(db: &Connection, input: &ManualInput, now: i64) -> AppResult<Candidate> {
    let zone = settings::timezone(db)?;
    if input.timezone != zone.name() {
        return Err(stale());
    }
    if !matches!(
        input.kind.as_str(),
        "read" | "note" | "tutor" | "practice" | "review" | "focus" | "other"
    ) || input.note.as_deref().is_some_and(|s| {
        s.chars().count() > 200 || s.chars().any(|c| c.is_control() && c != '\n' && c != '\r')
    }) {
        return Err(invalid());
    }
    match (&input.id, input.expected_revision) {
        (None, None) => (),
        (Some(id), Some(rev)) if rev > 0 => {
            let (a, b) = db
                .query_row(
                    "SELECT start_ms,end_ms FROM study_segment
                 WHERE id=?1 AND revision=?2 AND source='user_reported' AND deleted_at IS NULL",
                    params![id, rev],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(stale)?;
            if !calendar::editable(zone, a, b)? {
                return Err(AppError::new("study_cross_day", ""));
            }
        }
        _ => return Err(invalid()),
    }
    let day = calendar::date(&input.day)?;
    let start = calendar::local_ms(zone, day, &input.start, false)?;
    let end = calendar::local_ms(zone, day, &input.end, true)?;
    if start >= end || end > now {
        return Err(invalid());
    }

    let title = if let Some(id) = &input.course_id {
        Some(
            db.query_row(
                "SELECT title FROM course WHERE id=?1 AND is_implicit=0 AND deleted_at IS NULL",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(invalid)?,
        )
    } else {
        None
    };

    let mut preview = ManualPreview {
        raw_ms: end - start,
        added_ms: end - start,
        conflicts: Vec::new(),
    };
    let mut stmt = db.prepare(
        "SELECT course_id,course_title,max(start_ms,?1),min(end_ms,?2)
       FROM study_segment WHERE deleted_at IS NULL AND start_ms<?2 AND end_ms>?1 AND id IS NOT ?3
       ORDER BY start_ms,end_ms,id",
    )?;
    let rows = stmt.query_map(params![start, end, input.id], |r| {
        Ok(StudyConflict {
            course_id: r.get(0)?,
            course_title: r.get(1)?,
            start_ms: r.get(2)?,
            end_ms: r.get(3)?,
        })
    })?;
    let mut covered = start;
    for row in rows {
        let overlap = row?;
        preview.added_ms -= (overlap.end_ms - overlap.start_ms.max(covered)).max(0);
        covered = covered.max(overlap.end_ms);
        if overlap.course_id != input.course_id && preview.conflicts.len() < 100 {
            preview.conflicts.push(overlap);
        }
    }
    Ok(Candidate {
        start,
        end,
        title,
        preview,
    })
}

pub fn preview(db: &Connection, input: &ManualInput, now: i64) -> AppResult<ManualPreview> {
    Ok(validate(db, input, now)?.preview)
}

/// Runs inside the caller's workspace write transaction. Revalidate even after
/// preview, as a heartbeat from another window can have committed meanwhile.
pub fn save(db: &Connection, input: &ManualInput, now: i64) -> AppResult<String> {
    let request = &input.client_request_id;
    if request.trim().is_empty() || request.len() > 128 || request.chars().any(char::is_control) {
        return Err(invalid());
    }
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(input)?));
    let prior = db
        .query_row(
            "SELECT segment_id,digest FROM study_manual_request WHERE request_id=?1",
            [request],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((id, old)) = prior {
        return if old == digest { Ok(id) } else { Err(stale()) };
    }
    let candidate = validate(db, input, now)?;
    if !candidate.preview.conflicts.is_empty() {
        return Err(AppError::new("study_conflict", ""));
    }
    let id = if let Some(id) = &input.id {
        let changed = db.execute(
            "UPDATE study_segment SET course_id=?2,course_title=?3,start_ms=?4,end_ms=?5,
            timezone=?6,kind=?7,note=?8,revision=revision+1,updated_at=?9
            WHERE id=?1 AND source='user_reported' AND revision=?10 AND deleted_at IS NULL",
            params![
                id,
                input.course_id,
                candidate.title,
                candidate.start,
                candidate.end,
                input.timezone,
                input.kind,
                input.note,
                now,
                input.expected_revision
            ],
        )?;
        if changed != 1 {
            return Err(stale());
        }
        id.clone()
    } else {
        let id = Uuid::new_v4().to_string();
        db.execute("INSERT INTO study_segment(id,course_id,course_title,start_ms,end_ms,timezone,kind,note,created_at,updated_at,source,request_id)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9,'user_reported',?10)",
            params![id,input.course_id,candidate.title,candidate.start,candidate.end,input.timezone,input.kind,input.note,now,format!("manual:{request}")])?;
        id
    };
    db.execute(
        "INSERT INTO study_manual_request(request_id,segment_id,digest) VALUES(?1,?2,?3)",
        params![request, id, digest],
    )?;
    Ok(id)
}

pub fn delete(db: &Connection, input: &DeleteInput, now: i64) -> AppResult<()> {
    let (table, reset) = match input.record_type.as_str() {
        "segment" => ("study_segment", ", note=NULL, updated_at=?3"),
        "event" => ("study_event", ""),
        _ => return Err(invalid()),
    };
    let changed = db.execute(
        &format!(
            "UPDATE {table} SET deleted_at=?3,revision=revision+1 {reset}
        WHERE id=?1 AND revision=?2 AND deleted_at IS NULL"
        ),
        params![input.id, input.expected_revision, now],
    )?;
    if changed == 1 && input.record_type == "segment" {
        recheck_sessions(db, &[input.id.as_str()], now)?;
    }
    if changed == 0 {
        let repeated: bool = db.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM {table}
            WHERE id=?1 AND revision=?2+1 AND deleted_at IS NOT NULL)"
            ),
            params![input.id, input.expected_revision],
            |r| r.get(0),
        )?;
        if !repeated {
            return Err(stale());
        }
    }
    Ok(())
}

/// Delete just the overlap. A day selected in a different timezone can cut
/// through the middle of a segment captured before the timezone changed.
pub fn clear(db: &Connection, filter: &StudyFilter, now: i64) -> AppResult<i64> {
    let (start, end) = if filter.from.is_none() && filter.to.is_none() {
        (i64::MIN, i64::MAX)
    } else {
        let range = calendar::Calendar::for_filter(settings::timezone(db)?, filter)?;
        (range.start(), range.end())
    };
    if start >= end {
        return Ok(0);
    }
    let course = &filter.course_id;
    let events = db.execute(
        "UPDATE study_event SET deleted_at=?4,revision=revision+1
      WHERE deleted_at IS NULL AND happened_at>=?1 AND happened_at<?2
      AND (?3 IS NULL OR coalesce(course_id,'')=?3)",
        params![start, end, course, now],
    )?;

    let mut stmt = db.prepare(
        "SELECT id,start_ms,end_ms FROM study_segment
       WHERE deleted_at IS NULL AND end_ms>?1 AND start_ms<?2
       AND (?3 IS NULL OR coalesce(course_id,'')=?3)",
    )?;
    let affected = stmt
        .query_map(params![start, end, course], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, a, b) in &affected {
        if *a < start && *b > end {
            let tail = Uuid::new_v4().to_string();
            db.execute("INSERT INTO study_segment
                (id,session_id,course_id,course_title,material_id,start_ms,end_ms,timezone,kind,source,note,request_id,created_at,updated_at)
                SELECT ?2,session_id,course_id,course_title,material_id,?3,end_ms,timezone,kind,source,note,'split:'||?2,?4,?4
                FROM study_segment WHERE id=?1",params![id,tail,end,now])?;
        }
        if *a < start || *b > end {
            let (left, right) = if *a < start { (*a, start) } else { (end, *b) };
            db.execute("UPDATE study_segment SET start_ms=?2,end_ms=?3,revision=revision+1,updated_at=?4 WHERE id=?1",
                params![id,left,right,now])?;
        } else {
            db.execute("UPDATE study_segment SET deleted_at=?2,updated_at=?2,note=NULL,revision=revision+1 WHERE id=?1",params![id,now])?;
        }
    }
    let segments: Vec<_> = affected.iter().map(|(id, _, _)| id.as_str()).collect();
    recheck_sessions(db, &segments, now)?;
    let until = end.min(now.saturating_add(1));
    if start < until {
        db.execute(
            "INSERT INTO study_exclusion(start_ms,end_ms,course_id)
           SELECT ?1,?2,?3 WHERE NOT EXISTS(SELECT 1 FROM study_exclusion
             WHERE start_ms<=?1 AND end_ms>=?2 AND (course_id IS NULL OR course_id IS ?3))",
            params![start, until, course],
        )?;
    }
    Ok((events + affected.len()) as i64)
}

/// Session-derived events lose their proof when intervals are removed.
/// Only touch live events belonging to affected sessions. A separately
/// deleted event stays tombstoned even when enough time remains.
fn recheck_sessions(db: &Connection, segments: &[&str], now: i64) -> AppResult<()> {
    if segments.is_empty() {
        return Ok(());
    }
    let mut affected = db.prepare(
        "SELECT DISTINCT e.id,e.kind,e.occurrence_id,e.happened_at
         FROM json_each(?1) removed JOIN study_segment g ON g.id=removed.value
         JOIN study_session s ON s.id=g.session_id
         JOIN study_event e ON e.kind=s.kind
          AND e.entity_id=CASE s.kind WHEN 'read' THEN s.material_id ELSE s.entity_id END
          AND e.occurrence_id=CASE s.kind WHEN 'read' THEN s.id ELSE s.entity_id END
         WHERE s.kind IN ('read','focus') AND e.deleted_at IS NULL",
    )?;
    let events = affected
        .query_map([serde_json::to_string(segments)?], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    for (id, kind, key, at) in events {
        let read = kind == "read";
        let sql = if read {
            "SELECT start_ms,end_ms FROM study_segment
             WHERE session_id=?1 AND deleted_at IS NULL ORDER BY start_ms"
        } else {
            "SELECT g.start_ms,g.end_ms FROM study_session s JOIN study_segment g ON g.session_id=s.id
             WHERE s.kind='focus' AND s.entity_id=?1 AND g.deleted_at IS NULL ORDER BY g.start_ms"
        };
        let mut proof = db.prepare_cached(sql)?;
        let mut needed = if read { 300_000 } else { 60_000 };
        let mut cursor = i64::MIN;
        let mut reached = None;
        // Merge overlapping windows of one timer before checking the same
        // thresholds used by sessions::pulse. Reading is dated at minute five.
        for row in proof.query_map([key], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (start, end) = row?;
            let begin = cursor.max(start);
            if end <= begin {
                continue;
            }
            if end.saturating_sub(begin) >= needed {
                reached = Some(begin + needed);
                break;
            }
            needed -= end - begin;
            cursor = end;
        }
        match reached {
            None => {
                db.execute(
                    "UPDATE study_event SET deleted_at=?2,revision=revision+1 WHERE id=?1",
                    params![id, now],
                )?;
            }
            Some(time) if read && time != at => {
                db.execute(
                    "UPDATE study_event SET happened_at=?2,revision=revision+1 WHERE id=?1",
                    params![id, time],
                )?;
            }
            _ => (),
        }
    }
    Ok(())
}
