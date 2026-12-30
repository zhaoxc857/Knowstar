//! Change one course in the shared calendar, under the same lock as publication.
use super::{
    guide::{conflict, invalid},
    plan_store,
    review_api::*,
    scheduler,
    sprint::Activity,
};
use crate::error::AppResult;
use crate::materials::review_source::{PageSummary, SourceListReq, source_list};
use crate::review_contract::occurrence_key;
use chrono::{DateTime, Local, Timelike};
use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub fn change_mode(
    conn: &mut Connection,
    req: ReviewCourseModeReq,
    now: i64,
) -> AppResult<PlanState> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let scope = ReviewPlanStateReq {
        course_ids: vec![req.course_id.clone()],
        plan_ids: vec![],
    };
    let mut before = plan_store::state(&tx, &scope, now)?;
    if before.version != req.version {
        return Err(conflict());
    }
    let active = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM course WHERE id=? AND deleted_at IS NULL AND is_implicit<>2)",
        [&req.course_id],
        |r| r.get::<_, bool>(0),
    )?;
    if !active || req.plan_id.as_ref().is_some_and(|id| id.trim().is_empty()) {
        return Err(invalid());
    }
    if let Some(id) = &req.plan_id
        && !plan_store::plan_subjects(&tx)?
            .get(id)
            .is_some_and(|ids| ids.contains(&req.course_id))
    {
        return Err(invalid());
    }
    if req.mode != "free" {
        let conflicts = resume(&tx, &req, &before, now)?;
        if !conflicts.is_empty() {
            before.conflicts = conflicts;
            return Ok(before);
        }
    } else {
        if req.goal.is_some() || !req.days.is_empty() || req.cursor.is_some() {
            return Err(invalid());
        }
        // Pausing keeps the existing goal, owner and cursor, even if the caller
        // entered from a different plan that also includes this subject.
        tx.execute(
            "INSERT INTO rs_course_policy(course_id,mode,owner_plan_id,version,updated_at)
       VALUES(?1,'free',?2,?3,?4) ON CONFLICT(course_id) DO UPDATE SET
       mode='free',version=excluded.version,updated_at=excluded.updated_at",
            params![req.course_id, req.plan_id, Uuid::new_v4().to_string(), now],
        )?;
    }
    let state = plan_store::state(&tx, &scope, now)?;
    tx.commit()?;
    Ok(state)
}

// A resume transaction plans with confirmed minutes, never with a fresh
// share of the global budget. Classroom limits suggestions before merging.
pub(super) struct Resume {
    pub(super) classroom: Option<Classroom>,
}
pub(super) struct Classroom {
    material: String,
    sections: BTreeMap<String, Zone>,
}
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Zone {
    Earlier,
    Next,
    Current,
}
impl Classroom {
    pub(super) fn include(&self, item: &mut Activity, zh: bool) -> bool {
        if item.due.is_some() {
            return true;
        }
        if item.material_id.as_ref() != Some(&self.material) {
            return false;
        }
        let Some(kp) = &item.row.kp_id else {
            return true;
        };
        match self.sections.get(&item.section) {
            Some(Zone::Earlier) => item.weak,
            Some(Zone::Current) => {
                item.focused = true;
                true
            }
            Some(Zone::Next) if item.weak => {
                let old = scheduler::localized_stage_prefix(&item.row.stage, zh);
                let prefix = scheduler::localized_stage_prefix("preview", zh);
                item.title = format!(
                    "{prefix}{}",
                    item.title.strip_prefix(old).unwrap_or(&item.title)
                );
                item.row.stage = "preview".into();
                item.row.occurrence_key = occurrence_key(&item.row.course_id, "preview", kp, "0");
                item.row.minutes = 10;
                item.focused = false;
                true
            }
            _ => false,
        }
    }
}

pub(super) fn classroom(
    db: &Connection,
    course: &str,
    owner: &str,
    cursor: &Cursor,
) -> AppResult<Option<Classroom>> {
    if !cursor.valid_shape() {
        return Err(invalid());
    }
    // Check ownership before looking up the revision. A stale cursor can be
    // reselected, but a foreign source must never be exposed as a valid one.
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM material m WHERE m.id=?1 AND m.course_id=?2
         AND (NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3)
         OR EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3 AND material_id=m.id)))",
        params![cursor.material_id, course, owner],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(invalid());
    }
    let summary = match source_list(
        db,
        SourceListReq {
            material_ids: vec![cursor.material_id.clone()],
        },
    ) {
        Ok(mut sources) => sources.pop().ok_or_else(invalid)?,
        Err(e) if e.code == "review_scope_invalid" => return Ok(None),
        Err(e) => return Err(e),
    };
    if summary.revision != cursor.revision {
        return Ok(None);
    }
    let readable = |p: &PageSummary| matches!(p.state.as_str(), "ready" | "partial");
    let (start, end) = if let Some(id) = &cursor.chapter_id {
        let Some(c) = summary.chapters.iter().find(|c| &c.id == id) else {
            return Ok(None);
        };
        if !summary
            .pages
            .iter()
            .any(|p| p.page >= c.start_page && p.page <= c.end_page && readable(p))
        {
            return Ok(None);
        }
        (c.start_page, c.end_page)
    } else {
        let page = i32::try_from(cursor.page.ok_or_else(invalid)?).map_err(|_| invalid())?;
        if !summary.pages.get((page - 1) as usize).is_some_and(readable) {
            return Ok(None);
        }
        summary
            .chapters
            .iter()
            .filter(|c| c.start_page <= page && c.end_page >= page)
            .min_by_key(|c| c.end_page - c.start_page)
            .map_or((page, page), |c| (c.start_page, c.end_page))
    };
    let next = summary
        .chapters
        .iter()
        .filter(|c| c.start_page > end)
        .min_by_key(|c| c.start_page)
        .map(|c| (c.start_page, c.end_page))
        .or_else(|| {
            summary
                .pages
                .iter()
                .find(|p| p.page > end && readable(p))
                .map(|p| (p.page, p.page))
        });
    // The legacy section tree uses reader positions. Hidden pages have no
    // reader index, so the physical page number itself cannot join it.
    let mut positions = BTreeMap::new();
    for page in summary.pages.iter().filter(|p| readable(p)) {
        let Some(reader) = page.reader_page else {
            continue;
        };
        let zone = if page.page < start {
            Zone::Earlier
        } else if page.page <= end {
            Zone::Current
        } else if next.is_some_and(|(a, b)| a <= page.page && page.page <= b) {
            Zone::Next
        } else {
            continue;
        };
        positions.insert(reader, zone);
    }
    let mut sections = BTreeMap::new();
    let mut stmt = db.prepare("SELECT id,page_start,page_end FROM section WHERE material_id=?")?;
    let mut rows = stmt.query([&cursor.material_id])?;
    while let Some(row) = rows.next()? {
        let (a, b) = (row.get::<_, i32>(1)?, row.get::<_, i32>(2)?);
        if a <= b
            && let Some(zone) = positions.range(a..=b).map(|(_, z)| *z).max()
        {
            sections.insert(row.get(0)?, zone);
        }
    }
    Ok(Some(Classroom {
        sections,
        material: cursor.material_id.clone(),
    }))
}

fn issue(course: &str, day: &str, reason: &str, shortfall_minutes: i64) -> Conflict {
    Conflict {
        course_id: Some(course.into()),
        day: day.into(),
        reason: reason.into(),
        shortfall_minutes,
        occurrence_keys: vec![],
    }
}

fn confirmed_days(
    db: &Connection,
    req: &ReviewCourseModeReq,
    owner: &str,
    today: &str,
) -> AppResult<Vec<DayInput>> {
    let stored = plan_store::budgets(db, &plan_store::plan_subjects(db)?)?;
    let mut selected = BTreeSet::new();
    for d in &req.days {
        let (total, map) = stored.get(&d.day).ok_or_else(invalid)?;
        let a = map.get(&req.course_id).ok_or_else(invalid)?;
        let [asked] = &d.allocations[..] else {
            return Err(invalid());
        };
        if d.day.as_str() < today
            || !selected.insert(d.day.clone())
            || d.total_minutes != *total
            || asked.course_id != req.course_id
            || asked.requested_minutes != a.requested_minutes
            || asked.locked_minutes != a.locked_minutes
            || !a.plan_ids.iter().any(|p| p == owner)
        {
            return Err(invalid());
        }
    }
    let mut days = Vec::new();
    for (day, (total_minutes, map)) in stored {
        if day.as_str() < today {
            continue;
        }
        let Some(a) = map.get(&req.course_id) else {
            continue;
        };
        if !a.plan_ids.iter().any(|p| p == owner) || a.minutes <= 0 {
            continue;
        }
        // A nonempty request must not hide a committed day by omitting it.
        if !selected.is_empty() && !selected.contains(&day) {
            return Err(invalid());
        }
        days.push(DayInput {
            day,
            total_minutes,
            allocations: vec![Allocation {
                course_id: req.course_id.clone(),
                locked_minutes: Some(a.minutes),
                requested_minutes: None,
            }],
        });
    }
    Ok(days)
}

fn resume(
    db: &Connection,
    req: &ReviewCourseModeReq,
    before: &PlanState,
    now: i64,
) -> AppResult<Vec<Conflict>> {
    let course = &req.course_id;
    let owner = req.plan_id.as_ref().ok_or_else(invalid)?;
    let today = scheduler::local_date_from_millis(now).to_string();
    let classroom = match (&*req.mode, &req.cursor) {
        ("classroom", Some(cursor)) => {
            let Some(window) = classroom(db, course, owner, cursor)? else {
                return Ok(vec![issue(course, &today, "staleCursor", 0)]);
            };
            Some(window)
        }
        ("goal", None) if req.goal.is_some() => None,
        _ => return Err(invalid()),
    };
    let days = confirmed_days(db, req, owner, &today)?;
    let goal = req
        .goal
        .clone()
        .or_else(|| {
            before
                .draft
                .courses
                .iter()
                .find(|g| g.plan_id == *owner)
                .cloned()
        })
        .unwrap_or_else(|| CourseGoal {
            course_id: course.clone(),
            plan_id: owner.clone(),
            goal: "pass".into(),
            exam_day: days.last().map_or_else(|| today.clone(), |d| d.day.clone()),
            ..Default::default()
        });
    if goal.course_id != *course || goal.plan_id != *owner || goal.exam_day < today {
        return Err(invalid());
    }
    let clock = DateTime::from_timestamp_millis(now)
        .ok_or_else(invalid)?
        .with_timezone(&Local);
    if goal.exam_day == today
        && goal
            .exam_minute
            .is_some_and(|close| close <= i64::from(clock.num_seconds_from_midnight() / 60))
    {
        return Err(invalid());
    }
    let draft = PlanDraft {
        courses: vec![goal.clone()],
        days,
        version: req.version.clone(),
        ..Default::default()
    };
    let conflicts = plan_store::resume(db, &draft, now, &Resume { classroom })?;
    if !conflicts.is_empty() {
        return Ok(conflicts);
    }
    db.execute("INSERT INTO rs_course_policy(course_id,mode,cursor_json,owner_plan_id,goal,exam_day,version,updated_at,focus_kp_ids_json,exam_minute)
      VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
      ON CONFLICT(course_id) DO UPDATE SET mode=excluded.mode,cursor_json=excluded.cursor_json,
        owner_plan_id=excluded.owner_plan_id,goal=excluded.goal,exam_day=excluded.exam_day,
        version=excluded.version,updated_at=excluded.updated_at,focus_kp_ids_json=excluded.focus_kp_ids_json,exam_minute=excluded.exam_minute",
        params![course,req.mode,req.cursor.as_ref().map(serde_json::to_string).transpose()?,owner,goal.goal,goal.exam_day,
             Uuid::new_v4().to_string(),now,serde_json::to_string(&goal.focus_kp_ids)?,goal.exam_minute])?;
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
