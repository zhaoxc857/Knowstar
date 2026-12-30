use super::{Calendar, StudyCourse, StudyFilter, selected};
use crate::error::AppResult;
use crate::learning_activity::growth;
use crate::tasks::repo::{ARTIFACT_MATERIAL_VISIBLE, LEARNING_ARTIFACT};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;

type Catalog = BTreeMap<Option<String>, StudyCourse>;

pub(super) fn artifacts(
    db: &Connection,
    filter: &StudyFilter,
    range: &Calendar,
    now: i64,
) -> AppResult<i64> {
    let sql = format!(
        "SELECT count(DISTINCT a.id) FROM artifact a
        LEFT JOIN course c ON c.id=a.course_id
        LEFT JOIN material m ON m.id=a.material_id
        LEFT JOIN course mc ON mc.id=m.course_id
        LEFT JOIN study_plan sp ON sp.id=a.plan_id
        LEFT JOIN course sc ON sc.id=sp.course_id
        WHERE a.deleted_at IS NULL AND {LEARNING_ARTIFACT}
          AND a.created_at>=?1 AND a.created_at<?2 AND a.created_at<=?3
          AND c.deleted_at IS NULL AND {ARTIFACT_MATERIAL_VISIBLE}
          AND sp.deleted_at IS NULL AND sc.deleted_at IS NULL
          AND (?4 IS NULL OR ?4=CASE WHEN coalesce(c.is_implicit,mc.is_implicit,sc.is_implicit,1)=0
            THEN coalesce(c.id,mc.id,sc.id) ELSE '' END)"
    );
    Ok(db.query_row(
        &sql,
        params![range.start(), range.end(), now, filter.course_id],
        |r| r.get(0),
    )?)
}

pub(super) fn catalog(db: &Connection, filter: &StudyFilter, now: i64) -> AppResult<Catalog> {
    let mut catalog = Catalog::new();
    catalog.insert(None, StudyCourse::default());
    let mut stmt = db.prepare(
        "SELECT id,title FROM course WHERE deleted_at IS NULL AND is_implicit=0 ORDER BY id",
    )?;
    for row in stmt.query_map([], |r| {
        Ok(StudyCourse {
            course_id: r.get(0)?,
            title: r.get(1)?,
            ..Default::default()
        })
    })? {
        let course = row?;
        catalog.insert(course.course_id.clone(), course);
    }

    // Current plan completion is independent of the selected study period.
    // Daily and sprint plans can mirror the same occurrence. As in events::TASK,
    // any live, completed copy counts. Unscheduled legacy IDs have their own key.
    let mut stmt = db.prepare(
        "WITH occurrences AS (
            SELECT c.id AS course_id,max(d.completed=1) AS done
            FROM plan_daily_task d JOIN study_plan p ON p.id=d.plan_id
            JOIN course c ON c.id=coalesce(d.course_id,p.course_id)
            LEFT JOIN rs_task_slot sl ON sl.task_id=d.id
            WHERE d.deleted_at IS NULL AND p.deleted_at IS NULL
              AND c.deleted_at IS NULL AND c.is_implicit=0
            GROUP BY c.id,sl.occurrence_key,CASE WHEN sl.task_id IS NULL THEN d.id END
        )
        SELECT course_id,sum(done),count(*) FROM occurrences GROUP BY course_id",
    )?;
    for row in stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (id, done, total) = row?;
        if selected(filter, id.as_deref())
            && let Some(course) = catalog.get_mut(&id)
        {
            course.completed_tasks = done;
            course.total_tasks = total;
        }
    }
    // Growth computes course means over all assessed topics before applying
    // its topic display limit, including the standalone-material group.
    for row in growth::growth(db, filter, now)? {
        if row.kp_id.is_none()
            && let Some(course) = catalog.get_mut(&row.course_id)
        {
            course.mastery = row.mastery;
        }
    }
    Ok(catalog)
}
