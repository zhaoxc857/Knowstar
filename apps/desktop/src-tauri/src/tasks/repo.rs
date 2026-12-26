use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::Value as SqlValue};

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::learning::mastery::MATERIAL_KP_IDS_SQL;
use crate::tasks::types::{
    ArtifactDetail, ArtifactSummary, KnowledgePointView, ResolvedChunk, TaskDetailView, TaskStatus,
    TaskStepStatus, TaskStepView, TaskView,
};

#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub view: TaskView,
    pub params_json: String,
}

#[derive(Debug, Clone)]
pub struct TaskStepRecord {
    pub view: TaskStepView,
    pub input_json: String,
    pub output_json: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewTaskStep {
    pub id: String,
    pub step_key: String,
    pub ord: i64,
    pub title: String,
    pub step_kind: String,
    pub input_json: String,
}

fn map_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(TaskView, String)> {
    let status_raw: String = row.get(6)?;
    let status = TaskStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e.message)),
        )
    })?;
    let params_json: String = row.get(7)?;
    let view = TaskView {
        id: row.get(0)?,
        kind: row.get(1)?,
        skill_id: row.get(2)?,
        scope_kind: row.get(3)?,
        scope_id: row.get(4)?,
        title: row.get(5)?,
        status,
        total_steps: row.get(8)?,
        completed_steps: row.get(9)?,
        progress_pct: row.get(10)?,
        actual_prompt_tokens: row.get::<_, i64>(11)?.max(0) as u64,
        actual_completion_tokens: row.get::<_, i64>(12)?.max(0) as u64,
        actual_cost_cny: row.get(13)?,
        error_code: row.get(14)?,
        error_message: row.get(15)?,
        artifact_id: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    };
    Ok((view, params_json))
}

fn map_task_step_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskStepRecord> {
    let status_raw: String = row.get(6)?;
    let status = TaskStepStatus::from_db(&status_raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e.message)),
        )
    })?;
    Ok(TaskStepRecord {
        view: TaskStepView {
            id: row.get(0)?,
            task_id: row.get(1)?,
            step_key: row.get(2)?,
            ord: row.get(3)?,
            title: row.get(4)?,
            step_kind: row.get(5)?,
            status,
            prompt_tokens: row.get::<_, i64>(9)?.max(0) as u64,
            completion_tokens: row.get::<_, i64>(10)?.max(0) as u64,
            attempts: row.get(11)?,
            error_code: row.get(12)?,
            error_message: row.get(13)?,
            checkpoint_payload_json: row.get(16)?,
            checkpoint_decision_json: row.get(17)?,
            created_at: row.get(14)?,
            updated_at: row.get(15)?,
        },
        input_json: row.get(7)?,
        output_json: row.get(8)?,
    })
}

pub fn recover_interrupted_tasks(conn: &Connection) -> AppResult<usize> {
    let now = now_millis();
    let msg = "Task interrupted by application shutdown";
    let updated_tasks = conn.execute(
        "UPDATE task
         SET status = 'paused',
             error_code = 'task_interrupted',
             error_message = COALESCE(error_message, ?1),
             current_step_id = NULL,
             updated_at = ?2
         WHERE deleted_at IS NULL AND status IN ('queued', 'running')",
        params![msg, now],
    )?;
    conn.execute(
        "UPDATE task_step
         SET status = 'pending', updated_at = ?1
         WHERE status = 'running'",
        [now],
    )?;
    Ok(updated_tasks)
}

#[allow(clippy::too_many_arguments)]
pub fn create_task_with_steps(
    conn: &mut Connection,
    task_id: &str,
    kind: &str,
    skill_id: Option<&str>,
    scope_kind: &str,
    scope_id: &str,
    title: &str,
    params_json: &str,
    estimated_prompt_tokens: i64,
    estimated_completion_tokens: i64,
    estimated_cost_cny: f64,
    steps: &[NewTaskStep],
) -> AppResult<TaskView> {
    let now = now_millis();
    let total_steps = steps.len() as i64;
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO task (
            id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
            total_steps, completed_steps, current_step_id, progress_pct,
            estimated_prompt_tokens, estimated_completion_tokens, estimated_cost_cny,
            actual_prompt_tokens, actual_completion_tokens, actual_cost_cny,
            started_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'running', ?7, ?8, 0, NULL, 0.0, ?9, ?10, ?11, 0, 0, 0.0, ?12, ?12, ?12)",
        params![
            task_id,
            kind,
            skill_id,
            scope_kind,
            scope_id,
            title,
            params_json,
            total_steps,
            estimated_prompt_tokens,
            estimated_completion_tokens,
            estimated_cost_cny,
            now
        ],
    )?;

    for s in steps {
        tx.execute(
            "INSERT INTO task_step (
                id, task_id, step_key, ord, title, step_kind, status,
                input_json, output_json, prompt_tokens, completion_tokens, attempts,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, NULL, 0, 0, 0, ?8, ?8)",
            params![
                s.id,
                task_id,
                s.step_key,
                s.ord,
                s.title,
                s.step_kind,
                s.input_json,
                now
            ],
        )?;
    }

    tx.commit()?;
    get_task_view(conn, task_id)
}

pub fn get_task_record(conn: &Connection, task_id: &str) -> AppResult<TaskRecord> {
    let row = conn
        .query_row(
            "SELECT id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
                    total_steps, completed_steps, progress_pct,
                    actual_prompt_tokens, actual_completion_tokens, actual_cost_cny,
                    error_code, error_message, artifact_id, created_at, updated_at
             FROM task
             WHERE id = ?1 AND deleted_at IS NULL",
            [task_id],
            map_task_row,
        )
        .optional()?;
    let (view, params_json) = row.ok_or_else(|| AppError::task_not_found(task_id))?;
    Ok(TaskRecord { view, params_json })
}

pub fn get_task_view(conn: &Connection, task_id: &str) -> AppResult<TaskView> {
    Ok(get_task_record(conn, task_id)?.view)
}

pub fn get_task_step_records(conn: &Connection, task_id: &str) -> AppResult<Vec<TaskStepRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, task_id, step_key, ord, title, step_kind, status,
                input_json, output_json, prompt_tokens, completion_tokens, attempts,
                error_code, error_message, created_at, updated_at,
                checkpoint_payload_json, checkpoint_decision_json
         FROM task_step
         WHERE task_id = ?1
         ORDER BY ord ASC",
    )?;
    let rows = stmt.query_map([task_id], map_task_step_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn task_list(
    conn: &Connection,
    scope_kind: Option<&str>,
    scope_id: Option<&str>,
) -> AppResult<Vec<TaskView>> {
    let mut sql = String::from(
        "SELECT id, kind, skill_id, scope_kind, scope_id, title, status, params_json,
                total_steps, completed_steps, progress_pct,
                actual_prompt_tokens, actual_completion_tokens, actual_cost_cny,
                error_code, error_message, artifact_id, created_at, updated_at
         FROM task
         WHERE deleted_at IS NULL",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(sk) = scope_kind.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND scope_kind = ?");
        bind.push(SqlValue::Text(sk.to_string()));
    }
    if let Some(sid) = scope_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND scope_id = ?");
        bind.push(SqlValue::Text(sid.to_string()));
    }
    sql.push_str(" ORDER BY created_at DESC, id DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_task_row)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?.0);
    }
    Ok(out)
}

pub fn task_get(conn: &Connection, task_id: &str) -> AppResult<TaskDetailView> {
    let task = get_task_view(conn, task_id)?;
    let steps = get_task_step_records(conn, task_id)?
        .into_iter()
        .map(|s| s.view)
        .collect();
    Ok(TaskDetailView { task, steps })
}

pub fn claim_task_for_resume(conn: &Connection, task_id: &str) -> AppResult<TaskView> {
    let current = get_task_view(conn, task_id)?;
    if !matches!(current.status, TaskStatus::Paused | TaskStatus::Queued) {
        return Err(AppError::task_invalid_state(format!(
            "Cannot resume task in status '{}'",
            current.status.as_str()
        )));
    }
    let now = now_millis();
    let changed = conn.execute(
        "UPDATE task
         SET status = 'running',
             error_code = NULL,
             error_message = NULL,
             finished_at = NULL,
             started_at = COALESCE(started_at, ?2),
             updated_at = ?2
         WHERE id = ?1 AND deleted_at IS NULL AND status IN ('paused', 'queued')",
        params![task_id, now],
    )?;
    if changed == 0 {
        return Err(AppError::task_invalid_state(
            "Task state changed concurrently before resume",
        ));
    }
    conn.execute(
        "UPDATE task_step SET status = 'pending', updated_at = ?2 WHERE task_id = ?1 AND status = 'paused'",
        params![task_id, now],
    )?;
    get_task_view(conn, task_id)
}

pub fn reset_failed_steps_and_claim(conn: &mut Connection, task_id: &str) -> AppResult<TaskView> {
    let current = get_task_view(conn, task_id)?;
    if !matches!(current.status, TaskStatus::Failed | TaskStatus::Paused) {
        return Err(AppError::task_invalid_state(format!(
            "Cannot retry failed steps in status '{}'",
            current.status.as_str()
        )));
    }
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_step
         SET status = 'pending', error_code = NULL, error_message = NULL, updated_at = ?2
         WHERE task_id = ?1 AND status IN ('failed', 'paused')",
        params![task_id, now],
    )?;
    let (completed_cnt, total_cnt): (i64, i64) = tx.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN status IN ('completed', 'skipped') THEN 1 ELSE 0 END), 0),
            COUNT(*)
         FROM task_step WHERE task_id = ?1",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let pct = if total_cnt > 0 {
        (completed_cnt as f64 / total_cnt as f64) * 100.0
    } else {
        0.0
    };
    let changed = tx.execute(
        "UPDATE task
         SET status = 'running',
             completed_steps = ?2,
             progress_pct = ?3,
             error_code = NULL,
             error_message = NULL,
             finished_at = NULL,
             updated_at = ?4
         WHERE id = ?1 AND deleted_at IS NULL AND status IN ('failed', 'paused')",
        params![task_id, completed_cnt, pct, now],
    )?;
    if changed == 0 {
        return Err(AppError::task_invalid_state(
            "Task state changed concurrently before retry",
        ));
    }
    tx.commit()?;
    get_task_view(conn, task_id)
}

pub fn mark_task_cancelled_with_flag(
    conn: &mut Connection,
    task_id: &str,
) -> AppResult<(TaskView, bool)> {
    let current = get_task_view(conn, task_id)?;
    if current.status == TaskStatus::Completed {
        return Ok((current, false));
    }
    let now = now_millis();
    let tx = conn.transaction()?;
    let mut transitioned = false;
    if current.status != TaskStatus::Cancelled {
        let changed = tx.execute(
            "UPDATE task
             SET status = 'cancelled',
                 error_code = 'cancelled',
                 error_message = 'Cancelled by user',
                 current_step_id = NULL,
                 finished_at = ?2,
                 updated_at = ?2
             WHERE id = ?1 AND deleted_at IS NULL AND status IN ('queued', 'running', 'paused', 'awaiting_approval', 'failed')",
            params![task_id, now],
        )?;
        transitioned = changed > 0;
    }
    tx.execute(
        "UPDATE task_step
         SET status = 'paused', updated_at = ?2
         WHERE task_id = ?1 AND status = 'running'",
        params![task_id, now],
    )?;
    tx.commit()?;
    Ok((get_task_view(conn, task_id)?, transitioned))
}

pub fn mark_task_cancelled(conn: &mut Connection, task_id: &str) -> AppResult<TaskView> {
    Ok(mark_task_cancelled_with_flag(conn, task_id)?.0)
}

pub fn checkpoint_step_running(conn: &Connection, task_id: &str, step_id: &str) -> AppResult<()> {
    let now = now_millis();
    conn.execute(
        "UPDATE task_step
         SET status = 'running',
             attempts = attempts + 1,
             error_code = NULL,
             error_message = NULL,
             started_at = COALESCE(started_at, ?2),
             updated_at = ?2
         WHERE id = ?1",
        params![step_id, now],
    )?;
    conn.execute(
        "UPDATE task SET current_step_id = ?2, updated_at = ?3 WHERE id = ?1 AND status = 'running'",
        params![task_id, step_id, now],
    )?;
    Ok(())
}

fn recompute_task_progress(tx: &rusqlite::Transaction<'_>, task_id: &str, now: i64) -> AppResult<(i64, i64)> {
    let (done_cnt, total_cnt, pt_sum, ct_sum): (i64, i64, i64, i64) = tx.query_row(
        "SELECT
            COALESCE(SUM(CASE WHEN status IN ('completed', 'skipped') THEN 1 ELSE 0 END), 0),
            COUNT(*),
            COALESCE(SUM(prompt_tokens), 0),
            COALESCE(SUM(completion_tokens), 0)
         FROM task_step WHERE task_id = ?1",
        [task_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let pct = if total_cnt > 0 {
        (done_cnt as f64 / total_cnt as f64) * 100.0
    } else {
        0.0
    };
    tx.execute(
        "UPDATE task
         SET total_steps = ?2,
             completed_steps = ?3,
             progress_pct = ?4,
             actual_prompt_tokens = ?5,
             actual_completion_tokens = ?6,
             updated_at = ?7
         WHERE id = ?1",
        params![task_id, total_cnt, done_cnt, pct, pt_sum, ct_sum, now],
    )?;
    Ok((done_cnt, total_cnt))
}

#[allow(clippy::too_many_arguments)]
pub fn checkpoint_step_completed(
    conn: &mut Connection,
    task_id: &str,
    step_id: &str,
    output_json: &str,
    prompt_tokens: u64,
    completion_tokens: u64,
    cost_cny_delta: f64,
) -> AppResult<(i64, i64)> {
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_step
         SET status = 'completed',
             output_json = ?2,
             prompt_tokens = prompt_tokens + ?3,
             completion_tokens = completion_tokens + ?4,
             error_code = NULL,
             error_message = NULL,
             finished_at = ?5,
             updated_at = ?5
         WHERE id = ?1",
        params![
            step_id,
            output_json,
            prompt_tokens as i64,
            completion_tokens as i64,
            now
        ],
    )?;
    if cost_cny_delta > 0.0 {
        tx.execute(
            "UPDATE task SET actual_cost_cny = actual_cost_cny + ?2 WHERE id = ?1",
            params![task_id, cost_cny_delta],
        )?;
    }
    let progress = recompute_task_progress(&tx, task_id, now)?;
    tx.commit()?;
    Ok(progress)
}

pub fn checkpoint_step_skipped(
    conn: &mut Connection,
    task_id: &str,
    step_id: &str,
) -> AppResult<(i64, i64)> {
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_step
         SET status = 'skipped',
             finished_at = ?2,
             updated_at = ?2
         WHERE id = ?1",
        params![step_id, now],
    )?;
    let progress = recompute_task_progress(&tx, task_id, now)?;
    tx.commit()?;
    Ok(progress)
}

pub fn checkpoint_step_failed(
    conn: &mut Connection,
    task_id: &str,
    step_id: &str,
    error_code: &str,
    error_message: &str,
) -> AppResult<()> {
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_step
         SET status = 'failed',
             error_code = ?2,
             error_message = ?3,
             finished_at = ?4,
             updated_at = ?4
         WHERE id = ?1",
        params![step_id, error_code, error_message, now],
    )?;
    let _ = recompute_task_progress(&tx, task_id, now)?;
    tx.commit()?;
    Ok(())
}

pub fn checkpoint_step_awaiting_approval(
    conn: &mut Connection,
    task_id: &str,
    step_id: &str,
    payload_json: &str,
) -> AppResult<TaskView> {
    let now = now_millis();
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_step
         SET status = 'paused',
             checkpoint_payload_json = ?2,
             attempts = attempts + 1,
             error_code = NULL,
             error_message = NULL,
             started_at = COALESCE(started_at, ?3),
             updated_at = ?3
         WHERE id = ?1",
        params![step_id, payload_json, now],
    )?;
    let changed = tx.execute(
        "UPDATE task
         SET status = 'awaiting_approval',
             current_step_id = ?2,
             error_code = NULL,
             error_message = NULL,
             updated_at = ?3
         WHERE id = ?1 AND deleted_at IS NULL AND status = 'running'",
        params![task_id, step_id, now],
    )?;
    if changed == 0 {
        return Err(AppError::task_invalid_state(format!(
            "Cannot pause task '{task_id}' for checkpoint approval (not running)"
        )));
    }
    let _ = recompute_task_progress(&tx, task_id, now)?;
    tx.commit()?;
    get_task_view(conn, task_id)
}

pub fn approve_checkpoint_and_claim(
    conn: &mut Connection,
    task_id: &str,
    decision_json: &str,
) -> AppResult<(TaskView, TaskStepRecord, i64, i64)> {
    serde_json::from_str::<serde_json::Value>(decision_json).map_err(|e| {
        AppError::json_invalid(format!("Invalid checkpoint decision JSON: {e}"))
    })?;

    let current = get_task_view(conn, task_id)?;
    if current.status != TaskStatus::AwaitingApproval {
        return Err(AppError::task_invalid_state(format!(
            "Cannot approve checkpoint for task in status '{}'",
            current.status.as_str()
        )));
    }

    let current_step_id: Option<String> = conn
        .query_row(
            "SELECT current_step_id FROM task WHERE id = ?1 AND deleted_at IS NULL",
            [task_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();

    let steps = get_task_step_records(conn, task_id)?;
    let target_step = current_step_id
        .as_deref()
        .and_then(|cid| {
            steps
                .iter()
                .find(|s| s.view.id == cid && s.view.status == TaskStepStatus::Paused)
        })
        .or_else(|| {
            steps.iter().find(|s| {
                s.view.step_kind == "checkpoint" && s.view.status == TaskStepStatus::Paused
            })
        })
        .cloned()
        .ok_or_else(|| {
            AppError::task_invalid_state(format!(
                "No checkpoint step awaiting approval for task '{task_id}'"
            ))
        })?;

    let now = now_millis();
    let tx = conn.transaction()?;
    let step_changed = tx.execute(
        "UPDATE task_step
         SET status = 'completed',
             checkpoint_decision_json = ?2,
             output_json = ?2,
             error_code = NULL,
             error_message = NULL,
             finished_at = ?3,
             updated_at = ?3
         WHERE id = ?1 AND status = 'paused'",
        params![&target_step.view.id, decision_json, now],
    )?;
    if step_changed == 0 {
        return Err(AppError::task_invalid_state(
            "Checkpoint step state changed concurrently before approval",
        ));
    }

    let task_changed = tx.execute(
        "UPDATE task
         SET status = 'running',
             current_step_id = NULL,
             error_code = NULL,
             error_message = NULL,
             finished_at = NULL,
             updated_at = ?2
         WHERE id = ?1 AND deleted_at IS NULL AND status = 'awaiting_approval'",
        params![task_id, now],
    )?;
    if task_changed == 0 {
        return Err(AppError::task_invalid_state(
            "Task state changed concurrently before checkpoint approval",
        ));
    }

    let (done_cnt, total_cnt) = recompute_task_progress(&tx, task_id, now)?;
    tx.commit()?;

    let updated_view = get_task_view(conn, task_id)?;
    let updated_step = get_task_step_records(conn, task_id)?
        .into_iter()
        .find(|s| s.view.id == target_step.view.id)
        .unwrap_or(target_step);

    Ok((updated_view, updated_step, done_cnt, total_cnt))
}

pub fn finalize_task_completed(
    conn: &Connection,
    task_id: &str,
    artifact_id: Option<&str>,
) -> AppResult<TaskView> {
    let now = now_millis();
    conn.execute(
        "UPDATE task
         SET status = 'completed',
             progress_pct = 100.0,
             current_step_id = NULL,
             artifact_id = COALESCE(?2, artifact_id),
             error_code = NULL,
             error_message = NULL,
             finished_at = ?3,
             updated_at = ?3
         WHERE id = ?1 AND status != 'cancelled'",
        params![task_id, artifact_id, now],
    )?;
    get_task_view(conn, task_id)
}

pub fn finalize_task_failed(
    conn: &Connection,
    task_id: &str,
    error_code: &str,
    error_message: &str,
) -> AppResult<TaskView> {
    let now = now_millis();
    conn.execute(
        "UPDATE task
         SET status = 'failed',
             current_step_id = NULL,
             error_code = ?2,
             error_message = ?3,
             finished_at = ?4,
             updated_at = ?4
         WHERE id = ?1 AND status != 'cancelled'",
        params![task_id, error_code, error_message, now],
    )?;
    get_task_view(conn, task_id)
}

pub fn knowledge_points_list(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
) -> AppResult<Vec<KnowledgePointView>> {
    let mut sql = String::from(
        "SELECT kp.id, kp.course_id, kp.material_id, kp.section_id, kp.title, kp.summary,
                kp.difficulty, kp.importance, kp.tags_json, kp.created_at, kp.updated_at
         FROM knowledge_point kp
         JOIN course c ON c.id = kp.course_id
         LEFT JOIN material km ON km.id = kp.material_id
         WHERE kp.deleted_at IS NULL
           AND c.deleted_at IS NULL
           AND (kp.material_id IS NULL OR km.deleted_at IS NULL)",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND kp.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    let file = material_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(mid) = file {
        sql.push_str(&format!(" AND kp.id IN ({MATERIAL_KP_IDS_SQL})"));
        bind.push(SqlValue::Text(mid.to_string()));
    }
    sql.push_str(" ORDER BY kp.created_at ASC, kp.id ASC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, i32>(6)?,
            r.get::<_, i32>(7)?,
            r.get::<_, String>(8)?,
            r.get::<_, i64>(9)?,
            r.get::<_, i64>(10)?,
        ))
    })?;

    let mut kps = Vec::new();
    let mut chunk_stmt = conn.prepare(
        "SELECT kpc.chunk_id
         FROM knowledge_point_chunk kpc
         JOIN chunk ch ON ch.id = kpc.chunk_id
         JOIN material chm ON chm.id = ch.material_id
         WHERE kpc.kp_id = ?1
           AND chm.deleted_at IS NULL
           AND (?2 IS NULL OR ch.material_id = ?2)
         ORDER BY kpc.relevance DESC, kpc.chunk_id ASC",
    )?;
    let mut prereq_stmt = conn.prepare(
        "SELECT kpp.prereq_kp_id
         FROM knowledge_point_prereq kpp
         JOIN knowledge_point pre ON pre.id = kpp.prereq_kp_id
         JOIN course prec ON prec.id = pre.course_id
         LEFT JOIN material prem ON prem.id = pre.material_id
         WHERE kpp.kp_id = ?1
           AND pre.deleted_at IS NULL
           AND prec.deleted_at IS NULL
           AND (pre.material_id IS NULL OR prem.deleted_at IS NULL)
         ORDER BY kpp.strength DESC, kpp.prereq_kp_id ASC",
    )?;

    for row in rows {
        let (id, course_id, material_id, section_id, title, summary, difficulty, importance, tags_json, created_at, updated_at) = row?;
        let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();

        let chunk_ids: Vec<String> = chunk_stmt
            .query_map(params![&id, file], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let prereq_ids: Vec<String> = prereq_stmt
            .query_map([&id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;

        kps.push(KnowledgePointView {
            id,
            course_id,
            material_id,
            section_id,
            title,
            summary,
            difficulty,
            importance,
            tags,
            chunk_ids,
            prereq_ids,
            created_at,
            updated_at,
        });
    }

    if file.is_some() {
        let visible: HashSet<_> = kps.iter().map(|kp| kp.id.clone()).collect();
        for kp in &mut kps {
            kp.prereq_ids.retain(|id| visible.contains(id));
        }
    }
    Ok(kps)
}

fn map_artifact_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactSummary> {
    Ok(ArtifactSummary {
        id: row.get(0)?,
        course_id: row.get(1)?,
        material_id: row.get(2)?,
        plan_id: row.get(3)?,
        task_id: row.get(4)?,
        skill_id: row.get(5)?,
        stage: row.get(6)?,
        output_type: row.get(7)?,
        title: row.get(8)?,
        out_lang: row.get(9)?,
        detail_tier: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
    })
}

pub fn artifacts_list(
    conn: &Connection,
    course_id: Option<&str>,
    material_id: Option<&str>,
    plan_id: Option<&str>,
    stage: Option<&str>,
) -> AppResult<Vec<ArtifactSummary>> {
    let mut sql = String::from(
        "SELECT a.id, a.course_id, a.material_id, a.plan_id, a.task_id, a.skill_id, a.stage, a.output_type,
                a.title, a.out_lang, a.detail_tier, a.created_at, a.updated_at
         FROM artifact a
         LEFT JOIN course c ON c.id = a.course_id
         LEFT JOIN material m ON m.id = a.material_id
         LEFT JOIN course mc ON mc.id = m.course_id
         LEFT JOIN study_plan sp ON sp.id = a.plan_id
         LEFT JOIN course sc ON sc.id = sp.course_id
         WHERE a.deleted_at IS NULL
           AND (a.course_id IS NULL OR c.deleted_at IS NULL)
           AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
           AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(cid) = course_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND a.course_id = ?");
        bind.push(SqlValue::Text(cid.to_string()));
    }
    if let Some(mid) = material_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND a.material_id = ?");
        bind.push(SqlValue::Text(mid.to_string()));
    }
    if let Some(pid) = plan_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND a.plan_id = ?");
        bind.push(SqlValue::Text(pid.to_string()));
    }
    if let Some(st) = stage.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND a.stage = ?");
        bind.push(SqlValue::Text(st.to_string()));
    }
    sql.push_str(" ORDER BY a.created_at DESC, a.id DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_artifact_summary)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn research_artifacts_list(
    conn: &Connection,
    project_id: Option<&str>,
    paper_id: Option<&str>,
) -> AppResult<Vec<ArtifactSummary>> {
    let mut sql = String::from(
        "SELECT a.id, a.course_id, a.material_id, a.plan_id, a.task_id, a.skill_id, a.stage, a.output_type,
                a.title, a.out_lang, a.detail_tier, a.created_at, a.updated_at
         FROM artifact a
         LEFT JOIN task t ON t.id = a.task_id
         LEFT JOIN material m ON m.id = a.material_id
         LEFT JOIN course mc ON mc.id = m.course_id
         WHERE a.deleted_at IS NULL
           AND a.stage = 'research'
           AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))",
    );
    let mut bind: Vec<SqlValue> = Vec::new();
    if let Some(proj) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(
            " AND (
                 (t.scope_kind = 'research_project' AND t.scope_id = ?)
                 OR (CASE WHEN json_valid(a.metadata_json) THEN json_extract(a.metadata_json, '$.researchProjectId') END) = ?
                 OR (CASE WHEN json_valid(a.metadata_json) THEN json_extract(a.metadata_json, '$.projectId') END) = ?
                 OR (
                     (t.scope_kind IS NULL OR t.scope_kind != 'research_project')
                     AND NULLIF(TRIM(COALESCE(
                         CASE WHEN json_valid(a.metadata_json) THEN COALESCE(
                             json_extract(a.metadata_json, '$.researchProjectId'),
                             json_extract(a.metadata_json, '$.projectId')
                         ) END,
                         ''
                     )), '') IS NULL
                     AND EXISTS (
                         SELECT 1 FROM research_project_paper rpp
                         WHERE rpp.project_id = ?
                           AND (
                               (t.scope_kind = 'paper' AND t.scope_id = rpp.paper_id)
                               OR (CASE WHEN json_valid(a.metadata_json) THEN json_extract(a.metadata_json, '$.paperId') END) = rpp.paper_id
                               OR (
                                   CASE WHEN json_valid(a.metadata_json) THEN json_type(a.metadata_json, '$.paperIds') END = 'array'
                                   AND EXISTS (
                                       SELECT 1 FROM json_each(a.metadata_json, '$.paperIds') je
                                       WHERE je.value = rpp.paper_id
                                   )
                               )
                           )
                     )
                 )
             )",
        );
        bind.push(SqlValue::Text(proj.to_string()));
        bind.push(SqlValue::Text(proj.to_string()));
        bind.push(SqlValue::Text(proj.to_string()));
        bind.push(SqlValue::Text(proj.to_string()));
    }
    if let Some(pid) = paper_id.map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(
            " AND (
                 (t.scope_kind = 'paper' AND t.scope_id = ?)
                 OR json_extract(a.metadata_json, '$.paperId') = ?
                 OR (
                     json_type(a.metadata_json, '$.paperIds') = 'array'
                     AND EXISTS (
                         SELECT 1 FROM json_each(a.metadata_json, '$.paperIds') je
                         WHERE je.value = ?
                     )
                 )
             )",
        );
        bind.push(SqlValue::Text(pid.to_string()));
        bind.push(SqlValue::Text(pid.to_string()));
        bind.push(SqlValue::Text(pid.to_string()));
    }
    sql.push_str(" ORDER BY a.created_at DESC, a.id DESC");

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(bind), map_artifact_summary)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

pub fn extract_citation_chunk_ids(content_md: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let mut rest = content_md;
    while let Some(pos) = rest.find("[[cite:") {
        let after = &rest[pos + 7..];
        if let Some(end) = after.find("]]") {
            let inner = &after[..end];
            let chunk_id = inner.split('|').next().unwrap_or("").trim();
            if !chunk_id.is_empty() && seen.insert(chunk_id.to_string()) {
                ids.push(chunk_id.to_string());
            }
            rest = &after[end + 2..];
        } else {
            break;
        }
    }
    ids
}

pub fn artifact_get(conn: &Connection, artifact_id: &str) -> AppResult<ArtifactDetail> {
    let row = conn
        .query_row(
            "SELECT a.id, a.course_id, a.material_id, a.plan_id, a.task_id, a.skill_id, a.stage, a.output_type,
                    a.title, a.out_lang, a.detail_tier, a.created_at, a.updated_at, a.content_md, a.metadata_json
             FROM artifact a
             LEFT JOIN course c ON c.id = a.course_id
             LEFT JOIN material m ON m.id = a.material_id
             LEFT JOIN course mc ON mc.id = m.course_id
             LEFT JOIN study_plan sp ON sp.id = a.plan_id
             LEFT JOIN course sc ON sc.id = sp.course_id
             WHERE a.id = ?1
               AND a.deleted_at IS NULL
               AND (a.course_id IS NULL OR c.deleted_at IS NULL)
               AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
               AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))",
            [artifact_id],
            |r| {
                let summary = map_artifact_summary(r)?;
                let content_md: String = r.get(13)?;
                let metadata_json: String = r.get(14)?;
                Ok((summary, content_md, metadata_json))
            },
        )
        .optional()?;

    let (summary, content_md, metadata_json) =
        row.ok_or_else(|| AppError::artifact_not_found(artifact_id))?;

    let mut sec_stmt = conn.prepare(
        "SELECT section_id FROM artifact_section WHERE artifact_id = ?1 ORDER BY ord ASC",
    )?;
    let section_ids: Vec<String> = sec_stmt
        .query_map([artifact_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;

    let resolved = if summary.skill_id == "tutor.note" {
        crate::tutor::citations::resolve_note_citations(conn, &content_md)?
    } else {
        chunks_resolve(conn, &extract_citation_chunk_ids(&content_md))?
    };
    let citations: HashMap<String, ResolvedChunk> = resolved
        .into_iter()
        .map(|c| (c.chunk_id.clone(), c))
        .collect();

    Ok(ArtifactDetail {
        summary,
        content_md,
        section_ids,
        citations,
        metadata_json,
    })
}

pub fn artifact_delete(conn: &Connection, artifact_id: &str) -> AppResult<()> {
    let now = now_millis();
    let changed = conn.execute(
        "UPDATE artifact
         SET deleted_at = ?1, updated_at = ?1
         WHERE id = ?2
           AND deleted_at IS NULL
           AND EXISTS (
               SELECT 1
               FROM artifact a
               LEFT JOIN course c ON c.id = a.course_id
               LEFT JOIN material m ON m.id = a.material_id
               LEFT JOIN course mc ON mc.id = m.course_id
               LEFT JOIN study_plan sp ON sp.id = a.plan_id
               LEFT JOIN course sc ON sc.id = sp.course_id
               WHERE a.id = artifact.id
                 AND a.deleted_at IS NULL
                 AND (a.course_id IS NULL OR c.deleted_at IS NULL)
                 AND (a.material_id IS NULL OR (m.deleted_at IS NULL AND mc.deleted_at IS NULL))
                 AND (a.plan_id IS NULL OR (sp.deleted_at IS NULL AND (sp.course_id IS NULL OR sc.deleted_at IS NULL)))
           )",
        params![now, artifact_id],
    )?;
    if changed == 0 {
        return Err(AppError::artifact_not_found(artifact_id));
    }
    Ok(())
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn chunks_resolve(conn: &Connection, chunk_ids: &[String]) -> AppResult<Vec<ResolvedChunk>> {
    let mut ordered_unique = Vec::new();
    let mut seen = HashSet::new();
    for id in chunk_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            ordered_unique.push(trimmed.to_string());
        }
    }
    if ordered_unique.is_empty() {
        return Ok(Vec::new());
    }

    let mut by_id: HashMap<String, ResolvedChunk> = HashMap::new();
    for batch in ordered_unique.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let sql = format!(
            "SELECT c.id, c.material_id, m.title, c.section_id, s.title,
                    c.page_start, c.page_end, c.bbox_json, c.text
             FROM chunk c
             JOIN section s ON s.id = c.section_id
             JOIN material m ON m.id = c.material_id
             JOIN course co ON co.id = m.course_id
             WHERE c.id IN ({placeholders})
               AND m.deleted_at IS NULL
               AND co.deleted_at IS NULL"
        );
        let bind: Vec<SqlValue> = batch.iter().map(|id| SqlValue::Text(id.clone())).collect();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let text: String = r.get(8)?;
            Ok(ResolvedChunk {
                chunk_id: r.get(0)?,
                material_id: r.get(1)?,
                material_title: r.get(2)?,
                section_id: r.get(3)?,
                section_title: r.get(4)?,
                page_start: r.get(5)?,
                page_end: r.get(6)?,
                bbox_json: r.get(7)?,
                snippet: make_snippet(&text, 240),
            })
        })?;
        for row in rows {
            let resolved = row?;
            by_id.insert(resolved.chunk_id.clone(), resolved);
        }
    }

    let mut out = Vec::with_capacity(by_id.len());
    for id in ordered_unique {
        if let Some(item) = by_id.remove(&id) {
            out.push(item);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod research_artifact_tests {
    use super::*;
    use crate::db::open_memory;
    use crate::research::{
        PaperCreateInput, ResearchProjectInput, research_paper_create, research_project_upsert,
    };

    #[test]
    fn research_artifacts_list_includes_single_paper_artifacts_for_project() {
        let mut conn = open_memory().unwrap();
        let proj = research_project_upsert(
            &conn,
            ResearchProjectInput {
                title: "Proj A".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let paper = research_paper_create(
            &conn,
            PaperCreateInput {
                project_id: Some(proj.id.clone()),
                title: "Paper One".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let other_paper = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Unlinked Paper".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

        let now = now_millis();
        conn.execute(
            "INSERT INTO skill (id, slug, version, source, stage, scope_json, name_json, description_json, definition_yaml, enabled, created_at, updated_at)
             VALUES ('sk1', 'ks.research.quick-card', '1.0.0', 'research', 'research', '[\"paper\"]', '{}', '{}', '', 1, ?1, ?1)",
            [now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task (id, kind, skill_id, scope_kind, scope_id, title, status, params_json, created_at, updated_at)
             VALUES ('t_paper', 'skill', 'ks.research.quick-card', 'paper', ?1, 'Quick Card', 'completed', '{}', ?2, ?2),
                    ('t_other', 'skill', 'ks.research.quick-card', 'paper', ?3, 'Other Card', 'completed', '{}', ?2, ?2)",
            params![paper.id, now, other_paper.id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO artifact (id, task_id, skill_id, stage, output_type, title, content_md, out_lang, metadata_json, created_at, updated_at)
             VALUES ('a_paper', 't_paper', 'ks.research.quick-card', 'research', 'document', 'Paper One Card', '# Card', 'en-US', '{}', ?1, ?1),
                    ('a_other', 't_other', 'ks.research.quick-card', 'research', 'document', 'Other Card', '# Other', 'en-US', '{\"paperIds\":null}', ?1, ?1)",
            [now],
        )
        .unwrap();

        let by_proj = research_artifacts_list(&conn, Some(&proj.id), None).unwrap();
        assert_eq!(by_proj.len(), 1);
        assert_eq!(by_proj[0].id, "a_paper");

        let by_paper = research_artifacts_list(&conn, None, Some(&paper.id)).unwrap();
        assert_eq!(by_paper.len(), 1);
        assert_eq!(by_paper[0].id, "a_paper");
        let _ = &mut conn;
    }
}
