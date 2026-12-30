mod artifact_writer;
mod context;
mod document_sources;
pub(crate) use context::{estimate_messages_tokens, trim_str_to_max_tokens};
pub(crate) use context::{ScopeOrder, resolve_scope_context_in_order};
pub(crate) mod question_quality;
mod retrieval;
pub(crate) mod review;
mod sanitize;
mod schema;
mod steps;
mod types;

#[cfg(test)]
mod tests;

pub use artifact_writer::{
    persist_document_artifact_in_tx,
    persist_document_artifact, persist_document_artifact_with_addons,
    persist_flashcards_from_skill,
    persist_knowledge_points, persist_mistake_classification, persist_questions_from_skill,
    persist_questions_from_skill_returning_ids,
};
pub use context::{
    compute_prompt_token_budget, enforce_prompt_token_budget,
    expand_section_subtree, parse_model_role, plan_section_batches, resolve_ctx_ref,
    resolve_role_target, resolve_scope_context, resolve_scope_context_with_options,
};
#[allow(unused_imports)]
pub(crate) use context::{inject_adaptive_learner_context, inject_addon_guidance_into_messages};
pub use retrieval::{execute_retrieve_step, retrieve_chunks_sync};
pub use sanitize::{
    detect_garbled_llm_output, sanitize_generated_markdown, sanitize_source_chunk_for_prompt,
};
pub use schema::validate_json_against_schema;
pub use steps::{
    MAX_VISION_SINGLE_IMAGE_BYTES, MAX_VISION_STEP_TOTAL_IMAGE_BYTES, execute_llm_step,
    execute_reduce_step, execute_render_step, execute_validate_step, execute_vision_step,
};
pub use types::{
    FlashcardPayloadItem, FlashcardsEnvelope, KnowledgePointPayloadItem, KnowledgePointsEnvelope,
    MistakeClassificationEnvelope, MistakeClassificationItem, QuestionPayloadItem,
    QuestionsEnvelope, ReduceInputs, ResolvedRoleTarget, RetrievedChunk, ScopeContext,
    ScopeSectionItem, normalize_question_difficulty, normalize_question_kind,
};
