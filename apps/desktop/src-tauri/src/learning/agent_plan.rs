//! Transaction-aware ordinary plans. A preview never needs a real plan ID,
//! exam date or policy. Daily limits constrain this proposal only. Existing
//! shared budget allocations, commitments and course policies stay in force.

use super::{
    budget::{CourseUsage, DayAllocation, DayInput, allocate_day},
    mastery::compute_kp_mastery_for_ids,
    plan_store::{self, digest},
    scheduler,
    sprint::{Activity, Scheduled, merge, window_conflict},
};
use crate::{
    error::{AppError, AppResult},
    review_contract::{StoredAllocation, occurrence_key},
};
use chrono::{Days, Duration, Local, NaiveDate, TimeZone};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

mod publication;
pub(crate) use publication::{apply, undo};

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Scope {
    course_ids: Vec<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Intent {
    kind: String,
    title: String,
    start_day: String,
    minutes: Vec<i64>,
    #[serde(default)]
    moves: Vec<Move>,
    #[serde(default)]
    focus_kp_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Move {
    index: usize,
    day: String,
    minutes: i64,
    start_minute: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    id: Option<String>,
    course: Option<String>,
    material: Option<String>,
    before: Option<String>,
    title: String,
}

#[derive(Serialize, Deserialize)]
struct Edit {
    before: Option<Scheduled>,
    row: Scheduled,
    material: Option<String>,
    title: String,
}

struct Topic {
    id: Option<String>,
    material: Option<String>,
    title: String,
    stage: &'static str,
}

fn invalid() -> AppError {
    AppError::invalid_input("请检查计划的课程、资料、日期范围、任务和分钟数。")
}

fn ensure(ok: bool) -> AppResult<()> {
    if ok { Ok(()) } else { Err(invalid()) }
}

fn distinct<T: Ord>(values: &[T]) -> bool {
    values.iter().collect::<BTreeSet<_>>().len() == values.len()
}

fn valid_minutes(minutes: i64) -> bool {
    (1..=1440).contains(&minutes)
}

fn dates(request: &Intent, now: i64) -> AppResult<BTreeMap<String, i64>> {
    let first = plan_store::date(&request.start_day).map_err(|_| invalid())?;
    ensure(
        first >= scheduler::local_date_from_millis(now)
            && request.kind == "plan"
            && (1..=160).contains(&request.title.trim().chars().count())
            && !request.title.chars().any(char::is_control)
            && (1..=90).contains(&request.minutes.len())
            && distinct(&request.focus_kp_ids),
    )?;
    let mut days = BTreeMap::new();
    for (i, minutes) in request.minutes.iter().enumerate() {
        let day = first
            .checked_add_days(Days::new(i as u64))
            .ok_or_else(invalid)?;
        ensure(
            valid_minutes(*minutes)
                && day.to_string().len() == 10
                && Local
                    .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
                    .single()
                    .is_some(),
        )?;
        days.insert(day.to_string(), *minutes);
    }
    let mut moved = BTreeSet::new();
    for m in &request.moves {
        ensure(
            moved.insert(m.index)
                && days.contains_key(&m.day)
                && valid_minutes(m.minutes)
                && (0..=1440 - m.minutes).contains(&m.start_minute.unwrap_or(0)),
        )?;
    }
    Ok(days)
}

// Use the scheduler's evidence-based priority, with a deterministic tie break.
// A file with no extracted points still has a real title and source ID.
fn topics(
    db: &Connection,
    scope: &Scope,
    course: &str,
    label: &str,
    focus: &mut BTreeSet<String>,
    now: i64,
) -> AppResult<Vec<Topic>> {
    let mut materials = db
        .prepare(
            "SELECT id,title FROM material WHERE course_id=?1 AND deleted_at IS NULL
         AND (?2 IS NULL OR id=?2)
         AND (NOT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?3)
              OR id IN (SELECT material_id FROM plan_material WHERE plan_id=?3))
         ORDER BY id",
        )?
        .query_map(params![course, scope.material_id, scope.plan_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    ensure(scope.material_id.is_none() || !materials.is_empty())?;
    let explicit: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?)",
        [&scope.plan_id],
        |r| r.get(0),
    )?;
    let mut points=db.prepare(
        "SELECT id,material_id FROM knowledge_point WHERE course_id=? AND deleted_at IS NULL ORDER BY id")?
        .query_map([course],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?)))?
        .collect::<Result<BTreeMap<_,_>,_>>()?;
    points.retain(|_, m| match m {
        Some(id) => materials.contains_key(id),
        None => !explicit && scope.material_id.is_none(),
    });
    let ids = points.keys().cloned().collect::<Vec<_>>();
    let mut metrics = compute_kp_mastery_for_ids(db, &ids, now)?
        .into_values()
        .collect::<Vec<_>>();
    metrics.sort_by(|a, b| {
        (!focus.contains(&a.kp_id), a.study_priority())
            .cmp(&(!focus.contains(&b.kp_id), b.study_priority()))
            .then_with(|| a.mastery_score.total_cmp(&b.mastery_score))
            .then_with(|| b.importance.cmp(&a.importance))
            .then_with(|| a.kp_id.cmp(&b.kp_id))
    });
    let mut topics = Vec::new();
    for m in metrics {
        focus.remove(&m.kp_id);
        let material = points.remove(&m.kp_id).ok_or_else(invalid)?;
        if let Some(id) = &material {
            materials.remove(id);
        }
        let stage = if m.open_mistake_count > 0 {
            "mistakes"
        } else if m.due_card_count > 0 || m.schedule_tier() == "mastered" {
            "review"
        } else if m.attempt_count > 0 {
            "practice"
        } else {
            "learn"
        };
        topics.push(Topic {
            id: Some(m.kp_id),
            material,
            title: m.title,
            stage,
        });
    }
    topics.extend(materials.into_iter().map(|(id, title)| Topic {
        id: None,
        material: Some(id),
        title,
        stage: "learn",
    }));
    if topics.is_empty() {
        ensure(!explicit)?;
        topics.push(Topic {
            id: None,
            material: None,
            title: label.to_owned(),
            stage: "review",
        });
    }
    Ok(topics)
}

type Reservations = BTreeMap<String, StoredAllocation>;

// Preserve even other plans' automatic rows. Stored reservations are frozen
// at their own amount, so an ordinary plan cannot borrow another course's time.
fn allocate(
    day: &str,
    cap: i64,
    stored: Option<&(i64, Reservations)>,
    rows: &[Activity],
    demand: &[String],
) -> DayAllocation {
    let mut input = DayInput {
        day: day.into(),
        total_minutes: cap,
        ..Default::default()
    };
    let mut usage = BTreeMap::<String, CourseUsage>::new();
    if let Some((total, entries)) = stored {
        input.total_minutes = input.total_minutes.min(*total);
        for (course, a) in entries {
            // Sprints persist zero on unused days. Only an explicit zero
            // (locked or requested) forbids new work in the remaining time.
            usage.entry(course.clone()).or_default().frozen = a
                .locked_minutes
                .or(a.requested_minutes)
                .or((a.minutes != 0).then_some(a.minutes));
        }
    }
    for item in rows {
        let row = &item.row;
        let u = usage.entry(row.course_id.clone()).or_default();
        u.preserved.insert(row.occurrence_key.clone());
        u.rows.push(row.clone());
    }
    for id in demand {
        usage.entry(id.clone()).or_default().remaining_demand = cap;
    }
    let rows = usage
        .into_iter()
        .map(|(course_id, u)| CourseUsage { course_id, ..u })
        .collect::<Vec<_>>();
    allocate_day(&input, &rows)
}

fn describe(row: &Scheduled, title: &str) -> String {
    let time = row
        .start_minute
        .map(|v| format!(" {:02}:{:02}", v / 60, v % 60))
        .unwrap_or_default();
    format!("{}{} · {} min · {}", row.day, time, row.minutes, title)
}

fn task_change(id: &str, before: Option<String>, title: &str, row: &Scheduled) -> Value {
    let mut v = json!({"id":id,"type":"planTask","before":before,"after":title,"day":row.day,"minutes":row.minutes});
    if let Some(minute) = row.start_minute {
        v["startMinute"] = json!(minute);
    }
    v
}

fn policy(db: &Connection, course: &str) -> AppResult<(String, Option<String>, i64)> {
    Ok(db.query_row("SELECT mode,exam_day,coalesce(exam_minute,1440) FROM rs_course_policy WHERE course_id=?",
        [course],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.unwrap_or((String::new(),None,1440)))
}

fn is_wall_clock_slot(day: NaiveDate, start: i64, minutes: i64) -> bool {
    let midnight = day.and_hms_opt(0, 0, 0).unwrap();
    let local = |m| {
        Local
            .from_local_datetime(&(midnight + Duration::minutes(m)))
            .single()
    };
    match (local(start), local(start + minutes)) {
        (Some(a), Some(b)) => b - a == Duration::minutes(minutes),
        _ => false,
    }
}

// Both publication and the inverse of a reschedule have to fit the live
// calendar. Pins, due times, prior commitments and cross-course reservations
// enter the same allocator and interval checker as the review planner.
fn check_day(
    db: &Connection,
    day: &str,
    cap: i64,
    stored: Option<&(i64, Reservations)>,
    occupied: &[Activity],
    proposed: &[&Scheduled],
    now: i64,
) -> AppResult<(Value, Vec<String>)> {
    let mut conflicts = Vec::new();
    let mut all = occupied.to_vec();
    let today = scheduler::local_date_from_millis(now).to_string();
    let floor = plan_store::local_minute_ceiling(now).ok_or_else(invalid)?;
    let mut closes = BTreeMap::new();
    for row in proposed {
        all.push(Activity {
            row: (*row).clone(),
            not_before: Some((today.clone(), floor)),
            ..Default::default()
        });
    }
    let actual = allocate(day, cap, stored, &all, &[]);
    for issue in actual.conflicts {
        let cause = match issue.reason.as_str() {
            "overlap" => "与已有或跨课程任务时段重叠",
            "completed" => "已完成任务占用预算",
            _ => "超出当日预算或课程锁定额度",
        };
        conflicts.push(format!(
            "{day} · {cause}（{} min）",
            issue.shortfall_minutes
        ));
    }
    let mut windows = Vec::new();
    for mut item in all {
        plan_store::restore_release(&mut item);
        let r = &item.row;
        if r.completed {
            continue;
        }
        let proposed = item.not_before.is_some();
        if !closes.contains_key(&r.course_id) {
            closes.insert(r.course_id.clone(), policy(db, &r.course_id)?);
        }
        let (mode, exam, end) = &closes[&r.course_id];
        let close = if exam.as_deref() == Some(day) {
            *end
        } else {
            1440
        };
        if proposed {
            let first = if day == today { floor } else { 0 };
            let start = r.start_minute.unwrap_or(first);
            if mode == "free" {
                conflicts.push(format!("{day} · 课程已暂停排程，请先在原计划页恢复。"));
            }
            if day < today.as_str()
                || start < first
                || start + r.minutes > close
                || exam.as_deref().is_some_and(|d| d < day && mode == "goal")
                || item.due.as_deref().is_some_and(|d| {
                    d > day
                        || d == day
                            && r.start_minute
                                .is_some_and(|s| s < item.due_minute.unwrap_or(0))
                })
                || r.start_minute.is_some()
                    && !is_wall_clock_slot(plan_store::date(day)?, start, r.minutes)
            {
                conflicts.push(format!(
                    "{day} · 请检查当地可用时段、到期时间和考试截止时间。"
                ));
            }
        }
        windows.push((item, close));
    }
    if let Some(issue) = window_conflict(day, &windows) {
        conflicts.push(format!(
            "{day} · 可用时段不足（{} min）",
            issue.shortfall_minutes
        ));
    }
    let occupied = occupied.iter().map(|a| a.row.minutes).sum::<i64>();
    let minutes = proposed.iter().map(|r| r.minutes).sum::<i64>();
    Ok((
        json!({"day":day,"budget":actual.total_minutes,"occupied":occupied,"minutes":minutes}),
        conflicts,
    ))
}

// The sprint planner has no subject to assign to a legacy task with no
// course. Its time still counts in the shared calendar of an ordinary plan.
fn existing(db: &Connection) -> AppResult<Vec<Activity>> {
    let mut items = plan_store::existing(db)?;
    let mut stmt = db.prepare(&format!(
        "{} AND t.course_id IS NULL ORDER BY t.id",
        scheduler::PLAN_DAILY_TASK_SELECT_PREFIX
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let task = scheduler::map_plan_daily_task_row(r)?;
        let minutes = task.minutes.unwrap_or(match task.stage.as_str() {
            "preview" => 10,
            "mistakes" => 15,
            _ => 20,
        });
        items.push(Activity {
            row: Scheduled {
                occurrence_key: task
                    .occurrence_key
                    .unwrap_or_else(|| occurrence_key("", "legacy", &task.id, "0")),
                day: task.scheduled_date,
                minutes,
                start_minute: r.get(18)?,
                completed: task.completed,
                completed_day: task.completed_day.or_else(|| {
                    task.completed
                        .then(|| scheduler::local_date_from_millis(task.updated_at).to_string())
                }),
                legacy: true,
                ..Default::default()
            },
            ..Default::default()
        });
    }
    Ok(items)
}

fn calendar(existing: &[Activity], exclude: &BTreeSet<&str>) -> BTreeMap<String, Vec<Activity>> {
    let mut calendar = BTreeMap::<String, Vec<Activity>>::new();
    for (key, item) in merge(existing) {
        if !exclude.contains(key.as_str()) {
            calendar
                .entry(item.row.booked_day().to_owned())
                .or_default()
                .push(item);
        }
    }
    calendar
}

pub(crate) fn preview(
    db: &Connection,
    scope: &Value,
    intent: &Value,
    now: i64,
) -> AppResult<Value> {
    plan_store::read(db, |db| compute(db, scope, intent, now))
}

fn compute(db: &Connection, raw_scope: &Value, intent: &Value, now: i64) -> AppResult<Value> {
    let scope: Scope = serde_json::from_value(raw_scope.clone()).map_err(|_| invalid())?;
    let req: Intent = serde_json::from_value(intent.clone()).map_err(|_| invalid())?;
    let dates = dates(&req, now)?;
    let courses = &scope.course_ids;
    ensure(
        !courses.is_empty()
            && distinct(courses)
            && (scope.material_id.is_none() || courses.len() == 1),
    )?;
    let subjects = plan_store::plan_subjects(db)?;
    let budgets = plan_store::budgets(db, &subjects)?;
    let mut labels = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut focus = req.focus_kp_ids.iter().cloned().collect::<BTreeSet<_>>();
    let mut conflicts = Vec::new();
    let mut omitted = Vec::new();
    for id in courses {
        ensure(id != crate::db::RESEARCH_LIBRARY_COURSE_ID)?;
        let (label,updated)=db.query_row("SELECT title,updated_at FROM course WHERE id=? AND deleted_at IS NULL AND is_implicit<>2",
            [id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).optional()?.ok_or_else(invalid)?;
        let options = topics(db, &scope, id, &label, &mut focus, now)?;
        sources.insert(id, options);
        labels.insert(id, (label, updated));
    }
    ensure(focus.is_empty())?;
    let title = req.title.trim();
    let mut plans = Vec::new();
    if let Some(id) = &scope.plan_id {
        ensure(subjects.get(id) == Some(&courses.iter().cloned().collect()))?;
        let p = crate::materials::plan_list(db)?
            .into_iter()
            .find(|p| p.id == *id)
            .ok_or_else(invalid)?;
        ensure(p.course_id.as_ref().is_none_or(|c| courses.contains(c)))?;
        plans.push(Plan {
            id: Some(p.id),
            course: p.course_id,
            material: None,
            before: Some(p.title),
            title: title.to_owned(),
        });
    } else {
        for course in courses {
            plans.push(Plan {
                id: None,
                course: Some(course.clone()),
                material: scope.material_id.clone(),
                before: None,
                title: title.to_owned(),
            });
        }
    }
    let current = existing(db)?;
    let merged = merge(&current);
    let mut edits = Vec::new();
    if let Some(id) = &scope.plan_id {
        for item in &current {
            let r = &item.row;
            if !r.plan_ids.contains(id) || !dates.contains_key(&r.day) {
                continue;
            }
            ensure(courses.contains(&r.course_id))?;
            if let Some(material) = &scope.material_id {
                let topic_matches = sources[&r.course_id]
                    .iter()
                    .any(|t| t.id.is_some() && t.id == r.kp_id);
                if item.material_id.as_ref() != Some(material) && !topic_matches {
                    continue;
                }
            }
            if !req.focus_kp_ids.is_empty()
                && !r
                    .kp_id
                    .as_ref()
                    .is_some_and(|id| req.focus_kp_ids.contains(id))
            {
                continue;
            }
            edits.push(Edit {
                before: Some(r.clone()),
                row: r.clone(),
                title: item.title.clone(),
                material: item.material_id.clone(),
            });
        }
    }
    if edits.is_empty() {
        let zh = scheduler::resolve_schedule_is_zh(db, None)?;
        let booked = calendar(&current, &BTreeSet::new());
        for (i, (day, cap)) in dates.iter().enumerate() {
            let base = allocate(
                day,
                *cap,
                budgets.get(day),
                booked.get(day).map(Vec::as_slice).unwrap_or_default(),
                courses,
            );
            for course in courses {
                let a = base
                    .allocations
                    .iter()
                    .find(|a| a.course_id == *course)
                    .ok_or_else(invalid)?;
                let minutes = a.minutes - a.scheduled_minutes;
                let topics = &sources[course];
                let topic = &topics[i % topics.len()];
                let stage = if i < topics.len() {
                    topic.stage
                } else if i / topics.len() == 1 && topic.stage == "learn" {
                    "practice"
                } else {
                    "review"
                };
                let prefix = scheduler::localized_stage_prefix(stage, zh);
                let label = &labels[course].0;
                let title = if courses.len() > 1 {
                    format!("{label} · {prefix}{}", topic.title)
                } else {
                    format!("{prefix}{}", topic.title)
                };
                let row = Scheduled {
                    course_id: course.to_owned(),
                    day: day.clone(),
                    kp_id: topic.id.clone(),
                    stage: stage.into(),
                    occurrence_key: occurrence_key(course, "ordinary", "draft", &i.to_string()),
                    minutes: minutes.max(1),
                    ..Default::default()
                };
                edits.push(Edit {
                    before: None,
                    row,
                    material: topic.material.clone(),
                    title,
                });
            }
        }
        for (id, topics) in &sources {
            for t in topics.iter().skip(dates.len()).take(20) {
                omitted.push(format!("{} · {}", labels[id].0, t.title));
            }
            if topics.len() > dates.len() + 20 {
                omitted.push(format!(
                    "{} · 另有 {} 项未排入",
                    labels[id].0,
                    topics.len() - dates.len() - 20
                ));
            }
        }
    }
    for m in &req.moves {
        let edit = edits.get_mut(m.index).ok_or_else(invalid)?;
        let r = &mut edit.row;
        if edit.before.is_some()
            && r.day == m.day
            && r.minutes == m.minutes
            && r.start_minute == m.start_minute
        {
            continue;
        }
        let locked = budgets
            .get(&r.day)
            .and_then(|(_, a)| a.get(&r.course_id))
            .is_some_and(|a| a.locked_minutes.is_some());
        if edit.before.is_some()
            && (r.completed
                || r.manual
                || locked
                || merged[&r.occurrence_key].row.plan_ids.len() > 1)
        {
            conflicts.push(format!(
                "{} · {} 已完成、锁定或由多个计划共享，无法移动。",
                r.day, edit.title
            ));
            continue;
        }
        r.day = m.day.clone();
        r.start_minute = m.start_minute;
        r.minutes = m.minutes;
        r.manual = true;
        r.legacy = false;
    }

    let mut changes = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        let before = edit.before.as_ref().map(|r| describe(r, &edit.title));
        changes.push(task_change(&i.to_string(), before, &edit.title, &edit.row));
    }
    for p in &plans {
        if let Some(before) = &p.before
            && before != &p.title
        {
            changes.push(json!({"id":p.id,"type":"plan","before":before,"after":p.title}));
        }
    }
    edits.retain(|e| e.before.as_ref() != Some(&e.row));
    if edits.is_empty() && plans.iter().all(|p| p.before.as_ref() == Some(&p.title)) {
        conflicts.push("计划尚无变更，请调整任务日期、时长或计划标题。".into());
    }
    let replaced = edits
        .iter()
        .filter_map(|e| e.before.as_ref().map(|r| r.occurrence_key.as_str()))
        .collect();
    let calendar = calendar(&current, &replaced);
    let mut days = Vec::new();
    for (day, limit) in &dates {
        let occupied = calendar.get(day).map(Vec::as_slice).unwrap_or_default();
        let proposed = edits
            .iter()
            .map(|e| &e.row)
            .filter(|r| r.day == *day)
            .collect::<Vec<_>>();
        let (summary, issues) =
            check_day(db, day, *limit, budgets.get(day), occupied, &proposed, now)?;
        days.push(summary);
        conflicts.extend(issues);
    }
    let version = digest(&(plan_store::version(db, now)?, labels, raw_scope))?;
    Ok(
        json!({"version":version,"changes":changes,"conflicts":conflicts,"days":days,"omitted":omitted,
        "plans":plans,"edits":edits,"intent":intent}),
    )
}
