//! Derive each event from committed business facts, never a render, synthetic
//! timer or model callback. These hooks run on the business writer connection.
//! A statistics error must not turn a successful save into an apparent failure.
use crate::db::now_millis;
use crate::error::AppResult;
use rusqlite::{Connection, params};
use uuid::Uuid;

#[cfg(test)]
mod tests;

/// Each query returns (entity, occurrence, course, material, UTC milliseconds).
/// The live predicate is kept separate so the indexed single-row path never
/// scans the entire history on every save. All SQL fragments are constants.
struct Fact {
    kind: &'static str,
    entity_type: &'static str,
    select: &'static str,
    single: &'static str,
}

const ATTEMPT: Fact = Fact {
    kind: "practice",
    entity_type: "question",
    select: "SELECT q.id,a.id,q.course_id,q.material_id,a.created_at
        FROM attempt a JOIN question q ON q.id=a.question_id
        WHERE a.deleted_at IS NULL AND trim(a.answer_json)<>''",
    single: "a.id=?1",
};

// A subjective answer is already a submission before it is graded. It keeps
// the very same attempt_id when graded, regraded, or replayed.
const SUBMISSION: Fact = Fact {
    kind: "practice",
    entity_type: "question",
    select: "SELECT q.id,a.attempt_id,q.course_id,q.material_id,a.submitted_at
        FROM rs_card_session a JOIN question q ON q.id=a.question_id
        WHERE a.status='submitted' AND trim(a.answer_json)<>''",
    single: "a.id=?1",
};

const RATING: Fact = Fact {
    kind: "review",
    entity_type: "review_card",
    select: "SELECT r.id,l.id,r.course_id,coalesce(f.material_id,k.material_id),l.reviewed_at
        FROM review_log l JOIN review_card r ON r.id=l.card_id
        LEFT JOIN flashcard f ON f.id=r.flashcard_id
        LEFT JOIN knowledge_point k ON k.id=coalesce(r.kp_id,f.kp_id)
        WHERE l.rating BETWEEN 1 AND 4",
    single: "l.id=?1",
};

const NOTE: Fact = Fact {
    kind: "note",
    entity_type: "note",
    select: "SELECT n.id,?2,coalesce(m.course_id,n.course_id),n.material_id,n.updated_at
        FROM learning_quick_note n LEFT JOIN material m ON m.id=n.material_id
        WHERE n.deleted_at IS NULL",
    single: "n.id=?1",
};

const TURN: Fact = Fact {
    kind: "tutor",
    entity_type: "tutor_session",
    select: "SELECT s.id,u.id,coalesce(m.course_id,
            CASE s.scope_type WHEN 'course' THEN s.scope_id WHEN 'plan' THEN p.course_id
              WHEN 'kp' THEN k.course_id WHEN 'mistake' THEN e.course_id
              WHEN 'artifact' THEN a.course_id END),m.id,?3
        FROM tutor_session s
        JOIN tutor_message u ON u.session_id=s.id AND u.role='user' AND u.visibility='visible'
        JOIN tutor_message v ON v.session_id=s.id AND v.role='assistant' AND v.visibility='visible'
        LEFT JOIN study_plan p ON s.scope_type='plan' AND p.id=s.scope_id
        LEFT JOIN knowledge_point k ON s.scope_type='kp' AND k.id=s.scope_id
        LEFT JOIN mistake e ON s.scope_type='mistake' AND e.id=s.scope_id
        LEFT JOIN artifact a ON a.id=coalesce(s.artifact_id,CASE WHEN s.scope_type='artifact' THEN s.scope_id END)
        LEFT JOIN material m ON m.id=coalesce(?6,s.material_id,CASE WHEN s.scope_type='material' THEN s.scope_id END,
                                               k.material_id,a.material_id)
        WHERE s.scope_type IN ('global','course','material','plan','kp','mistake','artifact')
          AND coalesce(a.stage,'')<>'research' AND coalesce(a.skill_id,'') NOT LIKE 'ks.research.%'
          AND u.finish_reason IS NULL AND v.finish_reason IS NULL
          AND trim(u.content)<>'' AND trim(v.content)<>''",
    single: "u.id=?1 AND v.id=?2",
};

// Daily and sprint plans can mirror a single logical task. Keep one stable
// representative. A user can complete, undo and complete again in one
// clock tick. Only a real state change calls this hook, never a replay.
const TASK: Fact = Fact {
    kind: "task",
    entity_type: "plan_daily_task",
    select: "SELECT t.id,t.updated_at || ':' || CASE WHEN ?7 THEN 0 ELSE (
            SELECT count(*) FROM study_event old WHERE old.kind='task' AND old.entity_id=t.id
            AND old.happened_at=t.updated_at AND old.deleted_at IS NOT NULL) END,
        coalesce(t.course_id,p.course_id),sl.material_id,t.updated_at
        FROM plan_daily_task t JOIN study_plan p ON p.id=t.plan_id
        LEFT JOIN rs_task_slot sl ON sl.task_id=t.id
        WHERE t.completed=1 AND t.deleted_at IS NULL AND p.deleted_at IS NULL
          AND (sl.task_id IS NULL OR t.id=(
            SELECT min(d.id) FROM rs_task_slot x JOIN plan_daily_task d ON d.id=x.task_id
            JOIN study_plan dp ON dp.id=d.plan_id
            WHERE x.occurrence_key=sl.occurrence_key AND d.completed=1 AND d.deleted_at IS NULL AND dp.deleted_at IS NULL))",
    single: "t.updated_at=?3 AND (t.id=?1 OR sl.occurrence_key=(SELECT occurrence_key FROM rs_task_slot WHERE task_id=?1))",
};

fn insert(
    db: &Connection,
    fact: &Fact,
    key: Option<&str>,
    extra: Option<&str>,
    turn_material: Option<&str>,
    now: i64,
) -> rusqlite::Result<usize> {
    let history = key.is_none();
    let predicate = if !history {
        fact.single
    } else if fact.kind == "task" {
        // Legacy updated_at alone could mean a move or a schedule edit.
        "sl.completed_day_estimated=0 AND sl.completed_day=date(t.updated_at/1000,'unixepoch','localtime')
            AND t.updated_at>t.created_at"
    } else {
        "1"
    };
    let sql = format!("WITH facts(entity,occurrence,course,material,at) AS ({} AND {predicate})
        INSERT INTO study_event(id,kind,entity_type,entity_id,occurrence_id,course_id,course_title,
                                material_id,happened_at,source)
        SELECT lower(hex(randomblob(16))),?4,?5,f.entity,f.occurrence,
            CASE WHEN c.is_implicit=0 THEN c.id END,
            CASE WHEN c.is_implicit=0 THEN c.title END,
            f.material,f.at,CASE WHEN ?7 THEN 'historical_import' ELSE 'human_activity' END
        FROM facts f JOIN study_settings s ON s.id=1 LEFT JOIN course c ON c.id=f.course
        WHERE (f.course IS NULL OR c.is_implicit IN (0,1))
            AND trim(f.entity)<>'' AND trim(f.occurrence)<>''
            AND typeof(f.at)='integer' AND f.at BETWEEN 946684800000 AND ?3
            AND ((?7=0 AND s.enabled=1 AND f.at>=s.started_at)
                 OR (?7=1 AND f.at<s.started_at AND NOT EXISTS(
                   SELECT 1 FROM study_exclusion x WHERE x.start_ms<=f.at AND f.at<x.end_ms
                   AND (x.course_id IS NULL OR x.course_id=CASE WHEN c.is_implicit=0 THEN c.id ELSE '' END))))
        ON CONFLICT(kind,entity_id,occurrence_id) DO NOTHING",fact.select);
    db.execute(
        &sql,
        params![
            key,
            extra,
            now,
            fact.kind,
            fact.entity_type,
            turn_material,
            history
        ],
    )
}

fn record(result: rusqlite::Result<usize>) {
    if let Err(error) = result {
        log::warn!(
            "Study statistics incomplete: SQLite {:?}",
            error.sqlite_error_code()
        );
    }
}

pub(crate) fn attempt(db: &Connection, id: &str) {
    record(insert(db, &ATTEMPT, Some(id), None, None, now_millis()));
}
pub(crate) fn submission(db: &Connection, id: &str) {
    record(insert(db, &SUBMISSION, Some(id), None, None, now_millis()));
}
pub(crate) fn rating(db: &Connection, id: &str) {
    record(insert(db, &RATING, Some(id), None, None, now_millis()));
}
pub(crate) fn tutor(db: &Connection, user_id: &str, answer_id: &str, material: Option<&str>) {
    record(insert(
        db,
        &TURN,
        Some(user_id),
        Some(answer_id),
        material,
        now_millis(),
    ));
}
pub(crate) fn note(db: &Connection, id: &str, edit: &str) {
    if let Ok(edit) = Uuid::parse_str(edit) {
        record(insert(
            db,
            &NOTE,
            Some(id),
            Some(&edit.to_string()),
            None,
            now_millis(),
        ));
    }
}
pub(crate) fn task(db: &Connection, id: &str, completed: bool, now: i64) {
    if completed {
        record(insert(db, &TASK, Some(id), None, None, now));
    } else {
        // Undo also corrects previously collected facts while capture is off.
        record(db.execute(
            "UPDATE study_event SET deleted_at=?2,revision=revision+1
            WHERE kind='task' AND deleted_at IS NULL AND (entity_id=?1 OR entity_id IN (
                SELECT task_id FROM rs_task_slot WHERE occurrence_key=(
                    SELECT occurrence_key FROM rs_task_slot WHERE task_id=?1)))",
            params![id, now],
        ));
    }
}

/// Old notes have no reliable editor identity, and the timestamp on a tutor
/// placeholder denotes the request, not successful completion. Do not guess.
pub(crate) fn import_history(db: &Connection) -> AppResult<i64> {
    let now = now_millis();
    let mut count = 0;
    for fact in [&ATTEMPT, &SUBMISSION, &RATING, &TASK] {
        count += insert(db, fact, None, None, None, now)?;
    }
    Ok(count as i64)
}
