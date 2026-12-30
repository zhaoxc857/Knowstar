pub(crate) mod adaptive;
pub(crate) mod agent_plan;
pub mod evidence;
pub mod grading;
pub mod mastery;
pub mod mistakes;
pub mod practice;
pub mod preview;
pub mod review;
pub mod scheduler;
pub mod sprint;
pub mod budget;
pub mod plan_store;
pub mod course_mode;
pub mod subject_matrix;
pub mod visual;

#[cfg(test)]
mod m3b_tests;
#[cfg(test)]
mod tests;

pub use evidence::{
    KpEvidenceSummary, LearningEvidenceInput, LearningEvidenceRecord, LearningEvidenceSource,
    list_learning_evidence_for_kp, record_learning_evidence, summarize_kp_evidence,
};
pub use grading::{
    AttemptAppealRequest, AttemptView, QuestionSubmitRequest, RubricCriterionItem, attempt_appeal,
    attempt_appeal_cancellable, question_submit_attempt, question_submit_attempt_cancellable,
};
pub use mastery::{KnowledgeGraph, KnowledgeGraphEdge, KnowledgeGraphNode, knowledge_graph_get};
pub use mistakes::{
    MistakeCreateFromImageRequest, MistakeCreateFromImageResult, MistakeExportRequest,
    MistakeListFilter, MistakeUpdateStatusRequest, MistakeView, mistake_classify,
    mistake_create_from_image, mistake_export, mistake_generate_variants, mistake_get,
    mistake_read_image, mistake_update_status, mistakes_list,
};
#[cfg(test)]
pub(crate) use mistakes::mistake_variants_list;
pub use practice::{
    ExamImportResult, PracticeGenerateRequest, PracticeImportExamRequest, QuestionListFilter,
    QuestionView, attempts_list, practice_generate, practice_import_exam, question_delete,
    question_get, questions_list, questions_list_filtered,
};
pub use preview::{
    PrereqCheckReport, PrereqContextSummary, PrereqItem, ScopedKpContext, build_prereq_context,
    preview_prereq_check,
};
pub use review::{
    CreateFlashcardInput, FlashcardView, ReviewCardView, ReviewSubmitResult, create_flashcard,
    flashcards_list, review_due_cards, review_submit_rating,
};
pub use scheduler::{
    PlanDailyTaskView, home_today_tasks, plan_daily_task_update_status, plan_daily_tasks_list,
    plan_generate_schedule, plan_generate_schedule_with_locale,
};
pub use subject_matrix::{
    FocusWeightItem, ResolvedSubjectMatrix, SubjectWeightMatrixInput, TypeAllocationItem,
};
pub mod guide;
pub mod review_api;
mod card_events;
mod batch_grade;
mod stages;
pub mod retest;
