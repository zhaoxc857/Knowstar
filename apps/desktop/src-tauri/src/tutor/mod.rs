pub mod agent_commands;
pub mod agent_session;
pub mod citations;
pub mod context;
pub mod memory;
pub mod repo;
pub mod smart_skill;
pub mod stream;
pub mod types;

#[cfg(test)]
mod tests;

pub use agent_session::{
    AgentManifestSummary, AgentSessionSendInput, AgentSessionSnapshot, AgentSessionStartInput,
    AgentSessionState, AgentToolEvent, agent_session_get, agent_session_send_turn,
    agent_session_start, list_builtin_agent_manifests,
};
pub use memory::{
    AgentMemoryCategory, AgentMemoryListFilter, AgentMemoryRecord, AgentMemoryScope,
    AgentMemoryUpsertInput, clear_agent_memories, delete_agent_memory, format_memories_for_prompt,
    list_agent_memories, resolve_memory_scope_for_context, upsert_agent_memory,
};
pub use repo::{
    tutor_session_create, tutor_session_delete, tutor_session_get, tutor_session_list,
};
pub use smart_skill::{
    SmartSkillCandidate, compute_auto_cap, keyword_fallback_select, load_smart_skill_catalog,
    persist_auto_selected_skills, select_smart_skills,
};
pub use stream::{tutor_cancel, tutor_send_with_emitter};
pub use types::{
    CreateTutorSessionInput, LlmDeltaPayload, LlmDonePayload, LlmErrorPayload, TutorEmitter,
    TutorMessage, TutorSendAck, TutorSendInput, TutorSession, TutorSessionDetail, TutorStreamEvent,
};
