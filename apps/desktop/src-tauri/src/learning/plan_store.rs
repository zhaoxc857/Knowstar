//! Read, plan and publish from the same SQLite snapshot.
use super::{
    budget::{CourseAllocation, CourseUsage, allocate_day},
    course_mode::Resume,
    guide::{conflict, invalid},
    mastery::collect_scoped_kp_ids,
    review_api::*,
    scheduler::{self, PLAN_DAILY_TASK_SELECT_PREFIX, local_date_from_millis},
    sprint::{Activity, SprintInput, build_sprint, merge, shared_window_conflict},
};
use crate::{
    error::AppResult,
    review_contract::{StoredAllocation, occurrence_key},
};
use chrono::{DateTime, Local, NaiveDate, Timelike};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

type Allocations = BTreeMap<String, StoredAllocation>;
type BudgetMap = BTreeMap<String, (i64, Allocations)>;

pub(super) fn digest(value: &impl serde::Serialize) -> AppResult<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}
fn valid<T>(value: Option<T>) -> AppResult<T> {
    value.ok_or_else(invalid)
}
fn ensure(ok: bool) -> AppResult<()> {
    if ok { Ok(()) } else { Err(invalid()) }
}
fn unique<'a>(items: impl IntoIterator<Item = &'a str>) -> AppResult<()> {
    let mut seen = BTreeSet::new();
    ensure(
        items
            .into_iter()
            .all(|s| !s.trim().is_empty() && seen.insert(s)),
    )
}
pub(super) fn date(day: &str) -> AppResult<NaiveDate> {
    let d = NaiveDate::parse_from_str(day, "%Y-%m-%d").map_err(|_| invalid())?;
    ensure(day.len() == 10 && d.to_string() == day)?;
    Ok(d)
}
pub(super) fn read<T>(
    db: &Connection,
    f: impl FnOnce(&Connection) -> AppResult<T>,
) -> AppResult<T> {
    if !db.is_autocommit() {
        return f(db);
    }
    let tx = db.unchecked_transaction()?;
    let result = f(&tx)?;
    tx.commit()?;
    Ok(result)
}

// A request can add or remove subjects after the initial read, so the version
// covers the shared calendar. No answer, feedback or lesson text is hashed.
pub(super) fn version(db: &Connection, now: i64) -> AppResult<String> {
    let local = valid(DateTime::from_timestamp_millis(now))?.with_timezone(&Local);
    let mut hash = Sha256::new();
    hash.update(format!("plan-v1:{}:{}", local.date_naive(), local.offset()));
    for (table, fields) in [
        (
            "rs_day_budget",
            "day,total_minutes,allocations_json,version",
        ),
        (
            "rs_course_policy",
            "course_id,mode,cursor_json,owner_plan_id,goal,exam_day,version,focus_kp_ids_json,exam_minute",
        ),
        (
            "rs_task_slot",
            "task_id,occurrence_key,minutes,manual,start_minute,completed_day,version,material_id,completed_day_estimated",
        ),
        ("rs_task_link", "task_id,origin,source_id,occurrence_key"),
        (
            "plan_daily_task",
            "id,plan_id,course_id,kp_id,stage,scheduled_date,ord,completed,updated_at,deleted_at",
        ),
        ("study_plan", "id,course_id,deadline,updated_at,deleted_at"),
        ("plan_material", "plan_id,material_id,ord"),
        ("course", "id,deleted_at,is_implicit"),
        ("material", "id,course_id,updated_at,deleted_at"),
        (
            "knowledge_point",
            "id,course_id,material_id,section_id,difficulty,importance,updated_at,deleted_at",
        ),
        ("knowledge_point_prereq", "kp_id,prereq_kp_id"),
        ("question", "id,course_id,material_id,updated_at,deleted_at"),
        ("question_kp", "question_id,kp_id"),
        (
            "rs_retest",
            "batch_id,id,kp_id,course_id,question_id,status,due_at,quote_id,updated_at",
        ),
        (
            "review_card",
            "id,course_id,kp_id,flashcard_id,due_at,updated_at,deleted_at",
        ),
        (
            "flashcard",
            "id,course_id,kp_id,material_id,source_task_id,updated_at,deleted_at",
        ),
        ("mistake", "id,kp_id,course_id,status,updated_at,deleted_at"),
        (
            "attempt",
            "id,question_id,is_correct,score,max_score,grading_mode,created_at,updated_at,deleted_at",
        ),
        (
            "rs_card_session",
            "id,question_id,attempt_id,assisted,submitted_at,status,updated_at",
        ),
        ("rs_card_event", "seq,session_id,kind,created_at"),
        (
            "learning_evidence",
            "id,kp_id,source_kind,score,hints_used,created_at,review_question_id",
        ),
    ] {
        hash.update(table);
        let mut stmt = db.prepare(&format!(
            "SELECT json_array({fields}) FROM {table} ORDER BY rowid"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            hash.update(row.get::<_, String>(0)?.as_bytes());
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

// Explicit files take precedence over a plan's default subject. A legacy
// edit can leave policies and daily allocations pointing at old subjects.
pub(super) fn plan_subjects(db: &Connection) -> AppResult<BTreeMap<String, BTreeSet<String>>> {
    let mut by_plan = BTreeMap::<String, BTreeSet<String>>::new();
    let mut stmt = db.prepare("SELECT p.id,CASE WHEN pm.plan_id IS NULL THEN p.course_id ELSE m.course_id END
        FROM study_plan p LEFT JOIN course base ON base.id=p.course_id
        LEFT JOIN plan_material pm ON pm.plan_id=p.id
        LEFT JOIN material m ON m.id=pm.material_id AND m.deleted_at IS NULL
        WHERE p.deleted_at IS NULL AND (p.course_id IS NULL OR (base.deleted_at IS NULL AND base.is_implicit<>2))")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let courses = by_plan.entry(row.get(0)?).or_default();
        if let Some(course) = row.get::<_, Option<String>>(1)? {
            courses.insert(course);
        }
    }
    Ok(by_plan)
}

pub(super) fn budgets(
    db: &Connection,
    subjects: &BTreeMap<String, BTreeSet<String>>,
) -> AppResult<BudgetMap> {
    // Day budgets survive a course's soft deletion. Only live courses can
    // consume calendar capacity. Publishing leaves every other date untouched.
    let active = db
        .prepare("SELECT id FROM course WHERE deleted_at IS NULL AND is_implicit<>2")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<BTreeSet<_>, _>>()?;
    // Validate each day's own sources, which can predate a change of owner.
    let mut map = BudgetMap::new();
    let mut stmt =
        db.prepare("SELECT day,total_minutes,allocations_json FROM rs_day_budget ORDER BY day")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let mut entries: Allocations = serde_json::from_str(&r.get::<_, String>(2)?)?;
        entries.retain(|course, a| {
            if !active.contains(course) {
                return false;
            }
            a.plan_ids
                .retain(|plan| subjects.get(plan).is_some_and(|ids| ids.contains(course)));
            !a.plan_ids.is_empty()
        });
        map.insert(r.get(0)?, (r.get(1)?, entries));
    }
    Ok(map)
}

pub(super) fn existing(db: &Connection) -> AppResult<Vec<Activity>> {
    let mut tasks = Vec::new();
    let mut stmt = db.prepare(&format!(
        "{PLAN_DAILY_TASK_SELECT_PREFIX}
       AND t.course_id IS NOT NULL ORDER BY t.scheduled_date,t.ord,t.id"
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let t = scheduler::map_plan_daily_task_row(r)?;
        let course_id = valid(t.course_id)?;
        let legacy = t.occurrence_key.is_none();
        let occurrence_key = t
            .occurrence_key
            .unwrap_or_else(|| occurrence_key(&course_id, "legacy", &t.id, "0"));
        let completed_day_estimated =
            t.completed_day_estimated || (t.completed && t.completed_day.is_none());
        let completed_day = t.completed_day.or_else(|| {
            t.completed
                .then(|| local_date_from_millis(t.updated_at).to_string())
        });
        let minutes = t.minutes.unwrap_or(match t.stage.as_str() {
            "preview" => 10,
            "mistakes" => 15,
            _ => 20,
        });
        tasks.push(Activity {
            title: t.title,
            material_id: r.get(19)?,
            row: Scheduled {
                task_id: Some(t.id),
                occurrence_key,
                day: t.scheduled_date,
                course_id,
                plan_ids: vec![t.plan_id],
                kp_id: t.kp_id,
                stage: t.stage,
                minutes,
                start_minute: r.get(18)?,
                manual: r.get::<_, Option<bool>>(14)?.unwrap_or(false),
                completed: t.completed,
                completed_day,
                completed_day_estimated,
                legacy,
            },
            ..Default::default()
        });
    }
    // Hiding a row (for example after a plan deletion or material move)
    // cannot refund time already spent. Keep only its occurrence and charge.
    // Visible copies take precedence over anonymous charges.
    let mut seen: BTreeSet<_> = tasks.iter().map(|a| a.row.occurrence_key.clone()).collect();
    let mut stmt = db.prepare(
        "SELECT t.course_id,s.occurrence_key,s.minutes,s.completed_day,t.updated_at
        FROM plan_daily_task t JOIN course c ON c.id=t.course_id
        JOIN rs_task_slot s ON s.task_id=t.id
        WHERE t.completed=1 AND t.deleted_at IS NULL
          AND c.deleted_at IS NULL AND c.is_implicit<>2 ORDER BY t.id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let key = r.get::<_, String>(1)?;
        if !seen.insert(key.clone()) {
            continue;
        }
        let day = r
            .get::<_, Option<String>>(3)?
            .unwrap_or(local_date_from_millis(r.get(4)?).to_string());
        tasks.push(Activity {
            row: Scheduled {
                course_id: r.get(0)?,
                occurrence_key: key,
                minutes: r.get(2)?,
                completed: true,
                day: day.clone(),
                completed_day: Some(day),
                ..Default::default()
            },
            ..Default::default()
        });
    }
    Ok(tasks)
}

fn in_scope(req: &ReviewPlanStateReq, course: &str, plans: &[String]) -> bool {
    (req.course_ids.is_empty() || req.course_ids.iter().any(|id| id == course))
        && (req.plan_ids.is_empty() || plans.iter().any(|id| req.plan_ids.contains(id)))
}

fn current(
    db: &Connection,
    req: &ReviewPlanStateReq,
    now: i64,
    owner_days_only: bool,
) -> AppResult<PlanState> {
    ensure(!req.plan_ids.is_empty() || !req.course_ids.is_empty())?;
    unique(req.plan_ids.iter().map(String::as_str))?;
    unique(req.course_ids.iter().map(String::as_str))?;
    let today = local_date_from_millis(now).to_string();
    let version = version(db, now)?;
    let subjects = plan_subjects(db)?;
    let mut out = PlanState {
        version: version.clone(),
        draft: PlanDraft {
            version,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut stmt=db.prepare("SELECT p.course_id,p.owner_plan_id,p.goal,p.exam_day,p.exam_minute,p.focus_kp_ids_json,p.mode,p.cursor_json
         FROM rs_course_policy p JOIN course c ON c.id=p.course_id
         WHERE c.deleted_at IS NULL AND c.is_implicit<>2 ORDER BY p.course_id")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let course_id: String = r.get(0)?;
        let mut plan_id: Option<String> = r.get(1)?;
        let mode: String = r.get(6)?;
        // A pause is a course preference. Deleting the old plan cannot
        // hide the preference or keep that plan's goal alive.
        if plan_id
            .as_ref()
            .is_some_and(|p| !subjects.get(p).is_some_and(|ids| ids.contains(&course_id)))
        {
            if mode != "free" {
                continue;
            }
            plan_id = None;
        }
        if !in_scope(req, &course_id, plan_id.as_slice()) {
            continue;
        }
        out.modes.push(CourseMode {
            course_id: course_id.clone(),
            mode,
            cursor: r
                .get::<_, Option<String>>(7)?
                .map(|v| serde_json::from_str(&v))
                .transpose()?,
        });
        if let (Some(plan_id), Some(goal), Some(exam_day)) = (plan_id, r.get(2)?, r.get(3)?) {
            out.draft.courses.push(CourseGoal {
                course_id,
                plan_id,
                goal,
                exam_day,
                exam_minute: r.get(4)?,
                focus_kp_ids: serde_json::from_str(&r.get::<_, String>(5)?)?,
            });
        }
    }
    let merged = merge(&existing(db)?);
    let selected: BTreeSet<_> = out
        .draft
        .courses
        .iter()
        .map(|g| g.course_id.clone())
        .collect();
    for (day, (total_minutes, mut map)) in budgets(db, &subjects)? {
        if day < today || !map.keys().any(|id| selected.contains(id)) {
            continue;
        }
        // A mode form must be able to send the displayed days back verbatim.
        // Other plans can have a separate budget for the same subject.
        if owner_days_only
            && !out.draft.courses.iter().any(|g| {
                map.get(&g.course_id)
                    .is_some_and(|a| a.plan_ids.contains(&g.plan_id))
            })
        {
            continue;
        }
        // Mirror compute's fallback for courses with no remaining budget
        // owner. Charge the deduplicated work, never an obsolete lock.
        let mut fallback = Allocations::new();
        for t in merged.values().map(|a| &a.row).filter(|t| {
            t.booked_day() == day
                && !map.contains_key(&t.course_id)
                && !selected.contains(&t.course_id)
        }) {
            fallback.entry(t.course_id.clone()).or_default().minutes += t.minutes;
        }
        map.extend(fallback);
        let mut d = DayInput {
            day: day.clone(),
            total_minutes,
            ..Default::default()
        };
        let mut actual = DayAllocation {
            day: day.clone(),
            total_minutes,
            unallocated_minutes: total_minutes,
            ..Default::default()
        };
        for (id, a) in map {
            let frozen = !selected.contains(&id);
            if !frozen {
                d.allocations.push(Allocation {
                    course_id: id.clone(),
                    locked_minutes: a.locked_minutes,
                    requested_minutes: a.requested_minutes,
                });
            }
            let mut charge = CourseAllocation {
                course_id: id.clone(),
                minutes: a.minutes,
                frozen,
                ..Default::default()
            };
            for t in merged
                .values()
                .map(|a| &a.row)
                .filter(|r| r.course_id == id && r.booked_day() == day)
            {
                charge.scheduled_minutes += t.minutes;
                if t.fixed() {
                    charge.committed_minutes += t.minutes;
                }
            }
            actual.unallocated_minutes = (actual.unallocated_minutes - a.minutes).max(0);
            actual.allocations.push(charge);
        }
        out.day_allocations.push(actual);
        out.draft.days.push(d);
    }
    for row in merged.into_values().map(|a| a.row) {
        if row.plan_ids.is_empty() || !in_scope(req, &row.course_id, &row.plan_ids) {
            continue;
        }
        if row.manual
            && !row.completed
            && out
                .draft
                .courses
                .iter()
                .any(|g| g.course_id == row.course_id && row.plan_ids.contains(&g.plan_id))
            && out.draft.days.iter().any(|d| d.day == row.day)
        {
            out.draft.moves.push(Move {
                occurrence_key: row.occurrence_key.clone(),
                day: row.day.clone(),
                start_minute: row.start_minute,
                minutes: row.minutes,
            });
        }
        out.tasks.push(row);
    }
    out.tasks
        .sort_by(|a, b| a.day.cmp(&b.day).then(a.start_minute.cmp(&b.start_minute)));
    out.digest = digest(&out)?;
    Ok(out)
}

pub fn state(db: &Connection, req: &ReviewPlanStateReq, now: i64) -> AppResult<PlanState> {
    let owner_days_only = req.plan_ids.is_empty() && req.course_ids.len() == 1;
    read(db, |db| current(db, req, now, owner_days_only))
}

fn check_draft(d: &PlanDraft, now: i64) -> AppResult<()> {
    let clock = valid(DateTime::from_timestamp_millis(now))?.with_timezone(&Local);
    let today = clock.date_naive();
    let minute = i64::from(clock.num_seconds_from_midnight() / 60);
    ensure(!d.courses.is_empty() && !d.version.trim().is_empty())?;
    unique(d.courses.iter().map(|c| c.course_id.as_str()))?;
    unique(d.days.iter().map(|d| d.day.as_str()))?;
    unique(d.moves.iter().map(|m| m.occurrence_key.as_str()))?;
    unique(d.confirmed_legacy_task_ids.iter().map(String::as_str))?;
    for g in &d.courses {
        let exam = date(&g.exam_day)?;
        let close = g.exam_minute.unwrap_or(1440);
        ensure(
            matches!(g.goal.as_str(), "pass" | "highScore" | "coverage")
                && !g.plan_id.trim().is_empty()
                && (exam > today || (exam == today && close > minute))
                && (1..=1440).contains(&close),
        )?;
        unique(g.focus_kp_ids.iter().map(String::as_str))?;
    }
    for day in &d.days {
        ensure(date(&day.day)? >= today && (0..=1440).contains(&day.total_minutes))?;
        unique(day.allocations.iter().map(|a| a.course_id.as_str()))?;
        for a in &day.allocations {
            ensure(
                d.courses.iter().any(|c| c.course_id == a.course_id)
                    && [a.requested_minutes, a.locked_minutes]
                        .into_iter()
                        .flatten()
                        .all(|n| (0..=1440).contains(&n)),
            )?;
        }
    }
    for m in &d.moves {
        ensure(
            d.days.iter().any(|d| d.day == m.day)
                && (1..=1440).contains(&m.minutes)
                && (0..=1440 - m.minutes).contains(&m.start_minute.unwrap_or(0)),
        )?;
    }
    Ok(())
}

// A claimed batch is one identity, including items that were already graded.
// Taking the maximum over only the remaining questions would change the key
// part way through a session.
pub(super) fn finish_retest(db: &Connection, batch: &str, now: i64) -> AppResult<()> {
    let group = db
        .query_row(
            "SELECT min(course_id),coalesce(max(due_at),0)
      FROM rs_retest WHERE batch_id=? AND quote_id IS NOT NULL
        AND status IN ('reserved','started','done')
      HAVING count(DISTINCT course_id)=1 AND count(DISTINCT kp_id)=1 AND min(status='done')=1",
            [batch],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    if let Some((course, due)) = group {
        let key = occurrence_key(&course, "retest", batch, &due.to_string());
        scheduler::sync_completion(db, Some(&key), None, true, now)?;
    }
    Ok(())
}

fn due_minute(when: i64) -> Option<i64> {
    if when == 0 {
        return None;
    }
    local_minute_ceiling(when)
}

pub(super) fn local_minute_ceiling(when: i64) -> Option<i64> {
    let local = DateTime::from_timestamp_millis(when)?.with_timezone(&Local);
    let seconds = i64::from(local.num_seconds_from_midnight());
    Some((seconds + 59 + i64::from(local.nanosecond() > 0)) / 60)
}

struct Due {
    key: String,
    when: i64,
    material_id: Option<String>,
}

fn due_work(
    db: &Connection,
    g: &CourseGoal,
    points: &[String],
) -> AppResult<BTreeMap<Option<String>, Vec<Due>>> {
    let mut due = BTreeMap::<Option<String>, Vec<Due>>::new();
    let course = &g.course_id;
    let mut stmt = db.prepare(
        "SELECT r.kp_id,r.batch_id,coalesce(max(r.due_at),0)
         FROM rs_retest r LEFT JOIN question q ON r.question_id=q.id
         WHERE r.course_id=?1 AND r.kp_id IN (SELECT value FROM json_each(?2))
           AND r.quote_id IS NOT NULL AND r.status IN ('reserved','started','done')
         GROUP BY r.kp_id,r.batch_id HAVING min(r.status='done')=0
           AND count(*)=sum(q.course_id=?1 AND q.deleted_at IS NULL)
         ORDER BY 1,2",
    )?;
    let mut cursor = stmt.query(params![course, serde_json::to_string(points)?])?;
    while let Some(r) = cursor.next()? {
        let when: i64 = r.get(2)?;
        let key = occurrence_key(course, "retest", &r.get::<_, String>(1)?, &when.to_string());
        due.entry(r.get(0)?).or_default().push(Due {
            key,
            when,
            material_id: None,
        });
    }

    // Use the same source precedence as the review queue. A card can have
    // an explicit file, a legacy generating task, or no topic at all.
    let mut clauses = Vec::new();
    let mut bind = Vec::new();
    super::review::apply_card_scope(
        Some(course),
        Some(&g.plan_id),
        None,
        &mut clauses,
        &mut bind,
    );
    let sql=format!("SELECT rc.id,rc.due_at,kp_raw.id,
        coalesce(fc.material_id,CASE source.scope_kind WHEN 'material' THEN source.scope_id
            WHEN 'section' THEN section.material_id ELSE kp_raw.material_id END)
        FROM review_card rc JOIN course c ON c.id=rc.course_id
        LEFT JOIN flashcard fc ON fc.id=rc.flashcard_id
        LEFT JOIN knowledge_point kp_raw ON kp_raw.id=coalesce(rc.kp_id,fc.kp_id)
        LEFT JOIN material km ON km.id=kp_raw.material_id
        LEFT JOIN task source ON source.id=fc.source_task_id
        LEFT JOIN section ON source.scope_kind='section' AND section.id=source.scope_id
        WHERE rc.deleted_at IS NULL AND (rc.flashcard_id IS NULL OR fc.deleted_at IS NULL)
          AND (kp_raw.id IS NULL OR (kp_raw.course_id=c.id AND kp_raw.deleted_at IS NULL AND km.deleted_at IS NULL))
          AND {} ORDER BY rc.id",clauses.join(" AND "));
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(bind))?;
    while let Some(r) = rows.next()? {
        let when: i64 = r.get(1)?;
        let key = occurrence_key(course, "card", &r.get::<_, String>(0)?, &when.to_string());
        let point = r
            .get::<_, Option<String>>(2)?
            .filter(|id| points.binary_search(id).is_ok());
        due.entry(point).or_default().push(Due {
            key,
            when,
            material_id: r.get(3)?,
        });
    }
    Ok(due)
}

fn candidates(db: &Connection, g: &CourseGoal, now: i64, zh: bool) -> AppResult<SprintInput> {
    let mut input = SprintInput {
        goal: g.goal.clone(),
        exam_day: g.exam_day.clone(),
        exam_minute: g.exam_minute,
        ..Default::default()
    };
    let course = &g.course_id;
    let owner = &g.plan_id;
    let explicit=db.query_row("SELECT EXISTS(SELECT 1 FROM plan_material WHERE plan_id=?1)
         FROM study_plan p JOIN course c ON c.id=?2 AND c.deleted_at IS NULL AND c.is_implicit<>2
         LEFT JOIN course base ON base.id=p.course_id
         WHERE p.id=?1 AND p.deleted_at IS NULL
           AND (base.id IS NULL OR (base.deleted_at IS NULL AND base.is_implicit<>2))
           AND (p.course_id=c.id OR EXISTS(SELECT 1 FROM plan_material pm JOIN material m ON m.id=pm.material_id
                     WHERE pm.plan_id=p.id AND m.course_id=c.id AND m.deleted_at IS NULL))",
        params![owner,course],|r|r.get::<_,bool>(0)).optional()?.ok_or_else(invalid)?;
    let mut materials = db
        .prepare(
            "SELECT id,title FROM material WHERE course_id=? AND deleted_at IS NULL
         AND (?=0 OR id IN (SELECT material_id FROM plan_material WHERE plan_id=?))",
        )?
        .query_map(params![course, explicit, owner], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    ensure(!explicit || !materials.is_empty())?;
    let all = collect_scoped_kp_ids(db, None, None, Some(owner))?;
    let mut stmt=db.prepare("SELECT k.id,k.material_id,k.title,k.section_id,k.difficulty,k.importance,
      (SELECT m.id FROM mistake m WHERE m.kp_id=k.id AND m.course_id=k.course_id AND m.deleted_at IS NULL
         AND m.status='open' ORDER BY m.created_at DESC,m.id LIMIT 1)
      FROM knowledge_point k WHERE k.course_id=? AND k.id IN (SELECT value FROM json_each(?)) ORDER BY k.id")?;
    let mut rows = stmt.query(params![course, serde_json::to_string(&all)?])?;
    let mut points = BTreeMap::new();
    let mut with_kps = BTreeSet::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let material_id: Option<String> = r.get(1)?;
        if let Some(mid) = &material_id {
            if !materials.contains_key(mid) {
                continue;
            }
            with_kps.insert(mid.clone());
        } else if explicit {
            continue;
        }
        let item = Activity {
            row: Scheduled {
                course_id: course.clone(),
                plan_ids: vec![owner.clone()],
                kp_id: Some(id.clone()),
                minutes: 20,
                ..Default::default()
            },
            section: r
                .get::<_, Option<String>>(3)?
                .or_else(|| material_id.clone())
                .unwrap_or_default(),
            title: r.get(2)?,
            difficulty: r.get(4)?,
            importance: r.get(5)?,
            focused: g.focus_kp_ids.contains(&id),
            material_id,
            ..Default::default()
        };
        points.insert(id, (item, r.get::<_, Option<String>>(6)?));
    }
    ensure(g.focus_kp_ids.iter().all(|id| points.contains_key(id)))?;
    materials.retain(|id, _| !with_kps.contains(id));
    for (mid, title) in materials {
        input.candidates.push(Activity {
            row: Scheduled {
                course_id: course.clone(),
                plan_ids: vec![owner.clone()],
                minutes: 20,
                stage: "learn".into(),
                occurrence_key: occurrence_key(course, "material", &mid, "0"),
                ..Default::default()
            },
            title: format!("{}{title}", scheduler::localized_stage_prefix("learn", zh)),
            section: mid.clone(),
            material_id: Some(mid),
            weak: true,
            unseen: true,
            ..Default::default()
        });
    }
    let ids: Vec<_> = points.keys().cloned().collect();
    let mut graph = scheduler::compute_kp_prereqs_and_depths(db, &ids)?.prereqs;
    let mut due = due_work(db, g, &ids)?;
    for single in due.remove(&None).unwrap_or_default() {
        input.candidates.push(Activity {
            row: Scheduled {
                course_id: course.clone(),
                plan_ids: vec![owner.clone()],
                minutes: 20,
                stage: "review".into(),
                occurrence_key: single.key,
                ..Default::default()
            },
            material_id: single.material_id,
            title: if zh {
                "复习闪卡"
            } else {
                "Review flashcard"
            }
            .into(),
            due: Some(local_date_from_millis(single.when).to_string()),
            due_minute: due_minute(single.when),
            ..Default::default()
        });
    }
    let stages = super::stages::list(
        db,
        &ReviewStagesReq {
            course_id: course.clone(),
            kp_ids: ids,
            material_id: None,
            plan_id: Some(owner.clone()),
        },
        now,
    )?;
    for s in stages {
        let id = s.kp_id;
        let (mut a, mistake) = valid(points.remove(&id))?;
        a.prereqs = graph.remove(&id).unwrap_or_default();
        a.prereqs.sort();
        a.unseen = s.stage == "unseen";
        a.weak = s.needs_practice || matches!(s.stage.as_str(), "unseen" | "read" | "assisted");
        a.transfer = s.stage == "independent";
        if !a.weak {
            input.mastered.insert(id.clone());
        }
        if let Some(groups) = due.remove(&Some(id.clone())) {
            a.row.stage = "review".into();
            a.title = format!(
                "{}{}",
                scheduler::localized_stage_prefix("review", zh),
                a.title
            );
            let original = a.material_id.clone();
            for Due {
                key,
                when,
                material_id,
            } in groups
            {
                a.material_id = material_id.or_else(|| original.clone());
                a.row.occurrence_key = key;
                a.due_minute = due_minute(when);
                a.due =
                    Some(local_date_from_millis(if when == 0 { now } else { when }).to_string());
                input.candidates.push(a.clone());
            }
            continue;
        }
        let (kind, activity, round) = if let Some(m) = mistake {
            a.row.minutes = 15;
            ("mistakes", m, "0".into())
        } else if matches!(s.stage.as_str(), "unseen" | "read") && !s.needs_practice {
            ("learn", id, "0".into())
        } else {
            // The point defines the practice pool, the most recent submission
            // identifies the round. A regrade must not create another round.
            ("practice", id, s.attempt_id.unwrap_or_else(|| "0".into()))
        };
        a.row.stage = kind.into();
        a.row.occurrence_key = occurrence_key(course, kind, &activity, &round);
        a.title = format!("{}{}", scheduler::localized_stage_prefix(kind, zh), a.title);
        input.candidates.push(a);
    }
    Ok(input)
}

// Only selected, active subjects can be replanned. Other subjects keep their
// existing allocations and consume at least their actual work on each day.
struct Publication {
    out: PlanState,
    old: Vec<Activity>,
    stored: BudgetMap,
    items: BTreeMap<String, Activity>,
    replaceable: BTreeMap<String, String>,
    untouched: BTreeSet<String>,
    resume_shortfall: Option<(i64, String)>,
}

fn included(d: &PlanDraft, day: &str) -> bool {
    d.days.iter().any(|a| a.day == day)
}

fn populate(
    db: &Connection,
    d: &PlanDraft,
    now: i64,
    p: &mut Publication,
    resume: Option<&Resume>,
) -> AppResult<BTreeMap<String, SprintInput>> {
    let zh = scheduler::resolve_schedule_is_zh(db, None)?;
    let old = merge(&p.old);
    let mut confirmed = BTreeSet::new();
    let mut moves = BTreeSet::new();
    let mut inputs = BTreeMap::new();
    let today = local_date_from_millis(now).to_string();
    for g in &d.courses {
        let mut input = candidates(db, g, now, zh)?;
        // Explicit budget editing may include a paused course. Its actual
        // tasks consume capacity, while fresh candidates estimate demand
        // for automatic allocation only. Never publish those suggestions.
        let mut mode = CourseMode {
            course_id: g.course_id.clone(),
            mode: "goal".into(),
            cursor: None,
        };
        if resume.is_none()
            && let Some((saved, cursor)) = db
                .query_row(
                    "SELECT mode,cursor_json FROM rs_course_policy WHERE course_id=?",
                    [&g.course_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?
        {
            mode.mode = saved;
            mode.cursor = cursor.map(|raw| serde_json::from_str(&raw)).transpose()?;
        }
        if mode.mode == "free" {
            p.out.modes.push(mode);
            input
                .candidates
                .retain(|a| !old.contains_key(&a.row.occurrence_key));
            for (key, a) in old.iter().filter(|(_, a)| a.row.course_id == g.course_id) {
                let row = &a.row;
                if let Some(m) = d.moves.iter().find(|m| &m.occurrence_key == key) {
                    ensure(
                        row.manual
                            && !row.completed
                            && row.plan_ids.contains(&g.plan_id)
                            && row.day == m.day
                            && row.start_minute == m.start_minute
                            && row.minutes == m.minutes,
                    )?;
                    moves.insert(key.clone());
                }
                input.preserved.insert(key.clone());
                input.candidates.push(a.clone());
                p.items.insert(key.clone(), a.clone());
                p.out.tasks.push(row.clone());
            }
            inputs.insert(g.course_id.clone(), input);
            continue;
        }
        // Editing a budget does not switch the learning mode. Validate the
        // existing cursor against this publication's owner and current source.
        let saved_window = if mode.mode == "classroom" {
            let window = match mode.cursor.as_ref() {
                Some(cursor) => {
                    match super::course_mode::classroom(db, &g.course_id, &g.plan_id, cursor) {
                        Err(e) if e.code == "review_scope_invalid" => None,
                        result => result?,
                    }
                }
                None => None,
            };
            if window.is_none() {
                p.out.modes.push(mode);
                p.out.conflicts.push(Conflict {
                    course_id: Some(g.course_id.clone()),
                    day: today.clone(),
                    reason: "staleCursor".into(),
                    shortfall_minutes: 0,
                    occurrence_keys: vec![],
                });
                return Ok(inputs);
            }
            window
        } else {
            None
        };
        let window = resume
            .and_then(|r| r.classroom.as_ref())
            .or(saved_window.as_ref());
        let mut fresh = std::mem::take(&mut input.candidates);
        // Keep scope and dependencies for pins outside the classroom window.
        // Only fresh automatic suggestions are filtered by progress.
        let mut keys = BTreeSet::new();
        for item in &mut fresh {
            if window.is_none_or(|window| window.include(item, zh)) {
                keys.insert(item.row.occurrence_key.clone());
            }
        }
        let topics: BTreeMap<_, _> = fresh
            .iter()
            .filter_map(|a| a.row.kp_id.as_ref().map(|id| (id, a)))
            .collect();
        let materials: BTreeSet<_> = fresh
            .iter()
            .filter_map(|a| a.material_id.as_ref())
            .collect();
        let mut kept = Vec::new();
        let mut excluded = BTreeSet::new();
        for (key, a) in old.iter().filter(|(_, a)| a.row.course_id == g.course_id) {
            let mut a = a.clone();
            let r = &mut a.row;
            let owner = r.plan_ids.contains(&g.plan_id);
            if r.legacy
                && let Some(id) = &r.task_id
                && d.confirmed_legacy_task_ids.contains(id)
            {
                ensure(owner && !r.completed && included(d, &r.day))?;
                confirmed.insert(id.clone());
                r.legacy = false;
                r.manual = true;
            }
            // An unrelated future date, including a later round of this same
            // activity, must survive a shorter preview.
            if !r.completed && !included(d, &r.day) && r.day >= today {
                excluded.insert(key.clone());
                continue;
            }
            let future_retest = serde_json::from_str::<[String; 5]>(key).is_ok_and(
                |[v, course, kind, _, release]| {
                    v == "v1"
                        && course == g.course_id
                        && kind == "retest"
                        && release.parse::<i64>().is_ok_and(|at| at > now)
                },
            );
            if resume.is_some()
                && (r.fixed() || future_retest || r.plan_ids.iter().any(|id| id != &g.plan_id))
            {
                p.untouched.insert(key.clone());
                restore_release(&mut a);
            }
            let r = &mut a.row;
            // A resume supersedes yesterday's automated advice with current
            // evidence. Ordinary publication stays within the selected dates.
            let replace_day = included(d, &r.day) || (resume.is_some() && r.day < today);
            if !r.fixed() && owner && replace_day && !p.untouched.contains(key) {
                p.replaceable.insert(key.clone(), r.day.clone());
            }
            if !r.fixed() {
                if future_retest || r.plan_ids.iter().any(|id| id != &g.plan_id) {
                    // Only an explicit move can reschedule all the sources.
                    // Dropping this task here would leave another plan's
                    // physical row uncharged on the shared calendar.
                    input.preserved.insert(key.clone());
                } else if !keys.contains(key) {
                    // An obsolete suggestion is not a new candidate.
                    continue;
                }
            }
            if !r.completed && !r.legacy && !keys.contains(key) {
                // A new activity can supersede the suggestion for this
                // point without changing the student's original pin.
                if let Some(kp) = &r.kp_id {
                    if let Some(current) = topics.get(kp) {
                        a.prereqs.clone_from(&current.prereqs);
                    } else if owner {
                        a.outside_scope = true;
                    }
                }
                if owner && let Some(mid) = &a.material_id {
                    a.outside_scope |= !materials.contains(mid);
                }
            }
            kept.push(a);
        }
        kept.extend(fresh.into_iter().filter(|a| {
            keys.contains(&a.row.occurrence_key)
                && !excluded.contains(&a.row.occurrence_key)
                && old
                    .get(&a.row.occurrence_key)
                    .is_none_or(|a| !a.row.completed)
        }));
        let mut items = merge(&kept);
        // Apply explicit moves after choosing the canonical row, otherwise
        // an existing daily task takes precedence over the student's edit.
        for m in &d.moves {
            let Some(item) = items.get_mut(&m.occurrence_key) else {
                continue;
            };
            let r = &mut item.row;
            ensure(
                !r.completed && !r.legacy && r.plan_ids.contains(&g.plan_id) && m.day <= g.exam_day,
            )?;
            moves.insert(m.occurrence_key.clone());
            r.day = m.day.clone();
            r.manual = true;
            r.minutes = m.minutes;
            r.start_minute = m.start_minute;
        }
        for item in items.values() {
            let r = &item.row;
            if r.fixed() && !r.completed && included(d, &r.day) && r.plan_ids.contains(&g.plan_id) {
                let allowed = r.day <= g.exam_day
                    && (r.day != g.exam_day
                        || r.start_minute.unwrap_or(0) + r.minutes
                            <= g.exam_minute.unwrap_or(1440));
                if !allowed && resume.is_some() {
                    p.out.conflicts.push(Conflict {
                        course_id: Some(g.course_id.clone()),
                        day: r.day.clone(),
                        reason: "manual".into(),
                        shortfall_minutes: if r.day > g.exam_day {
                            r.minutes
                        } else {
                            (r.start_minute.unwrap_or(0) + r.minutes
                                - g.exam_minute.unwrap_or(1440))
                            .min(r.minutes)
                        },
                        occurrence_keys: vec![r.occurrence_key.clone()],
                    });
                } else {
                    ensure(allowed)?;
                }
            }
        }
        // Only new or replaceable work needs a slot after the current time.
        // Existing appointments and shared rounds keep their original window.
        let start = valid(local_minute_ceiling(now))?;
        for (key, item) in &mut items {
            if !item.row.fixed() && !input.preserved.contains(key) {
                item.not_before = Some((today.clone(), start));
            }
        }
        input.candidates = items.values().cloned().collect();
        p.items.extend(items);
        inputs.insert(g.course_id.clone(), input);
        p.out.modes.push(mode);
    }
    ensure(confirmed.len() == d.confirmed_legacy_task_ids.len() && moves.len() == d.moves.len())?;
    Ok(inputs)
}

fn usage(
    day: &str,
    g: &CourseGoal,
    i: &SprintInput,
    scheduled: &BTreeSet<String>,
) -> AppResult<CourseUsage> {
    let mut u = CourseUsage {
        course_id: g.course_id.clone(),
        goal: g.goal.clone(),
        remaining_days: (date(&g.exam_day)? - date(day)?).num_days() + 1,
        ..Default::default()
    };
    let mut weak = 0usize;
    let mut total = 0usize;
    for item in &i.candidates {
        let r = &item.row;
        if r.fixed() || i.preserved.contains(&r.occurrence_key) {
            if !r.fixed() {
                u.preserved.insert(r.occurrence_key.clone());
            }
            u.rows.push(r.clone());
        } else if u.remaining_days > 0
            && !scheduled.contains(&r.occurrence_key)
            && item.due.as_ref().is_none_or(|d| d.as_str() <= day)
        {
            weak += usize::from(item.weak);
            total += 1;
            u.remaining_demand += r.minutes;
        }
    }
    u.weak_ratio = weak as f64 / total.max(1) as f64;
    if day == g.exam_day {
        let booked: i64 = u
            .rows
            .iter()
            .filter(|r| r.booked_day() == day)
            .map(|r| r.minutes)
            .sum();
        u.remaining_demand = u
            .remaining_demand
            .min((g.exam_minute.unwrap_or(1440) - booked).max(0));
    }
    Ok(u)
}

// A frozen round keeps its original release, even when the live card has
// already advanced to its next round. Legacy keys carry no such information.
pub(super) fn restore_release(item: &mut Activity) {
    if item.due.is_none()
        && let Ok([version, course, kind, _, round]) =
            serde_json::from_str::<[String; 5]>(&item.row.occurrence_key)
        && version == "v1"
        && course == item.row.course_id
        && matches!(kind.as_str(), "card" | "retest")
        && let Ok(when) = round.parse::<i64>()
        && let Some(minute) = due_minute(when)
    {
        item.due = Some(local_date_from_millis(when).to_string());
        item.due_minute = Some(minute);
    }
}

fn check_shared_windows(
    db: &Connection,
    p: &mut Publication,
    inputs: &BTreeMap<String, SprintInput>,
    old: &BTreeMap<String, Activity>,
    now: i64,
) -> AppResult<()> {
    let days: BTreeSet<_> = p.out.draft.days.iter().map(|d| &d.day).collect();
    // Each selected sprint and the frozen calendar have already merged
    // duplicate plan sources. Only the final dates belong in the joint check.
    let rows = p.out.tasks.iter().chain(
        old.values()
            .map(|a| &a.row)
            .filter(|r| !inputs.contains_key(&r.course_id)),
    );
    let mut courses = BTreeMap::<_, Vec<_>>::new();
    for r in rows.filter(|r| r.completed || days.contains(&r.day)) {
        courses.entry(&r.course_id).or_default().push(r);
    }
    if courses.len() < 2 {
        return Ok(());
    }
    let mut windows = BTreeMap::<String, Vec<_>>::new();
    for (course, rows) in courses {
        let selected = inputs.get(course);
        let mut frozen = SprintInput::default();
        let mut graph = std::collections::HashMap::new();
        if selected.is_none() {
            if let Some((day, close)) = db
                .query_row(
                    "SELECT exam_day,exam_minute FROM rs_course_policy WHERE course_id=?
                 AND exam_day IS NOT NULL",
                    [course],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
            {
                frozen.exam_day = day;
                frozen.exam_minute = close;
            }
            let ids: Vec<_> = rows
                .iter()
                .filter(|r| !r.completed)
                .filter_map(|r| r.kp_id.clone())
                .collect();
            graph = scheduler::compute_kp_prereqs_and_depths(db, &ids)?.prereqs;
            let required: BTreeSet<_> = graph.values().flatten().cloned().collect();
            if !required.is_empty() {
                let stages = super::stages::list(
                    db,
                    &ReviewStagesReq {
                        course_id: course.clone(),
                        kp_ids: required.into_iter().collect(),
                        material_id: None,
                        plan_id: None,
                    },
                    now,
                )?;
                for s in stages {
                    if !s.needs_practice
                        && !matches!(s.stage.as_str(), "unseen" | "read" | "assisted")
                    {
                        frozen.mastered.insert(s.kp_id);
                    }
                }
            }
        }
        let input = selected.unwrap_or(&frozen);
        // First availability wins. Done work can unlock on its completion
        // day. A prior planned day can unlock only inside this draft.
        let mut first = BTreeMap::new();
        for row in &rows {
            if let Some(kp) = &row.kp_id {
                let at = (row.booked_day(), !row.completed);
                let slot = first.entry(kp).or_insert(at);
                *slot = at.min(*slot);
            }
        }
        for row in rows.into_iter().filter(|r| !r.completed) {
            let mut item = if selected.is_some() {
                valid(p.items.get(&row.occurrence_key))?.clone()
            } else {
                let mut item = valid(old.get(&row.occurrence_key))?.clone();
                if let Some(id) = &row.kp_id
                    && let Some(ids) = graph.get(id)
                {
                    item.prereqs.clone_from(ids);
                }
                item
            };
            item.row = row.clone();
            restore_release(&mut item);
            item.prereqs.retain(|id| {
                !input.mastered.contains(id) && first.get(id) == Some(&(row.day.as_str(), true))
            });
            let close = if input.exam_day == row.day {
                input.exam_minute.unwrap_or(1440)
            } else {
                1440
            };
            windows
                .entry(row.day.clone())
                .or_default()
                .push((item, close));
        }
    }
    for (day, items) in windows {
        if let Some(conflict) = shared_window_conflict(&day, &items) {
            p.out.conflicts.push(conflict);
        }
    }
    Ok(())
}

fn compute(
    db: &Connection,
    d: &PlanDraft,
    now: i64,
    resume: Option<&Resume>,
) -> AppResult<Publication> {
    ensure(resume.is_some() || !d.days.is_empty())?;
    check_draft(d, now)?;
    if d.version != version(db, now)? {
        return Err(conflict());
    }
    let mut p = Publication {
        out: PlanState {
            draft: d.clone(),
            version: d.version.clone(),
            ..Default::default()
        },
        old: existing(db)?,
        stored: budgets(db, &plan_subjects(db)?)?,
        items: BTreeMap::new(),
        replaceable: BTreeMap::new(),
        untouched: BTreeSet::new(),
        resume_shortfall: None,
    };
    let mut inputs = populate(db, d, now, &mut p, resume)?;
    if p.out.conflicts.iter().any(|c| c.reason == "staleCursor") {
        p.out.digest = digest(&p.out)?;
        return Ok(p);
    }
    let old = merge(&p.old);
    let mut days: Vec<_> = d.days.iter().collect();
    days.sort_by_key(|day| &day.day);
    let mut scheduled = BTreeSet::new();
    let mut result = BTreeMap::new();
    for day in days {
        let mut frozen = BTreeMap::new();
        if let Some((_, map)) = p.stored.get(&day.day) {
            for (id, a) in map.iter().filter(|(id, _)| !inputs.contains_key(*id)) {
                frozen.insert(
                    id.clone(),
                    CourseUsage {
                        course_id: id.clone(),
                        frozen: Some(a.minutes),
                        ..Default::default()
                    },
                );
            }
        }
        for r in old
            .values()
            .map(|a| &a.row)
            .filter(|r| !inputs.contains_key(&r.course_id) && r.booked_day() == day.day)
        {
            frozen
                .entry(r.course_id.clone())
                .or_insert_with(|| CourseUsage {
                    course_id: r.course_id.clone(),
                    ..Default::default()
                })
                .rows
                .push(r.clone());
        }
        let mut usages: Vec<_> = frozen
            .into_values()
            .map(|mut u| {
                u.frozen
                    .get_or_insert_with(|| u.rows.iter().map(|r| r.minutes).sum());
                u
            })
            .collect();
        for g in &d.courses {
            usages.push(usage(&day.day, g, &inputs[&g.course_id], &scheduled)?);
        }
        let mut actual = allocate_day(day, &usages);
        p.out.conflicts.append(&mut actual.conflicts);
        for a in actual.allocations.iter_mut().filter(|a| !a.frozen) {
            let g = valid(d.courses.iter().find(|g| g.course_id == a.course_id))?;
            if resume.is_none() {
                ensure(
                    (day.day <= g.exam_day || a.minutes == a.committed_minutes)
                        && (day.day != g.exam_day || a.minutes <= g.exam_minute.unwrap_or(1440)),
                )?;
            }
            if p.out
                .modes
                .iter()
                .any(|m| m.course_id == a.course_id && m.mode == "free")
            {
                continue;
            }
            let i = valid(inputs.get_mut(&a.course_id))?;
            i.days.insert(day.day.clone(), a.minutes);
            let sprint = build_sprint(i);
            a.scheduled_minutes = 0;
            for row in sprint.tasks.iter().filter(|r| r.booked_day() == day.day) {
                a.scheduled_minutes += row.minutes;
                scheduled.insert(row.occurrence_key.clone());
            }
            result.insert(a.course_id.clone(), sprint);
        }
        p.out.day_allocations.push(actual);
    }
    for mut sprint in result.into_values() {
        p.resume_shortfall = sprint.resume_shortfall;
        p.out.conflicts.append(&mut sprint.conflicts);
        p.out.tasks.append(&mut sprint.tasks);
        p.out.omitted.append(&mut sprint.omitted);
    }
    check_shared_windows(db, &mut p, &inputs, &old, now)?;
    p.out.tasks.retain(|t| !t.plan_ids.is_empty());
    for conflict in &mut p.out.conflicts {
        conflict
            .occurrence_keys
            .retain(|key| old.get(key).is_none_or(|a| !a.row.plan_ids.is_empty()));
    }
    p.out
        .tasks
        .sort_by(|a, b| a.day.cmp(&b.day).then(a.start_minute.cmp(&b.start_minute)));
    p.out.digest = digest(&(&p.out, &p.items))?;
    Ok(p)
}

pub fn preview(db: &Connection, d: &PlanDraft, now: i64) -> AppResult<PlanState> {
    read(db, |db| Ok(compute(db, d, now, None)?.out))
}

fn save_policies(db: &Connection, p: &Publication, now: i64) -> AppResult<()> {
    let d = &p.out.draft;
    for goal in &d.courses {
        db.execute("INSERT INTO rs_course_policy(course_id,mode,owner_plan_id,goal,exam_day,version,updated_at,focus_kp_ids_json,exam_minute)
          VALUES(?1,'goal',?2,?3,?4,?5,?6,?7,?8)
          ON CONFLICT(course_id) DO UPDATE SET owner_plan_id=excluded.owner_plan_id,goal=excluded.goal,
            exam_day=excluded.exam_day,version=excluded.version,updated_at=excluded.updated_at,
            focus_kp_ids_json=excluded.focus_kp_ids_json,exam_minute=excluded.exam_minute",
            params![goal.course_id,goal.plan_id,goal.goal,goal.exam_day,Uuid::new_v4().to_string(),now,
             serde_json::to_string(&goal.focus_kp_ids)?,goal.exam_minute])?;
    }
    for day in &p.out.day_allocations {
        let mut map = p
            .stored
            .get(&day.day)
            .map(|(_, map)| map.clone())
            .unwrap_or_default();
        let requested = valid(d.days.iter().find(|d| d.day == day.day))?;
        for a in &day.allocations {
            if a.frozen && map.contains_key(&a.course_id) {
                continue;
            }
            let req = requested
                .allocations
                .iter()
                .find(|x| x.course_id == a.course_id);
            let mut plans: BTreeSet<_> = d
                .courses
                .iter()
                .filter(|g| g.course_id == a.course_id)
                .map(|g| g.plan_id.clone())
                .collect();
            let tasks = if a.frozen {
                p.old.iter().map(|i| &i.row).collect::<Vec<_>>()
            } else {
                p.out.tasks.iter().collect()
            };
            for r in tasks
                .into_iter()
                .filter(|r| r.course_id == a.course_id && r.booked_day() == day.day)
            {
                plans.extend(r.plan_ids.iter().cloned());
            }
            map.insert(
                a.course_id.clone(),
                StoredAllocation {
                    minutes: a.minutes,
                    locked_minutes: req.and_then(|x| x.locked_minutes),
                    requested_minutes: req.and_then(|x| x.requested_minutes),
                    plan_ids: plans.into_iter().collect(),
                },
            );
        }
        db.execute("INSERT INTO rs_day_budget(day,total_minutes,allocations_json,version,updated_at)
          VALUES(?,?,?,?,?) ON CONFLICT(day) DO UPDATE SET total_minutes=excluded.total_minutes,
          allocations_json=excluded.allocations_json,version=excluded.version,updated_at=excluded.updated_at",
          params![day.day,day.total_minutes,serde_json::to_string(&map)?,Uuid::new_v4().to_string(),now])?;
    }
    Ok(())
}

fn save_tasks(db: &Connection, p: &Publication, now: i64) -> AppResult<()> {
    let draft = &p.out.draft;
    let mut old = BTreeMap::new();
    let planned: BTreeSet<_> = p.out.tasks.iter().map(|r| &r.occurrence_key).collect();
    for r in p
        .old
        .iter()
        .map(|a| &a.row)
        .filter(|r| !r.plan_ids.is_empty())
    {
        let task_id = valid(r.task_id.as_ref())?;
        let plan = valid(r.plan_ids.first())?;
        old.insert((&r.occurrence_key, plan), task_id);
        if p.replaceable.get(&r.occurrence_key) == Some(&r.day)
            && !planned.contains(&r.occurrence_key)
            && draft
                .courses
                .iter()
                .any(|g| g.plan_id == *plan && g.course_id == r.course_id)
            && !r.fixed()
        {
            db.execute(
                "UPDATE plan_daily_task SET deleted_at=?1,updated_at=?1
              WHERE id=?2 AND plan_id=?3 AND course_id=?4 AND completed=0 AND deleted_at IS NULL
              AND EXISTS(SELECT 1 FROM rs_task_slot s WHERE s.task_id=?2 AND s.manual=0)",
                params![now, task_id, plan, r.course_id],
            )?;
        }
    }
    for (ord, r) in p.out.tasks.iter().enumerate() {
        let ord = ord as i64;
        if r.completed
            || r.legacy
            || p.untouched.contains(&r.occurrence_key)
            || !included(draft, &r.day)
            || p.out
                .modes
                .iter()
                .any(|m| m.course_id == r.course_id && m.mode == "free")
        {
            continue;
        }
        let goal = valid(draft.courses.iter().find(|g| g.course_id == r.course_id))?;
        if !r.plan_ids.contains(&goal.plan_id) {
            continue;
        }
        let item = valid(p.items.get(&r.occurrence_key))?;
        for plan in &r.plan_ids {
            let previous = old.get(&(&r.occurrence_key, plan)).copied();
            let id = if let Some(id) = previous {
                db.execute("UPDATE plan_daily_task SET scheduled_date=?1,ord=?2,updated_at=?3
                  WHERE id=?4 AND plan_id=?5 AND course_id=?6 AND deleted_at IS NULL AND completed=0",
                  params![r.day,ord,now,id,plan,r.course_id])?;
                id.clone()
            } else {
                ensure(plan == &goal.plan_id)?;
                let id = Uuid::new_v4().to_string();
                db.execute("INSERT INTO plan_daily_task(id,plan_id,course_id,kp_id,stage,title,scheduled_date,ord,completed,created_at,updated_at)
                  VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?9)",
                  params![id,plan,r.course_id,r.kp_id,r.stage,item.title,r.day,ord,now])?;
                id
            };
            db.execute("INSERT INTO rs_task_slot(task_id,occurrence_key,minutes,manual,start_minute,version,material_id)
               VALUES(?,?,?,?,?,?,?) ON CONFLICT(task_id) DO UPDATE SET minutes=excluded.minutes,manual=excluded.manual,
               start_minute=excluded.start_minute,version=excluded.version,material_id=coalesce(excluded.material_id,rs_task_slot.material_id)",
               params![id,r.occurrence_key,r.minutes,r.manual,r.start_minute,Uuid::new_v4().to_string(),item.material_id])?;
            if plan == &goal.plan_id {
                db.execute(
                    "INSERT INTO rs_task_link(occurrence_key,task_id,origin,source_id)
                   VALUES(?,?,'sprint',?) ON CONFLICT DO NOTHING",
                    params![r.occurrence_key, id, plan],
                )?;
            }
        }
    }
    Ok(())
}

// A draft without a usable date still goes through the same candidate
// selection, so the smallest actionable unit defines the real shortage.
fn capacity_issue(p: &Publication, g: &CourseGoal, today: &str) -> Option<Conflict> {
    let best = p
        .out
        .day_allocations
        .iter()
        .filter(|d| d.day <= g.exam_day)
        .filter_map(|d| {
            let a = d.allocations.iter().find(|a| a.course_id == g.course_id)?;
            let cap = if d.day == g.exam_day {
                a.minutes.min(g.exam_minute.unwrap_or(1440))
            } else {
                a.minutes
            };
            Some(((cap - a.scheduled_minutes).max(0), &d.day))
        })
        .max_by_key(|(free, _)| *free);
    if best.is_some()
        && p.out.tasks.iter().any(|row| {
            !row.completed
                && row.day <= g.exam_day
                && included(&p.out.draft, &row.day)
                && !p.untouched.contains(&row.occurrence_key)
        })
    {
        return None;
    }
    if let Some((minutes, day)) = &p.resume_shortfall {
        return Some(Conflict {
            course_id: Some(g.course_id.clone()),
            day: day.clone(),
            reason: "locked".into(),
            shortfall_minutes: *minutes,
            occurrence_keys: vec![],
        });
    }
    let (free, day) = best.map_or((0, today), |(n, d)| (n, d.as_str()));
    let next = p
        .items
        .values()
        .chain(p.old.iter().filter(|_| best.is_none()))
        .filter(|a| {
            a.row.course_id == g.course_id
                && !a.row.completed
                && !a.outside_scope
                && (best.is_none() || !p.untouched.contains(&a.row.occurrence_key))
                && a.due.as_ref().is_none_or(|day| day <= &g.exam_day)
        })
        .map(|a| a.row.minutes)
        .min();
    if best.is_some() && free > 0 && next.is_none_or(|minutes| minutes <= free) {
        return None;
    }
    Some(Conflict {
        course_id: Some(g.course_id.clone()),
        day: day.into(),
        shortfall_minutes: (next.unwrap_or(0) - free).max(0),
        reason: "locked".into(),
        occurrence_keys: vec![],
    })
}

// Called only under the mode transaction. Reuse the global collision
// checks without publishing a new global allocation.
pub(super) fn resume(
    db: &Connection,
    draft: &PlanDraft,
    now: i64,
    resume: &Resume,
) -> AppResult<Vec<Conflict>> {
    let p = compute(db, draft, now, Some(resume))?;
    if p.out.conflicts.is_empty() {
        if let Some(issue) = capacity_issue(
            &p,
            &draft.courses[0],
            &local_date_from_millis(now).to_string(),
        ) {
            return Ok(vec![issue]);
        }
        save_tasks(db, &p, now)?;
    }
    Ok(p.out.conflicts)
}

pub fn apply(db: &mut Connection, req: &ReviewPlanApplyReq, now: i64) -> AppResult<PlanState> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let p = compute(&tx, &req.draft, now, None)?;
    if req.digest != p.out.digest {
        return Err(conflict());
    }
    if !p.out.conflicts.is_empty() {
        return Ok(p.out);
    }
    save_policies(&tx, &p, now)?;
    save_tasks(&tx, &p, now)?;
    let scope = ReviewPlanStateReq {
        plan_ids: Vec::new(),
        course_ids: req
            .draft
            .courses
            .iter()
            .map(|g| g.course_id.clone())
            .collect(),
    };
    let saved = current(&tx, &scope, now, false)?;
    tx.commit()?;
    Ok(saved)
}

#[cfg(test)]
mod tests;
