use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::{Emitter, State};

use crate::error::AppResult;
use crate::interactive::{
    self, CreateInteractiveArtifactInput, InteractiveRepairResult, InteractiveTemplateDetail,
    InteractiveTemplateView, SandboxRuntimeError, SaveInteractiveTemplateInput,
};
use crate::learning::visual::{
    self, CardPageSource, FigureCardInput, FigurePrompt, FigureReveal, PageLink,
};
use crate::learning::{
    self, AttemptAppealRequest, AttemptView, CreateFlashcardInput, ExamImportResult, FlashcardView,
    KnowledgeGraph, MistakeCreateFromImageRequest, MistakeCreateFromImageResult,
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
    let mut questions = learning::questions_list_filtered(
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
    )?;
    protect_solutions(&conn, &mut questions)?;
    Ok(questions)
}

// Internal graders and tutor tools still need the original solution. Only the
// learner-facing DTOs are redacted, with one lookup per batch, before IPC.
fn protect_solutions(db: &rusqlite::Connection, rows: &mut [QuestionView]) -> AppResult<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = rows.iter().map(|q| &q.id).collect();
    let mut stmt = db.prepare(
        "WITH requested AS (SELECT value AS qid FROM json_each(?1))
         SELECT qid FROM requested
         LEFT JOIN rs_card_session s ON s.id = (
            SELECT id FROM rs_card_session h WHERE h.question_id=qid
            ORDER BY h.status='graded', h.created_at DESC, h.rowid DESC LIMIT 1
         )
         WHERE (s.id IS NOT NULL OR
           EXISTS(SELECT 1 FROM rs_guide_card g WHERE g.question_id=qid) OR
           EXISTS(SELECT 1 FROM rs_retest t WHERE t.question_id=qid
             AND t.status IN ('reserved','started','done')))
           AND (s.id IS NULL OR s.status='started')
           AND NOT EXISTS(SELECT 1 FROM rs_card_event e
             WHERE e.session_id=s.id AND e.kind='reveal')",
    )?;
    let hidden = stmt
        .query_map([serde_json::to_string(&ids)?], |r| r.get::<_, String>(0))?
        .collect::<Result<std::collections::HashSet<_>, _>>()?;
    for row in rows.iter_mut().filter(|q| hidden.contains(&q.id)) {
        row.answer_key.clear();
        row.rubric = None;
        row.explanation = None;
    }
    Ok(())
}

#[tauri::command]
pub fn question_get(
    state: State<'_, Arc<AppState>>,
    question_id: String,
) -> AppResult<QuestionView> {
    let conn = state.db_read()?;
    let mut question = learning::question_get(&conn, &question_id)?;
    protect_solutions(&conn, std::slice::from_mut(&mut question))?;
    Ok(question)
}

#[tauri::command]
pub fn question_delete(state: State<'_, Arc<AppState>>, question_id: String) -> AppResult<()> {
    let conn = state.db_write()?;
    learning::question_delete(&conn, &question_id)
}

#[tauri::command]
pub async fn question_submit_attempt(
    state: State<'_, Arc<AppState>>,
    question_id: String,
    answer_json: String,
) -> AppResult<AttemptView> {
    let _lease = state.begin_workspace_lease()?;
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
    let _lease = state.begin_workspace_lease()?;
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
    let _lease = state.begin_workspace_lease()?;
    learning::practice_import_exam(state.inner(), req).await
}

#[tauri::command]
pub async fn practice_generate(
    app: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    req: PracticeGenerateRequest,
    on_event: Channel<TaskEvent>,
) -> AppResult<TaskView> {
    let _lease = state.begin_workspace_lease()?;
    let state_arc = Arc::clone(state.inner());
    let emit = make_task_emitter(app, Arc::clone(&state_arc), on_event);
    learning::practice_generate(state_arc, req, emit).await
}

// M3-B: Mistakes Notebook, Review/FSRS, Knowledge Graph, Daily Plan Scheduler & Anki/Mindmap Export

#[tauri::command]
pub fn mistakes_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    material_id: Option<String>,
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
            material_id,
            plan_id,
            kp_id,
            status,
            error_type,
        },
    )
}

#[tauri::command]
pub async fn mistake_create_from_image(
    state: State<'_, Arc<AppState>>,
    req: MistakeCreateFromImageRequest,
    material_id: Option<String>,
) -> AppResult<MistakeCreateFromImageResult> {
    let _lease = state.begin_workspace_lease()?;
    learning::mistakes::mistake_create_from_image_scoped(state.inner(), req, material_id.as_deref())
        .await
}

#[tauri::command]
pub fn mistake_update_status(
    state: State<'_, Arc<AppState>>,
    req: MistakeUpdateStatusRequest,
) -> AppResult<MistakeView> {
    let conn = state.db_write()?;
    learning::mistake_update_status(&conn, req)
}

#[tauri::command]
pub async fn mistake_read_image(
    state: State<'_, Arc<AppState>>,
    mistake_id: String,
) -> AppResult<String> {
    let _lease = state.begin_workspace_lease()?;
    learning::mistakes::mistake_read_image_from_state(state.inner(), &mistake_id)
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
    let _lease = state.begin_workspace_lease()?;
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
    let _lease = state.begin_workspace_lease()?;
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
    material_id: Option<String>,
) -> AppResult<crate::export::ExportResult> {
    let _lease = state.begin_workspace_lease()?;
    learning::mistakes::mistake_export_scoped(state.inner(), req, material_id).await
}

#[tauri::command]
pub fn review_due_cards(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    material_id: Option<String>,
    limit: Option<u32>,
    include_upcoming: Option<bool>,
) -> AppResult<Vec<ReviewCardView>> {
    let conn = state.db_read()?;
    learning::review::review_due_cards_scoped(
        &conn,
        course_id.as_deref(),
        plan_id.as_deref(),
        material_id.as_deref(),
        limit,
        include_upcoming,
    )
}

#[tauri::command]
pub async fn review_submit_rating(
    state: State<'_, Arc<AppState>>,
    card_id: String,
    rating: i32,
    elapsed_seconds: Option<u32>,
    visual_attempt_id: Option<String>,
) -> AppResult<ReviewSubmitResult> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    tokio::task::spawn_blocking(move || {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        learning::review::rate_card(
            &mut conn,
            &card_id,
            rating,
            elapsed_seconds,
            visual_attempt_id.as_deref(),
        )
    })
    .await
    .map_err(|error| crate::error::AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn figure_cards_create(
    state: State<'_, Arc<AppState>>,
    input: FigureCardInput,
) -> AppResult<Vec<String>> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    tokio::task::spawn_blocking(move || {
        let png = crate::quick_notes::decode_upload(&input.png_base64)?;
        let mut conn = state.db_write_in_generation(lease.generation())?;
        visual::create_cards(&mut conn, input, png)
    })
    .await
    .map_err(|error| crate::error::AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn figure_review_get(
    state: State<'_, Arc<AppState>>,
    card_id: String,
) -> AppResult<FigurePrompt> {
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let conn = state.db_read()?;
        visual::prompt(&conn, &card_id)
    })
    .await
    .map_err(|error| crate::error::AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn figure_review_reveal(
    state: State<'_, Arc<AppState>>,
    card_id: String,
    rep: i64,
    response: String,
    assisted: bool,
) -> AppResult<FigureReveal> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    tokio::task::spawn_blocking(move || {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        visual::reveal(&mut conn, &card_id, rep, &response, assisted)
    })
    .await
    .map_err(|error| crate::error::AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub async fn material_page_links(
    state: State<'_, Arc<AppState>>,
    material_id: String,
    source_hash: String,
) -> AppResult<Vec<PageLink>> {
    let state = Arc::clone(state.inner());
    tokio::task::spawn_blocking(move || {
        let conn = state.db_read()?;
        visual::links(&conn, &material_id, &source_hash)
    })
    .await
    .map_err(|error| crate::error::AppError::unknown(error.to_string()))?
}

#[tauri::command]
pub fn flashcards_list(
    state: State<'_, Arc<AppState>>,
    course_id: Option<String>,
    plan_id: Option<String>,
    material_id: Option<String>,
) -> AppResult<Vec<FlashcardView>> {
    let conn = state.db_read()?;
    learning::review::flashcards_list_scoped(
        &conn,
        course_id.as_deref(),
        plan_id.as_deref(),
        material_id.as_deref(),
    )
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
    let mut conn = state.db_write()?;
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
    let conn = state.db_write()?;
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
    let conn = state.db_write()?;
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
pub fn tutor_session_rename(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    title: String,
) -> AppResult<TutorSession> {
    let conn = state.db_write()?;
    tutor::repo::tutor_session_rename(&conn, &session_id, &title)
}

#[tauri::command]
pub fn tutor_turn_recall(
    state: State<'_, Arc<AppState>>,
    session_id: String,
    user_message_id: String,
    expected_last_message_id: String,
) -> AppResult<TutorSessionDetail> {
    let conn = state.db_write()?;
    tutor::repo::tutor_turn_recall(
        &conn,
        &session_id,
        &user_message_id,
        &expected_last_message_id,
    )
}

#[tauri::command]
pub fn tutor_session_delete(state: State<'_, Arc<AppState>>, session_id: String) -> AppResult<()> {
    let conn = state.db_write()?;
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
pub fn interactive_template_save(
    state: State<'_, Arc<AppState>>,
    input: SaveInteractiveTemplateInput,
) -> AppResult<InteractiveTemplateDetail> {
    let conn = state.db_write()?;
    interactive::save_template(&conn, input)
}

#[tauri::command]
pub fn interactive_template_delete(state: State<'_, Arc<AppState>>, id: String) -> AppResult<()> {
    let conn = state.db_write()?;
    interactive::delete_template(&conn, &id)
}

#[tauri::command]
pub async fn interactive_artifact_create(
    state: State<'_, Arc<AppState>>,
    input: CreateInteractiveArtifactInput,
) -> AppResult<ArtifactDetail> {
    let _lease = state.begin_workspace_lease()?;
    interactive::create_interactive_artifact(state.inner(), input).await
}

#[tauri::command]
pub async fn interactive_artifact_repair(
    state: State<'_, Arc<AppState>>,
    artifact_id: String,
    error_report: SandboxRuntimeError,
) -> AppResult<InteractiveRepairResult> {
    let _lease = state.begin_workspace_lease()?;
    interactive::repair_interactive_artifact(state.inner(), &artifact_id, error_report).await
}

#[tauri::command]
pub fn tutor_save_to_note(
    state: State<'_, Arc<AppState>>,
    input: TutorSaveToNoteInput,
) -> AppResult<ArtifactDetail> {
    let conn = state.db_write()?;
    save_tutor_to_note(&conn, input)
}

#[tauri::command]
pub fn flashcard_create(
    state: State<'_, Arc<AppState>>,
    input: CreateFlashcardInput,
    source: Option<CardPageSource>,
) -> AppResult<FlashcardView> {
    let mut conn = state.db_write()?;
    learning::review::create_flashcard_at(&mut conn, input, source)
}

#[cfg(test)]
mod review_visibility {
    use super::*;

    #[test]
    fn legacy_views_respect_latest_session_and_keep_original_data() -> AppResult<()> {
        let db = crate::db::open_memory()?;
        db.execute_batch("
            INSERT INTO course(id,title,is_implicit,created_at,updated_at) VALUES('c','A',0,1,1);
            INSERT INTO question(id,course_id,source,kind,difficulty,stem,answer_key,rubric,explanation,created_at,updated_at)
            SELECT column1,'c','ai','short_answer','basic','stem','42','point','proof',1,1
            FROM (VALUES('card'),('old'));
            INSERT INTO artifact(id,course_id,skill_id,stage,output_type,title,content_md,out_lang,created_at,updated_at)
            VALUES('a','c','test','study','guide','test','test','zh-CN',1,1);
            INSERT INTO rs_guide_card VALUES('a','key','card','fingerprint','selfTest');")?;
        let fetch = || -> AppResult<QuestionView> {
            let mut rows = vec![learning::question_get(&db, " card ")?, learning::question_get(&db,"old")?];
            protect_solutions(&db, &mut rows)?;
            assert_eq!(rows[1].answer_key, "42");
            assert_eq!(learning::question_get(&db, "card")?.answer_key, "42");
            Ok(rows.remove(0))
        };
        let hidden = fetch()?;
        assert_eq!((hidden.answer_key.as_str(), hidden.rubric, hidden.explanation), ("", None, None));
        db.execute_batch("
            INSERT INTO rs_card_session(id,question_id,status,assisted,created_at,updated_at)
            VALUES('s','card','started',1,1,1);
            INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
            VALUES('e','s','hint','{}',1);")?;
        assert!(fetch()?.answer_key.is_empty());
        db.execute_batch("INSERT INTO rs_card_event(event_id,session_id,kind,payload_json,created_at)
            VALUES('r','s','reveal','{}',1);")?;
        assert_eq!(fetch()?.answer_key, "42");
        db.execute_batch("UPDATE rs_card_session SET status='graded',attempt_id='completed',
            submitted_at=2,answer_json='{}';
            INSERT INTO rs_card_session(id,question_id,status,assisted,created_at,updated_at)
            VALUES('next','card','started',0,1,1);")?;
        assert!(fetch()?.answer_key.is_empty());
        db.execute_batch("UPDATE rs_card_session SET status='submitted',attempt_id='pending',
            submitted_at=3,answer_json='{}' WHERE id='next';")?;
        assert_eq!(fetch()?.rubric.as_deref(), Some("point"));
        Ok(())
    }
}
