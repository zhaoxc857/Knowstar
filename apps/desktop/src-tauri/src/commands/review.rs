use crate::error::{AppError, AppResult};
use crate::learning::plan_store;
use crate::learning::review_api::{
    PlanDraft, PlanState, ReviewCourseModeReq, ReviewPlanApplyReq, ReviewPlanStateReq,
    self, GradeItem, GradeQuote, GuideCardState, RetestBatch, RetestQuote, RetestStart,
    ReviewAttemptEventReq, ReviewGradeApplyReq, ReviewGradeQuoteReq, ReviewGuideStateReq,
    ReviewRetestApplyReq, ReviewRetestQuoteReq, ReviewRetestStartReq, ReviewStagesReq, StageView,
};
use crate::materials::{
    Course,
    bundle::{self, BundleReq},
    review_prepare::{self, ApplyReq, ApplyResult, PrepareQuote, PrepareReq},
    review_source::{
        self, ChapterReq, ImageReq, ImageResult, SourceListReq, SourceSummary, TranscriptReq,
        TranscriptResult,
    },
};
use crate::review_contract::{ReviewDraft, ReviewQuote, ReviewStart};
use crate::state::{AppState, WorkspaceLease};
use crate::tasks::{TaskEvent, TaskView};
use rusqlite::Connection;
use std::sync::Arc;
use tauri::{AppHandle, State, ipc::Channel};

fn check_current(state: &AppState, lease: &WorkspaceLease, write: bool) -> AppResult<()> {
    if lease.is_cancelled() {
        return Err(AppError::cancelled("Workspace is changing"));
    }
    state.ensure_generation_active(write)
}

// Admission runs before dispatch. The worker, not its awaiting command, owns
// the lease so even a dropped IPC future cannot let restore swap files early.
async fn review_job<T: Send + 'static>(
    state: Arc<AppState>,
    work: impl FnOnce(&Arc<AppState>, &WorkspaceLease) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let lease = state
        .begin_workspace_lease()
        .map_err(AppError::for_review)?;
    tokio::task::spawn_blocking(move || {
        lease.scope_sync(|| {
            check_current(&state, &lease, false)?;
            let result = work(&state, &lease)?;
            check_current(&state, &lease, false)?;
            Ok(result)
        })
    })
    .await
    .map_err(|_| AppError::unknown(""))?
    .map_err(AppError::for_review)
}

// A confirmed action owns its lease until the receipt is persisted, even
// when awaiting the IPC response is cancelled during a workspace transition.
async fn review_async<T, F>(
    state: Arc<AppState>,
    work: impl FnOnce(Arc<AppState>) -> F + Send + 'static,
) -> AppResult<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = AppResult<T>> + Send + 'static,
{
    let lease = state.begin_workspace_lease().map_err(AppError::for_review)?;
    tokio::spawn(async move {
        lease
            .scope(async {
                check_current(&state, &lease, true)?;
                let result = work(state.clone()).await;
                check_current(&state, &lease, false)?;
                result
            })
            .await
    })
    .await
    .map_err(|_| AppError::unknown(""))?
    .map_err(AppError::for_review)
}

fn read_snapshot<T>(
    state: &AppState,
    read: impl FnOnce(&Connection) -> AppResult<T>,
) -> AppResult<T> {
    let conn = state.db_read()?;
    let snapshot = conn.unchecked_transaction()?;
    let value = read(&snapshot)?;
    snapshot.commit()?;
    Ok(value)
}

fn write_current<T>(
    state: &AppState,
    lease: &WorkspaceLease,
    write: impl FnOnce(&mut Connection) -> AppResult<T>,
) -> AppResult<T> {
    let mut conn = state.db_write_in_generation(lease.generation())?;
    check_current(state, lease, true)?;
    write(&mut conn)
}

pub(super) fn confirmation_required() -> AppError {
    AppError::new(
        "review_confirmation_required",
        "Confirm a new estimate in Review.",
    )
    .for_review()
}

pub(super) fn retry_permission(
    step: Option<String>,
    attempts: Option<i64>,
) -> AppResult<Option<(String, i64)>> {
    match (step, attempts) {
        (None, None) => Ok(None),
        (Some(step), Some(n)) if !step.trim().is_empty() && n > 0 => Ok(Some((step, n))),
        _ => Err(confirmation_required()),
    }
}

// Preserve the old option on the wire. Only an explicit preparation quote can
// authorize recognition, including for clients still sending a saved setting.
pub(super) fn local_import_vision(_legacy: Option<bool>) -> Option<bool> {
    Some(false)
}

pub(super) fn is_chapter_skill(conn: &Connection, key: &str) -> AppResult<bool> {
    let key = key.trim();
    let protected = matches!(key, "ks.review.study-guide" | "ks.review.cram-sheet")
        || conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM skill WHERE id=?1
               AND slug IN ('ks.review.study-guide', 'ks.review.cram-sheet'))",
            [key],
            |row| row.get::<_, bool>(0),
        )?;
    Ok(protected)
}

pub(super) fn guard_legacy_skill(conn: &Connection, key: &str) -> AppResult<()> {
    if is_chapter_skill(conn, key)? {
        return Err(confirmation_required());
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum LegacyAction {
    Resume,
    Checkpoint,
}

pub(super) fn guard_confirmed_action(
    conn: &Connection,
    id: &str,
    action: LegacyAction,
    confirm_chapter: Option<bool>,
) -> AppResult<()> {
    if confirm_chapter != Some(true) {
        return guard_task_action(conn, id, action);
    }
    let task = crate::tasks::repo::get_task_view(conn, id)?;
    if task.kind == "skill" && let Some(key) = task.skill_id
        && is_chapter_skill(conn, &key)?
    {
        return Ok(());
    }
    Err(confirmation_required())
}

pub(super) fn guard_task_action(
    conn: &Connection,
    id: &str,
    action: LegacyAction,
) -> AppResult<()> {
    let task = crate::tasks::repo::get_task_view(conn, id)?;
    if task.kind == "workspace_agent" {
        return Err(AppError::new("approval_required", "Use the workspace proposal"));
    }
    if task.kind == "review_v1" {
        // Recovery is checked again against the persisted request ledger by
        // the review runner. The legacy checkpoint cannot grant consent.
        return match action {
            LegacyAction::Resume => Ok(()),
            LegacyAction::Checkpoint => Err(confirmation_required()),
        };
    }
    if let Some(key) = task.skill_id {
        guard_legacy_skill(conn, &key)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn review_bundle_create(
    state: State<'_, Arc<AppState>>,
    req: BundleReq,
) -> AppResult<Course> {
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| bundle::bundle_create(db, req))
    })
    .await
}

#[tauri::command]
pub async fn review_source_list(
    state: State<'_, Arc<AppState>>,
    req: SourceListReq,
) -> AppResult<Vec<SourceSummary>> {
    review_job(state.inner().clone(), move |state, _| {
        read_snapshot(state, |db| review_source::source_list(db, req))
    })
    .await
}

#[tauri::command]
pub async fn review_transcript_get(
    state: State<'_, Arc<AppState>>,
    req: TranscriptReq,
) -> AppResult<TranscriptResult> {
    review_job(state.inner().clone(), move |state, lease| {
        let item = read_snapshot(state, |db| review_source::transcript_get(db, &req))?;
        check_current(state, lease, false)?;
        Ok(item)
    })
    .await
}

#[tauri::command]
pub async fn review_transcript_save(
    state: State<'_, Arc<AppState>>,
    req: TranscriptReq,
    text: String,
) -> AppResult<TranscriptResult> {
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| {
            review_source::transcript_save(db, req, &text)
        })
    })
    .await
}

#[tauri::command]
pub async fn review_image_get(
    state: State<'_, Arc<AppState>>,
    req: ImageReq,
) -> AppResult<ImageResult> {
    review_job(state.inner().clone(), move |state, lease| {
        let descriptor = read_snapshot(state, |db| review_source::image_descriptor(db, req))?;
        check_current(state, lease, false)?;
        review_source::read_image(&state.data_dir, &descriptor)
    })
    .await
}

#[tauri::command]
pub async fn review_chapter_save(
    state: State<'_, Arc<AppState>>,
    req: ChapterReq,
) -> AppResult<SourceSummary> {
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| review_source::chapter_save(db, req))
    })
    .await
}

#[tauri::command]
pub async fn review_prepare_estimate(
    state: State<'_, Arc<AppState>>,
    req: PrepareReq,
) -> AppResult<PrepareQuote> {
    review_job(state.inner().clone(), move |state, lease| {
        check_current(state, lease, true)?;
        Ok(review_prepare::prepare_estimate(state, req).map_err(AppError::for_prepare_estimate))
    })
    .await?
}

#[tauri::command]
pub async fn review_prepare_apply(
    state: State<'_, Arc<AppState>>,
    req: ApplyReq,
) -> AppResult<ApplyResult> {
    review_async(state.inner().clone(), move |state| async move {
        review_prepare::prepare_apply(&state, req).await
    })
    .await
}

fn validate_generation(req: &ReviewDraft) -> AppResult<()> {
    req.validate()
}

#[tauri::command]
pub async fn review_estimate(
    state: State<'_, Arc<AppState>>,
    req: ReviewDraft,
) -> AppResult<ReviewQuote> {
    validate_generation(&req)?;
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| {
            let tx = db.transaction()?;
            let quote = crate::tasks::review::estimate(&tx, state.secrets.as_ref(), &req)?;
            check_current(state, lease, true)?;
            tx.commit()?;
            Ok(quote)
        })
    })
    .await
}

#[tauri::command]
pub async fn review_start(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    req: ReviewStart,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let owned = state.inner().clone();
    let emit = super::make_task_emitter(app, owned.clone(), on_event);
    review_job(owned, move |state, _| {
        crate::tasks::review::start(state.clone(), req, emit)
    })
    .await
}

#[tauri::command]
pub async fn review_guide_state(
    state: State<'_, Arc<AppState>>,
    req: ReviewGuideStateReq,
) -> AppResult<Vec<GuideCardState>> {
    review_job(state.inner().clone(), move |state, _| {
        review_api::review_guide_state(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_attempt_event(
    state: State<'_, Arc<AppState>>,
    req: ReviewAttemptEventReq,
) -> AppResult<GuideCardState> {
    review_job(state.inner().clone(), move |state, lease| {
        check_current(state, lease, true)?;
        review_api::review_attempt_event(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_grade_quote(
    state: State<'_, Arc<AppState>>,
    req: ReviewGradeQuoteReq,
) -> AppResult<GradeQuote> {
    review_job(state.inner().clone(), move |state, lease| {
        check_current(state, lease, true)?;
        review_api::review_grade_quote(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_grade_apply(
    state: State<'_, Arc<AppState>>,
    req: ReviewGradeApplyReq,
) -> AppResult<Vec<GradeItem>> {
    review_async(state.inner().clone(), move |state| async move {
        review_api::review_grade_apply(&state, req).await
    })
    .await
}

#[tauri::command]
pub async fn review_stages(
    state: State<'_, Arc<AppState>>,
    req: ReviewStagesReq,
) -> AppResult<Vec<StageView>> {
    review_job(state.inner().clone(), move |state, _| {
        review_api::review_stages(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_retest_quote(
    state: State<'_, Arc<AppState>>,
    req: ReviewRetestQuoteReq,
) -> AppResult<RetestQuote> {
    review_job(state.inner().clone(), move |state, lease| {
        check_current(state, lease, true)?;
        review_api::review_retest_quote(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_retest_apply(
    state: State<'_, Arc<AppState>>,
    req: ReviewRetestApplyReq,
) -> AppResult<RetestBatch> {
    review_async(state.inner().clone(), move |state| async move {
        review_api::review_retest_apply(&state, req).await
    })
    .await
}

#[tauri::command]
pub async fn review_retest_start(
    state: State<'_, Arc<AppState>>,
    req: ReviewRetestStartReq,
) -> AppResult<RetestStart> {
    review_job(state.inner().clone(), move |state, lease| {
        check_current(state, lease, true)?;
        review_api::review_retest_start(state, req)
    })
    .await
}

#[tauri::command]
pub async fn review_plan_state(
    state: State<'_, Arc<AppState>>,
    req: ReviewPlanStateReq,
) -> AppResult<PlanState> {
    review_job(state.inner().clone(), move |state, _| {
        read_snapshot(state, |db| {
            plan_store::state(db, &req, crate::db::now_millis())
        })
    })
    .await
}

#[tauri::command]
pub async fn review_plan_preview(
    state: State<'_, Arc<AppState>>,
    req: PlanDraft,
) -> AppResult<PlanState> {
    review_job(state.inner().clone(), move |state, _| {
        read_snapshot(state, |db| {
            plan_store::preview(db, &req, crate::db::now_millis())
        })
    })
    .await
}

#[tauri::command]
pub async fn review_plan_apply(
    state: State<'_, Arc<AppState>>,
    req: ReviewPlanApplyReq,
) -> AppResult<PlanState> {
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| {
            plan_store::apply(db, &req, crate::db::now_millis())
        })
    })
    .await
}

#[tauri::command]
pub async fn review_course_mode(
    state: State<'_, Arc<AppState>>,
    req: ReviewCourseModeReq,
) -> AppResult<PlanState> {
    review_job(state.inner().clone(), move |state, lease| {
        write_current(state, lease, |db| {
            crate::learning::course_mode::change_mode(db, req, crate::db::now_millis())
        })
    })
    .await
}

#[cfg(test)]
mod tests;
