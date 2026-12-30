//! A pulse is evidence of foreground use, never an elapsed duration.
//! The writer transaction protects owner handoff, checkpoint, and activity deduplication.
use super::{settings, types::StudyPulse};
use crate::error::{AppError, AppResult};
use rusqlite::{Connection, OptionalExtension, params};
use std::{sync::OnceLock, time::Instant};
use uuid::Uuid;

static START: OnceLock<Instant> = OnceLock::new();
static RUN: OnceLock<String> = OnceLock::new();

pub fn ticks() -> i64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

pub fn interrupt(c: &Connection) -> AppResult<()> {
    c.execute(
        "UPDATE study_session SET state='interrupted' WHERE state IN ('active','paused')",
        [],
    )?;
    Ok(())
}

fn invalid() -> AppError {
    AppError::new("study_invalid", "Invalid learning context")
}

struct Context {
    course: Option<String>,
    title: Option<String>,
    material: Option<String>,
}

fn resolve(c: &Connection, p: &StudyPulse) -> AppResult<Context> {
    let entity = p.entity_id.as_deref();
    let mut material = p.material_id.clone();
    let mut course = p.course_id.clone();
    let mut bind = |id: Option<String>, mid: Option<String>| -> AppResult<()> {
        if id.is_some() && course.is_some() && id != course
            || mid.is_some() && material.is_some() && mid != material
        {
            return Err(invalid());
        }
        if id.is_some() {
            course = id;
        }
        if mid.is_some() {
            material = mid;
        }
        Ok(())
    };
    match (p.kind.as_str(), entity) {
        ("focus", Some(id))
            if Uuid::parse_str(id).is_ok() && p.material_id.is_none() && p.course_id.is_none() => {}
        ("read", _)
            if p.material_id.is_some()
                && (entity.is_none() || entity == p.material_id.as_deref()) => {}
        ("note", None) if p.material_id.is_some() => {}
        ("tutor", None) => {}
        ("note" | "review" | "practice" | "tutor", Some(id)) => {
            let query=match p.kind.as_str(){
                // A note stores the course at creation. Resolve its current course
                // through the validated material below, just as for a new note.
                "note"=>"SELECT NULL,material_id FROM learning_quick_note WHERE id=?1 AND deleted_at IS NULL",
                "review"=>"SELECT r.course_id,coalesce(f.material_id,k.material_id) FROM review_card r
                       LEFT JOIN flashcard f ON r.flashcard_id=f.id LEFT JOIN knowledge_point k ON k.id=r.kp_id
                       WHERE r.id=?1 AND r.deleted_at IS NULL",
                "practice"=>"SELECT course_id,material_id FROM question WHERE id=?1 AND deleted_at IS NULL",
                _=>{
                    crate::tutor::repo::get_session(c,id)?;
                    "SELECT CASE scope_type
                      WHEN 'course' THEN scope_id WHEN 'plan' THEN (SELECT course_id FROM study_plan WHERE id=scope_id)
                      WHEN 'kp' THEN (SELECT course_id FROM knowledge_point WHERE id=scope_id)
                      WHEN 'mistake' THEN (SELECT course_id FROM mistake WHERE id=scope_id)
                      WHEN 'artifact' THEN (SELECT course_id FROM artifact WHERE id=scope_id)
                      END,material_id FROM tutor_session WHERE id=?1"
                }
            };
            let (id, mid) = c
                .query_row(query, [id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .ok_or_else(invalid)?;
            bind(id, mid)?;
        }
        _ => return Err(invalid()),
    }
    if let Some(mid) = &material {
        let id: String = c
            .query_row(
                "SELECT course_id FROM material WHERE id=?1 AND deleted_at IS NULL",
                [mid],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(invalid)?;
        if course.as_ref().is_some_and(|v| v != &id) {
            return Err(invalid());
        }
        course = Some(id);
    }
    let mut title = None;
    if let Some(id) = &course {
        let (name,implicit):(String,bool)=c.query_row("SELECT title,is_implicit FROM course WHERE id=?1 AND deleted_at IS NULL AND is_implicit IN (0,1)",[id],
            |r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or_else(invalid)?;
        if implicit {
            course = None;
        } else {
            title = Some(name);
        }
    }
    Ok(Context {
        course,
        title,
        material,
    })
}

struct Session {
    state: String,
    last: i64,
    active: i64,
    tick: i64,
    course: Option<String>,
    material: Option<String>,
}

pub fn pulse(c: &Connection, p: &StudyPulse, owner: &str, now: i64, tick: i64) -> AppResult<bool> {
    let prefs = settings::get(c, p.generation)?;
    if !prefs.enabled {
        return Ok(false);
    }
    if Uuid::parse_str(&p.session_id).is_err()
        || !matches!(
            p.action.as_str(),
            "start" | "beat" | "pause" | "end" | "complete"
        )
    {
        return Err(invalid());
    }
    let run = RUN.get_or_init(|| Uuid::new_v4().to_string());
    let id = &p.session_id;
    let existing = c
        .query_row(
            "SELECT state,last_at,active_at,monotonic_ms,course_id,material_id FROM study_session
         WHERE id=?1 AND owner=?2 AND generation=?3 AND run_id=?4 AND kind=?5 AND entity_id IS ?6",
            params![
                id,
                owner,
                i64::try_from(p.generation).map_err(|_| invalid())?,
                run,
                p.kind,
                p.entity_id
            ],
            |r| {
                Ok(Session {
                    state: r.get(0)?,
                    last: r.get(1)?,
                    active: r.get(2)?,
                    tick: r.get(3)?,
                    course: r.get(4)?,
                    material: r.get(5)?,
                })
            },
        )
        .optional()?;
    if p.action == "start" {
        if !p.active {
            return Ok(false);
        }
        let ctx = resolve(c, p)?;
        if let Some(s) = existing.as_ref() {
            if ctx.course != s.course || ctx.material != s.material || now < s.last {
                return Ok(false);
            }
            if s.state != "paused" {
                return Ok(s.state == "active");
            }
        } else if c
            .prepare("SELECT 1 FROM study_session WHERE id=?1")?
            .exists([id])?
        {
            return Ok(false);
        }
        // A verified focus timer may coincide with a learning window. Both streams
        // share the same UTC union, but each stream has one foreground owner.
        c.execute("UPDATE study_session SET state='paused' WHERE state='active' AND (kind='focus')=(?1='focus')",[&p.kind])?;
        c.execute("INSERT INTO study_session(id,owner,generation,course_id,course_title,material_id,entity_id,kind,
            state,started_at,last_at,active_at,monotonic_ms,run_id)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'active',?9,?9,?9,?10,?11)
            ON CONFLICT(id) DO UPDATE SET state='active',last_at=excluded.last_at,
              active_at=excluded.active_at,monotonic_ms=excluded.monotonic_ms",
            params![id,owner,i64::try_from(p.generation).map_err(|_| invalid())?,ctx.course,ctx.title,ctx.material,p.entity_id,p.kind,now,tick,run])?;
        return Ok(true);
    }
    let Some(s) = existing else { return Ok(false) };
    if s.state != "active" {
        if s.state == "paused" && p.action == "end" {
            c.execute("UPDATE study_session SET state='ended' WHERE id=?1", [id])?;
        }
        return Ok(false);
    }
    let elapsed = tick.saturating_sub(s.tick);
    let wall = now.saturating_sub(s.last);
    if !(0..=40_000).contains(&elapsed)
        || !(0..=40_000).contains(&wall)
        || wall.abs_diff(elapsed) > 1500
    {
        c.execute("UPDATE study_session SET state='paused' WHERE id=?1", [id])?;
        return Ok(false);
    }
    let deadline = s.active.saturating_add(prefs.idle_seconds * 1000);
    let end = now.min(deadline);
    if end > s.last {
        let updated = c.execute(
            "UPDATE study_segment SET end_ms=?1,updated_at=?1,revision=revision+1
            WHERE session_id=?2 AND end_ms=?3 AND deleted_at IS NULL AND timezone=?4",
            params![end, id, s.last, prefs.timezone],
        )?;
        if updated == 0 {
            let key = Uuid::new_v4().to_string();
            c.execute("INSERT INTO study_segment(id,session_id,course_id,course_title,material_id,start_ms,end_ms,
                    timezone,kind,source,request_id,created_at,updated_at)
                SELECT ?1,id,course_id,course_title,material_id,last_at,?2,?3,kind,
                  CASE kind WHEN 'focus' THEN 'confirmed_focus' ELSE 'auto' END,?1,?2,?2
                FROM study_session WHERE id=?4",params![key,end,prefs.timezone,id])?;
        }
    }
    let next = match p.action.as_str() {
        "end" | "complete" => "ended",
        "beat" if now < deadline => "active",
        _ => "paused",
    };
    c.execute("UPDATE study_session SET state=?1,last_at=?2,active_at=CASE WHEN ?3 THEN ?2 ELSE active_at END,
        monotonic_ms=?4 WHERE id=?5",params![next,end,p.active,tick,id])?;
    if p.kind == "read" || (p.kind == "focus" && p.action == "complete" && now <= deadline) {
        let read = p.kind == "read";
        let required = if read { 300_000 } else { 60_000 };
        let total:i64=c.query_row("SELECT coalesce(sum(g.end_ms-g.start_ms),0) FROM study_segment g JOIN study_session s
            ON s.id=g.session_id WHERE g.deleted_at IS NULL AND (s.id=?1 OR (?2 AND s.kind='focus' AND s.entity_id=?3))",
            params![id,!read,p.entity_id],|r|r.get(0))?;
        if total >= required {
            c.execute("INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,course_id,course_title,material_id,happened_at)
                  SELECT ?1,kind,CASE kind WHEN 'read' THEN 'material' ELSE 'focus' END,
                    CASE kind WHEN 'read' THEN material_id ELSE entity_id END,
                    CASE kind WHEN 'read' THEN id ELSE entity_id END,course_id,course_title,material_id,?2
                  FROM study_session WHERE id=?3 ON CONFLICT(kind,entity_id,occurrence_id) DO NOTHING",
                  params![Uuid::new_v4().to_string(),if read {end-(total-required)} else {end},id])?;
        }
    }
    Ok(next == "active")
}
