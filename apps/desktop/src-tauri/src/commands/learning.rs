use std::sync::Arc;

use tauri::{Emitter, State};
use tauri::ipc::Channel;

use crate::error::{AppError, AppResult};
use crate::interactive::{
    self, CreateInteractiveArtifactInput, InteractiveRepairResult, InteractiveTemplateDetail,
    InteractiveTemplateView, SandboxRuntimeError, SaveInteractiveTemplateInput,
};
use crate::learning::{
    self, AttemptAppealRequest, AttemptView, CreateFlashcardInput, ExamImportResult,
    FlashcardView, KnowledgeGraph, MistakeCreateFromImageRequest, MistakeCreateFromImageResult,
    MistakeExportRequest, MistakeListFilter, MistakeUpdateStatusRequest, MistakeView,
    PlanDailyTaskView, PracticeGenerateRequest, PracticeImportExamRequest, PrereqCheckReport,
    QuestionListFilter, QuestionSubmitRequest, QuestionView, ReviewCardView, ReviewSubmitResult,
};
use crate::state::AppState;
use crate::tasks::{ArtifactDetail, TaskEvent, TaskView};
use crate::tutor::repo::{TutorSaveToNoteInput, save_tutor_to_note};
use crate::tutor::{
    self, CreateTutorSessionInput, TutorEmitter, TutorSendAck, TutorSendInput, TutorSession,
    TutorSessionDetail, TutorStreamEvent,
};

use super::make_task_emitter;

#[tauri::command]
pub fn preview_prereq_check(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    section_ids: Option<Vec<String>>,
) -> AppResult<PrereqCheckReport> {
    let conn = state.db_read()?;
    learning::preview_prereq_check(
        &conn,
        course_id.as_deref(),
        material_id.as_deref(),
        plan_id.as_deref(),
        section_ids.as_deref(),
    )
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn questions_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
    plan_id: Option<String>,
    kp_id: Option<String>,
    difficulty: Option<String>,
    kind: Option<String>,
    source: Option<String>,
) -> AppResult<Vec<QuestionView>> {
    let conn = state.db_read()?;
    learning::questions_list_filtered(
        &conn,
        &QuestionListFilter {
            course_id,
            material_id,
            plan_id,
            kp_id,
            difficulty,
            kind,
            source,
        },
    )
}

#[tauri::command]
pub fn question_get(state: State<'_, Arc<AppState>>, question_id: String) -> AppResult<QuestionView> {
    let conn = state.db_read()?;
    learning::question_get(&conn, &question_id)
}

#[tauri::command]
pub fn question_delete(state: State<'_, Arc<AppState>>, question_id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::question_delete(&conn, &question_id)
}

#[tauri::command]
pub async fn question_submit_attempt(
    state: State<'_, Arc<AppState>>,
    question_id: String,
    answer_json: String,
) -> AppResult<AttemptView> {
    learning::question_submit_attempt(
        state.inner(),
        QuestionSubmitRequest {
            question_id,
            answer_json,
        },
    )
    .await
}

#[tauri::command]
pub async fn attempt_appeal(
    state: State<'_, Arc<AppState>>,
    attempt_id: String,
    reason: String,
) -> AppResult<AttemptView> {
    learning::attempt_appeal(state.inner(), AttemptAppealRequest { attempt_id, reason }).await
}

#[tauri::command]
pub fn attempts_list(
    state: State<'_, Arc<AppState>>,
    question_id: Option<String>,
    course_id: Option<String>,
) -> AppResult<Vec<AttemptView>> {
    let conn = state.db_read()?;
    learning::attempts_list(&conn, question_id.as_deref(), course_id.as_deref())
}

#[tauri::command]
pub async fn practice_import_exam(
    state: State<'_, Arc<AppState>>,
    req: PracticeImportExamRequest,
) -> AppResult<ExamImportResult> {
    learning::practice_import_exam(state.inner(), req).await
}

#[tauri::command]
pub async fn practice_generate(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    req: PracticeGenerateRequest,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::practice_generate(state_arc, req, emit).await
}

// M3-B: Mistakes Notebook, Review/FSRS, Knowledge Graph, Daily Plan Scheduler & Anki/Mindmap Export

#[tauri::command]
pub fn mistakes_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    kp_id: Option<String>,
    status: Option<String>,
    error_type: Option<String>,
) -> AppResult<Vec<MistakeView>> {
    let conn = state.db_read()?;
    learning::mistakes_list(
        &conn,
        &MistakeListFilter {
            course_id,
            material_id: None,
            plan_id,
            kp_id,
            status,
            error_type,
        },
    )
}

#[tauri::command]
pub fn mistake_get(state: State<'_, Arc<AppState>>, mistake_id: String) -> AppResult<MistakeView> {
    let conn = state.db_read()?;
    learning::mistake_get(&conn, &mistake_id)
}

#[tauri::command]
pub async fn mistake_create_from_image(
    state: State<'_, Arc<AppState>>,
    req: MistakeCreateFromImageRequest,
) -> AppResult<MistakeCreateFromImageResult> {
    learning::mistake_create_from_image(state.inner(), req).await
}

#[tauri::command]
pub fn mistake_update_status(
    state: State<'_, Arc<AppState>>,
    req: MistakeUpdateStatusRequest,
) -> AppResult<MistakeView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::mistake_update_status(&conn, req)
}

#[tauri::command]
pub async fn mistake_read_image(
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
) -> AppResult<String> {
    use base64::Engine as _;

    let raw_path = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let view = learning::mistake_get(&conn, &mistake_id)?;
        view.source_image_path
            .ok_or_else(|| AppError::file_not_found("Mistake has no attached image"))?
    };
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let root = data_dir.join("mistakes");
        let canonical_root = std::fs::canonicalize(&root)
            .map_err(|_| AppError::file_not_found("Mistakes image directory not found"))?;
        let canonical_file = std::fs::canonicalize(&raw_path)
            .map_err(|_| AppError::file_not_found("Mistake image file not found"))?;
        if !canonical_file.starts_with(&canonical_root) {
            return Err(AppError::invalid_input(
                "Mistake image path is outside allowed storage root",
            ));
        }
        let bytes = std::fs::read(&canonical_file)?;
        let ext = canonical_file
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let mime = match ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "tiff" | "tif" => "image/tiff",
            _ => "image/png",
        };
        Ok(format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        ))
    })
    .await
    .map_err(|e| AppError::unknown(format!("Mistake image read task failed: {e}")))?
}

#[tauri::command]
pub fn mistake_variants_list(
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
) -> AppResult<Vec<QuestionView>> {
    let conn = state.db_read()?;
    learning::mistake_variants_list(&conn, &mistake_id)
}

#[tauri::command]
pub async fn mistake_classify(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
    out_lang: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::mistake_classify(state_arc, mistake_id, out_lang, addon_skill_ids, emit).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mistake_generate_variants(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
    count: Option<u32>,
    difficulty: Option<String>,
    out_lang: Option<String>,
    custom_prompt: Option<String>,
    addon_skill_ids: Option<Vec<String>>,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::mistake_generate_variants(
        state_arc,
        mistake_id,
        count,
        difficulty,
        out_lang,
        custom_prompt,
        addon_skill_ids,
        emit,
    )
    .await
}

#[tauri::command]
pub async fn mistake_export(
    state: State<'_, Arc<AppState>>,
    req: MistakeExportRequest,
) -> AppResult<crate::export::ExportResult> {
    learning::mistake_export(state.inner(), req).await
}

#[tauri::command]
pub fn review_due_cards(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    limit: Option<u32>,
    include_upcoming: Option<bool>,
) -> AppResult<Vec<ReviewCardView>> {
    let conn = state.db_read()?;
    learning::review_due_cards(
        &conn,
        course_id.as_deref(),
        plan_id.as_deref(),
        limit,
        include_upcoming,
    )
}

#[tauri::command]
pub fn review_submit_rating(
    state: State<'_, Arc<AppState>>,
    card_id: String,
    rating: i32,
) -> AppResult<ReviewSubmitResult> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::review_submit_rating(&mut conn, &card_id, rating)
}

#[tauri::command]
pub fn flashcards_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
) -> AppResult<Vec<FlashcardView>> {
    let conn = state.db_read()?;
    learning::flashcards_list(&conn, course_id.as_deref(), plan_id.as_deref())
}

#[tauri::command]
pub fn knowledge_graph_get(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    material_id: Option<String>,
) -> AppResult<KnowledgeGraph> {
    let conn = state.db_read()?;
    learning::mastery::knowledge_graph_get_scoped(
        &conn,
        course_id.as_deref(),
        material_id.as_deref(),
        plan_id.as_deref(),
    )
}

#[tauri::command]
pub fn plan_generate_schedule(
    state: State<'_, Arc<AppState>>,
    plan_id: String,
    locale: Option<String>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::plan_generate_schedule_with_locale(&mut conn, &plan_id, locale.as_deref())
}

#[tauri::command]
pub fn plan_daily_tasks_list(
    state: State<'_, Arc<AppState>>,
    plan_id: String,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let conn = state.db_read()?;
    learning::plan_daily_tasks_list(&conn, &plan_id)
}

#[tauri::command]
pub fn plan_daily_task_update_status(
    state: State<'_, Arc<AppState>>,
    task_id: String,
    completed: bool,
) -> AppResult<PlanDailyTaskView> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::plan_daily_task_update_status(&conn, &task_id, completed)
}

#[tauri::command]
pub fn home_today_tasks(
    state: State<'_, Arc<AppState>>,
    date: Option<String>,
) -> AppResult<Vec<PlanDailyTaskView>> {
    let conn = state.db_read()?;
    learning::home_today_tasks(&conn, date.as_deref())
}

// M4: Contextual AI Tutor

#[tauri::command]
pub fn tutor_session_list(
    state: State<'_, Arc<AppState>>,
    scope_type: Option<String>,
    scope_id: Option<String>,
) -> AppResult<Vec<TutorSession>> {
    let conn = state.db_read()?;
    tutor::tutor_session_list(&conn, scope_type.as_deref(), scope_id.as_deref())
}

#[tauri::command]
pub fn tutor_session_create(
    state: State<'_, Arc<AppState>>,
    input: CreateTutorSessionInput,
) -> AppResult<TutorSession> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_create(&conn, input)
}

#[tauri::command]
pub fn tutor_session_get(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<TutorSessionDetail> {
    let conn = state.db_read()?;
    tutor::tutor_session_get(&conn, &session_id)
}

#[tauri::command]
pub fn tutor_session_delete(
    state: State<'_, Arc<AppState>>,
    session_id: String,
) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    tutor::tutor_session_delete(&conn, &session_id)
}

fn make_tutor_emitter(app: tauri::AppHandle) -> TutorEmitter {
    Arc::new(move |ev: TutorStreamEvent| match ev {
        TutorStreamEvent::Delta(payload) => {
            let _ = app.emit("llm:delta", &payload);
        }
        TutorStreamEvent::Done(payload) => {
            let _ = app.emit("llm:done", &payload);
        }
        TutorStreamEvent::Error(payload) => {
            let _ = app.emit("llm:error", &payload);
        }
    })
}

#[tauri::command]
pub async fn tutor_send(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    input: TutorSendInput,
) -> AppResult<TutorSendAck> {
    let state_arc = Arc::clone(state.inner());
    let emitter = make_tutor_emitter(app);
    tutor::tutor_send_with_emitter(state_arc, input, emitter).await
}

#[tauri::command]
pub fn tutor_cancel(state: State<'_, Arc<AppState>>, stream_id: String) -> AppResult<()> {
    tutor::tutor_cancel(state.inner(), &stream_id)
}

// M4-B: Interactive Templates, Sandbox Repair, Tutor Notes & Quick Flashcards

#[tauri::command]
pub fn interactive_template_list(
    state: State<'_, Arc<AppState>>,
) -> AppResult<Vec<InteractiveTemplateView>> {
    let conn = state.db_read()?;
    interactive::list_templates(&conn)
}

#[tauri::command]
pub fn interactive_template_get(
    state: State<'_, Arc<AppState>>,
    id_or_slug: String,
) -> AppResult<InteractiveTemplateDetail> {
    let conn = state.db_read()?;
    interactive::get_template(&conn, &id_or_slug)
}

#[tauri::command]
pub fn interactive_template_save(
    state: State<'_, Arc<AppState>>,
    input: SaveInteractiveTemplateInput,
) -> AppResult<InteractiveTemplateDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::save_template(&conn, input)
}

#[tauri::command]
pub fn interactive_template_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    interactive::delete_template(&conn, &id)
}

#[tauri::command]
pub async fn interactive_artifact_create(
    state: State<'_, Arc<AppState>>,
    input: CreateInteractiveArtifactInput,
) -> AppResult<ArtifactDetail> {
    interactive::create_interactive_artifact(state.inner(), input).await
}

#[tauri::command]
pub async fn interactive_artifact_repair(
    state: State<'_, Arc<AppState>>,
    artifact_id: String,
    error_report: SandboxRuntimeError,
) -> AppResult<InteractiveRepairResult> {
    interactive::repair_interactive_artifact(state.inner(), &artifact_id, error_report).await
}

#[tauri::command]
pub fn tutor_save_to_note(
    state: State<'_, Arc<AppState>>,
    input: TutorSaveToNoteInput,
) -> AppResult<ArtifactDetail> {
    let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    save_tutor_to_note(&conn, input)
}

#[tauri::command]
pub fn flashcard_create(
    state: State<'_, Arc<AppState>>,
    input: CreateFlashcardInput,
) -> AppResult<FlashcardView> {
    let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
    learning::create_flashcard(&mut conn, input)
}
