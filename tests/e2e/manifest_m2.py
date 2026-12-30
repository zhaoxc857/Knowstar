"""M2 Generation Core E2E test manifest entries (Features M2-01..M2-15, Tiers 1–4)."""

from __future__ import annotations

from typing import List

try:
    from .manifest import TestEntry
except ImportError:
    from manifest import TestEntry

M2_TESTS: List[TestEntry] = [
    # -----------------------------------------------------------------------
    # M2-01: ChatProvider & Transport Abstraction (5 T1 + 5 T2, Rust)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-01-1", "M2-01", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_01_1_direct_http_transport_and_chat_provider_complete_text", "DirectHttpTransport + ChatProvider complete_text via wiremock", "m2a"),
    TestEntry("T1-M2-01-2", "M2-01", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_01_2_exponential_backoff_retry_on_429_retry_after_and_5xx", "Exponential backoff retry on HTTP 429 Retry-After and 5xx", "m2a"),
    TestEntry("T1-M2-01-3", "M2-01", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_01_3_per_provider_semaphore_concurrency_limit", "Per-provider Semaphore concurrency isolation and permit limit", "m2a"),
    TestEntry("T1-M2-01-4", "M2-01", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_01_4_complete_json_with_repair_0_1_and_2_retries", "complete_json_with_repair succeeds on 0, 1, and 2 retries", "m2a"),
    TestEntry("T1-M2-01-5", "M2-01", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_01_5_sse_streaming_delivers_deltas_reasoning_and_usage", "Gateway SSE streaming delivers deltas, reasoning, and usage", "m2a"),
    TestEntry("T2-M2-01-1", "M2-01", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_01_1_cancel_mid_backoff_returns_cancelled", "CancellationToken aborts mid-backoff with cancelled", "m2a"),
    TestEntry("T2-M2-01-2", "M2-01", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_01_2_json_invalid_after_more_than_2_malformed_attempts", "Returns json_invalid after >2 malformed JSON attempts", "m2a"),
    TestEntry("T2-M2-01-3", "M2-01", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_01_3_401_and_403_not_retried_and_mapped_to_auth", "HTTP 401/403 fail immediately as auth without retry", "m2a"),
    TestEntry("T2-M2-01-4", "M2-01", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_01_4_extract_json_str_fenced_with_braces_and_backticks_in_strings", "extract_json_str handles fenced JSON with braces and backticks inside strings", "m2a"),
    TestEntry("T2-M2-01-5", "M2-01", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_01_5_semaphore_cancellation_while_waiting_for_permit", "CancellationToken unblocks waiting acquire_permit call", "m2a"),

    # -----------------------------------------------------------------------
    # M2-02: Anthropic & Gemini Providers + ModelSettings UI + i18n (10 T1 + 10 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-02-R1", "M2-02", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_02_1_anthropic_messages_non_stream_headers_and_system_hoist", "AnthropicProvider /v1/messages headers, system hoist, and usage", "m2a"),
    TestEntry("T1-M2-02-R2", "M2-02", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_02_2_anthropic_sse_thinking_delta_text_delta_and_usage", "AnthropicProvider SSE thinking_delta, text_delta, and message_stop", "m2a"),
    TestEntry("T1-M2-02-R3", "M2-02", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_02_3_gemini_generate_content_and_stream_sse", "GeminiProvider generateContent and streamGenerateContent?alt=sse", "m2a"),
    TestEntry("T1-M2-02-R4", "M2-02", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_02_4_provider_kind_anthropic_gemini_db_roundtrip_and_caps", "ProviderKind::Anthropic|Gemini DB roundtrip and guess_model_caps", "m2a"),
    TestEntry("T1-M2-02-R5", "M2-02", 1, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t1_m2_02_5_record_usage_for_task_persists_task_and_step_ids", "record_usage_for_task persists task_id and task_step_id", "m2a"),
    TestEntry("T2-M2-02-R1", "M2-02", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_02_1_anthropic_list_models_404_fallback_vs_401_auth_error", "Anthropic list_models 404 curated fallback vs 401 auth error", "m2a"),
    TestEntry("T2-M2-02-R2", "M2-02", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_02_2_anthropic_empty_text_triggers_repair_turn", "Anthropic empty content triggers JSON repair turn", "m2a"),
    TestEntry("T2-M2-02-R3", "M2-02", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_02_3_gemini_json_mode_400_422_fallback_without_response_mime_type", "Gemini json_mode 400/422 fallback without responseMimeType", "m2a"),
    TestEntry("T2-M2-02-R4", "M2-02", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_02_4_gemini_multimodal_rejects_non_data_uri", "Gemini multimodal rejects non-data URI and encodes inlineData", "m2a"),
    TestEntry("T2-M2-02-R5", "M2-02", 2, "full", "rust_e2e/tests/m2_gateway_e2e.rs", "t2_m2_02_5_gemini_mid_stream_error_payload_maps_to_app_error", "Gemini mid-stream error payload maps to rate_limited AppError", "m2a"),
    TestEntry("T1-M2-02-F1", "M2-02", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-02-1:", "ModelSettings Anthropic & Gemini presets and auto-fetch models", "m2a"),
    TestEntry("T1-M2-02-F2", "M2-02", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-02-2:", "ModelSettings context window badges and role assignment", "m2a"),
    TestEntry("T1-M2-02-F3", "M2-02", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-02-3:", "GeneralSettings outputLang selector updates output language", "m2a"),
    TestEntry("T1-M2-02-F4", "M2-02", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-02-4:", "useErrorText translates rate_limited and json_invalid in en-US/zh-CN", "m2a"),
    TestEntry("T1-M2-02-F5", "M2-02", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-02-5:", "PlaygroundPage streams with Anthropic/Gemini assigned roles", "m2a"),
    TestEntry("T2-M2-02-F1", "M2-02", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-02-1:", "Blank API key edit preserves existing key", "m2a"),
    TestEntry("T2-M2-02-F2", "M2-02", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-02-2:", "ProviderForm surfaces localized error on upsert failure", "m2a"),
    TestEntry("T2-M2-02-F3", "M2-02", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-02-3:", "Model cap toggle preserves contextWindow", "m2a"),
    TestEntry("T2-M2-02-F4", "M2-02", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-02-4:", "Provider delete updates UI and clears role references", "m2a"),
    TestEntry("T2-M2-02-F5", "M2-02", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-02-5:", "Rapid zh-CN <-> en-US toggle on Settings Models tab", "m2a"),

    # -----------------------------------------------------------------------
    # M2-03: M2 DB Schema (`0003_m2.sql`, UUIDv7, soft delete) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-03-1", "M2-03", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_03_1_all_eight_m2_tables_and_llm_usage_columns_exist", "0003_m2.sql creates all 8 tables and llm_usage task columns", "m2b"),
    TestEntry("T1-M2-03-2", "M2-03", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_03_2_uuidv7_pks_and_timestamps_on_m2_entities", "UUIDv7 primary keys and created_at/updated_at on M2 entities", "m2b"),
    TestEntry("T1-M2-03-3", "M2-03", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_03_3_foreign_key_cascades_and_artifact_section_links", "FK cascades on knowledge_point_chunk and artifact_section", "m2b"),
    TestEntry("T1-M2-03-4", "M2-03", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_03_4_soft_delete_preserves_row_and_excludes_from_queries", "Soft delete sets deleted_at and excludes row from queries", "m2b"),
    TestEntry("T1-M2-03-5", "M2-03", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_03_5_llm_usage_links_task_id_and_task_step_id", "llm_usage stores task_id and task_step_id links", "m2b"),
    TestEntry("T2-M2-03-1", "M2-03", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_03_1_invalid_task_and_step_status_rejected_by_check_constraint", "CHECK constraint rejects invalid task and task_step statuses", "m2b"),
    TestEntry("T2-M2-03-2", "M2-03", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_03_2_self_referential_kp_prereq_rejected_by_check", "CHECK constraint rejects self-referential KP prerequisite", "m2b"),
    TestEntry("T2-M2-03-3", "M2-03", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_03_3_duplicate_task_step_key_within_task_rejected", "UNIQUE (task_id, step_key) rejects duplicate step keys", "m2b"),
    TestEntry("T2-M2-03-4", "M2-03", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_03_4_soft_deleted_artifact_and_kp_excluded_from_list_and_get", "Soft-deleted artifacts and KPs excluded from list/get/delete", "m2b"),
    TestEntry("T2-M2-03-5", "M2-03", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_03_5_missing_course_fk_on_knowledge_point_rejected", "Missing course_id FK rejected on knowledge_point", "m2b"),

    # -----------------------------------------------------------------------
    # M2-04: skill.yaml Loader & minijinja Templates (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-04-1", "M2-04", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_04_1_seed_builtin_skills_and_skill_list", "seed_builtin_skills and skill_list expose bilingual builtin skills", "m2b"),
    TestEntry("T1-M2-04-2", "M2-04", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_04_2_parse_and_validate_custom_skill_yaml", "parse_and_validate_skill_yaml parses valid YAML definition", "m2b"),
    TestEntry("T1-M2-04-3", "M2-04", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_04_3_minijinja_renders_shared_detail_partials_brief_standard_deep", "minijinja renders _shared/detail/{brief,standard,deep} in both languages", "m2b"),
    TestEntry("T1-M2-04-4", "M2-04", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_04_4_out_lang_resolution_param_settings_and_ui_fallback", "resolve_out_lang honors param -> settings.output_lang -> ui_lang", "m2b"),
    TestEntry("T1-M2-04-5", "M2-04", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_04_5_custom_prompt_and_stable_prefix_ordering_in_lecture_template", "custom_prompt injection and stable system prefix ordering", "m2b"),
    TestEntry("T2-M2-04-1", "M2-04", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_04_1_invalid_yaml_syntax_returns_skill_invalid", "Malformed YAML returns skill_invalid", "m2b"),
    TestEntry("T2-M2-04-2", "M2-04", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_04_2_missing_bilingual_name_or_empty_steps_rejected", "Missing bilingual name or empty steps rejected as skill_invalid", "m2b"),
    TestEntry("T2-M2-04-3", "M2-04", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_04_3_unsupported_out_lang_rejected_with_invalid_input", "Unsupported out_lang rejected with invalid_input", "m2b"),
    TestEntry("T2-M2-04-4", "M2-04", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_04_4_missing_template_name_returns_skill_invalid", "Missing minijinja template returns skill_invalid", "m2b"),
    TestEntry("T2-M2-04-5", "M2-04", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_04_5_disabled_or_unknown_skill_bundle_rejected", "Unknown or disabled skill returns skill_not_found/skill_invalid", "m2b"),

    # -----------------------------------------------------------------------
    # M2-05: Skill Step Executor & when Conditions (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-05-1", "M2-05", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_05_1_execute_retrieve_and_llm_steps_with_wiremock", "Executes retrieve and llm steps with wiremock", "m2b"),
    TestEntry("T1-M2-05-2", "M2-05", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_05_2_execute_map_and_reduce_steps_across_multiple_sections", "Executes map and reduce steps across multi-section material", "m2b"),
    TestEntry("T1-M2-05-3", "M2-05", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_05_3_execute_validate_step_with_knowledge_points_v1_schema", "Executes validate step against knowledge_points_v1 schema", "m2b"),
    TestEntry("T1-M2-05-4", "M2-05", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_05_4_execute_render_and_vision_steps_with_multimodal_wiremock", "Executes render and vision steps via multimodal wiremock", "m2b"),
    TestEntry("T1-M2-05-5", "M2-05", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_05_5_when_condition_evaluates_true_vs_skips_false_branch", "eval_when evaluates true vs false conditional branches", "m2b"),
    TestEntry("T2-M2-05-1", "M2-05", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_05_1_invalid_when_expression_returns_skill_invalid", "Invalid when expression returns skill_invalid", "m2b"),
    TestEntry("T2-M2-05-2", "M2-05", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_05_2_validate_step_rejects_bad_schema_with_json_invalid", "Validate step rejects bad JSON schema with json_invalid", "m2b"),
    TestEntry("T2-M2-05-3", "M2-05", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_05_3_vision_step_missing_image_file_returns_file_not_found", "Vision step missing image path returns file_not_found", "m2b"),
    TestEntry("T2-M2-05-4", "M2-05", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_05_4_llm_step_http_500_propagates_step_failure", "LLM step HTTP 500 propagates structured failure", "m2b"),
    TestEntry("T2-M2-05-5", "M2-05", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_05_5_render_step_missing_template_source_returns_skill_invalid", "Render step missing template/prompt returns skill_invalid", "m2b"),

    # -----------------------------------------------------------------------
    # M2-06: Built-in M2 Skills (extract-kp & lecture-notes) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-06-1", "M2-06", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_06_1_extract_kp_persists_kps_chunks_and_prereqs", "ks.learn.extract-kp persists KPs, chunk links, and prereq edges", "m2b"),
    TestEntry("T1-M2-06-2", "M2-06", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_06_2_lecture_notes_brief_skips_reasoner_fact_check", "ks.learn.lecture-notes brief skips reasoner fact-check step", "m2b"),
    TestEntry("T1-M2-06-3", "M2-06", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_06_3_lecture_notes_standard_runs_map_reduce_with_citations", "ks.learn.lecture-notes standard resolves inline [[cite:...]] citations", "m2b"),
    TestEntry("T1-M2-06-4", "M2-06", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_06_4_lecture_notes_deep_runs_reasoner_fact_check_step", "ks.learn.lecture-notes deep runs reasoner fact-check step", "m2b"),
    TestEntry("T1-M2-06-5", "M2-06", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_06_5_lecture_notes_en_us_and_zh_cn_out_lang_and_artifact_get", "ks.learn.lecture-notes generates zh-CN out_lang artifact cleanly", "m2b"),
    TestEntry("T2-M2-06-1", "M2-06", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_06_1_empty_material_without_chunks_fails_cleanly", "Empty material without sections/chunks fails cleanly", "m2b"),
    TestEntry("T2-M2-06-2", "M2-06", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_06_2_extract_kp_malformed_json_triggers_repair_and_validates", "extract-kp malformed JSON triggers repair loop and succeeds", "m2b"),
    TestEntry("T2-M2-06-3", "M2-06", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_06_3_invalid_detail_tier_rejected_with_invalid_input", "Invalid detail tier rejected with invalid_input", "m2b"),
    TestEntry("T2-M2-06-4", "M2-06", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_06_4_lecture_notes_without_citations_still_persists_valid_artifact", "Lecture notes without citations still persist valid artifact", "m2b"),
    TestEntry("T2-M2-06-5", "M2-06", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_06_5_unsupported_scope_or_missing_section_ids_rejected", "Unsupported scopeKind or missing section_ids rejected", "m2b"),

    # -----------------------------------------------------------------------
    # M2-07: Persistent Task Engine & Breakpoint Resume (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-07-1", "M2-07", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_07_1_task_checkpointing_persists_completed_steps_and_events", "Task engine checkpoints steps and emits TaskEvents", "m2b"),
    TestEntry("T1-M2-07-2", "M2-07", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_07_2_recover_interrupted_tasks_transitions_queued_running_to_paused", "recover_interrupted_tasks sets paused/task_interrupted and keeps completed steps", "m2b"),
    TestEntry("T1-M2-07-3", "M2-07", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_07_3_task_resume_skips_completed_steps_with_zero_duplicates", "task_resume skips completed steps with zero duplicate LLM calls", "m2b"),
    TestEntry("T1-M2-07-4", "M2-07", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_07_4_task_retry_failed_resets_failed_steps_and_completes", "task_retry_failed resets failed steps and completes", "m2b"),
    TestEntry("T1-M2-07-5", "M2-07", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_07_5_task_cancel_aborts_running_task_and_emits_cancelled", "task_cancel aborts running task and emits Cancelled event", "m2b"),
    TestEntry("T2-M2-07-1", "M2-07", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_07_1_crash_mid_multi_chapter_textbook_resumes_remaining_chapters", "Crash mid 10-chapter textbook resumes only remaining chapters", "m2b"),
    TestEntry("T2-M2-07-2", "M2-07", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_07_2_resume_on_completed_or_cancelled_task_returns_task_invalid_state", "Resuming completed or cancelled task returns task_invalid_state", "m2b"),
    TestEntry("T2-M2-07-3", "M2-07", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_07_3_retry_failed_on_non_failed_task_returns_task_invalid_state", "Retrying non-failed completed task returns task_invalid_state", "m2b"),
    TestEntry("T2-M2-07-4", "M2-07", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_07_4_unknown_task_id_returns_task_not_found", "Unknown task_id returns task_not_found", "m2b"),
    TestEntry("T2-M2-07-5", "M2-07", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_07_5_cancel_already_completed_task_is_idempotent_noop", "Cancelling completed task is idempotent and preserves Completed status", "m2b"),

    # -----------------------------------------------------------------------
    # M2-08: Pre-run Token/Cost Estimator & llm_usage Reconciliation (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-08-1", "M2-08", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_08_1_estimate_cost_scales_brief_standard_deep_monotonically", "Pre-run cost estimate scales monotonically brief < standard < deep", "m2b"),
    TestEntry("T1-M2-08-2", "M2-08", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_08_2_estimate_cost_deep_includes_reasoner_role_when_configured", "Deep cost estimate includes configured reasoner role", "m2b"),
    TestEntry("T1-M2-08-3", "M2-08", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_08_3_estimate_cost_deepseek_flag_and_extract_kp_batching", "DeepSeek pricing flag and extract-kp multi-batch estimation", "m2b"),
    TestEntry("T1-M2-08-4", "M2-08", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_08_4_task_execution_records_actual_usage_and_llm_usage_rows", "Task execution records actual tokens, CNY cost, and llm_usage rows", "m2b"),
    TestEntry("T1-M2-08-5", "M2-08", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_08_5_reconcile_estimated_vs_actual_tokens_on_task_view", "Reconciles estimated vs actual tokens on task and usage summary", "m2b"),
    TestEntry("T2-M2-08-1", "M2-08", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_08_1_zero_token_section_still_produces_finite_nonzero_estimate", "Zero-token section produces finite non-zero baseline estimate", "m2b"),
    TestEntry("T2-M2-08-2", "M2-08", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_08_2_huge_200p_multi_section_material_estimate_no_overflow", "200p multi-section deep estimate computes without overflow", "m2b"),
    TestEntry("T2-M2-08-3", "M2-08", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_08_3_missing_main_role_returns_role_not_configured", "Missing main role returns role_not_configured", "m2b"),
    TestEntry("T2-M2-08-4", "M2-08", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_08_4_non_deepseek_custom_provider_has_zero_cny_cost_and_tracks_tokens", "Non-DeepSeek custom provider tracks tokens with 0 CNY estimate", "m2b"),
    TestEntry("T2-M2-08-5", "M2-08", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_08_5_cancelled_task_preserves_partial_step_usage_without_double_count", "Task step usage matches llm_usage totals without double counting", "m2b"),

    # -----------------------------------------------------------------------
    # M2-09: KnowStar Doc Renderer (DocRenderer & CitationLink) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-09-1", "M2-09", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-09-1:", "DocRenderer renders GFM tables, lists, headings, and KaTeX", "m2c"),
    TestEntry("T1-M2-09-2", "M2-09", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-09-2:", "DocRenderer renders Mermaid diagrams into SVG", "m2c"),
    TestEntry("T1-M2-09-3", "M2-09", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-09-3:", "DocRenderer renders all 5 GitHub callout types", "m2c"),
    TestEntry("T1-M2-09-4", "M2-09", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-09-4:", "DocRenderer renders [[cite:...]] CitationLink with preview & click", "m2c"),
    TestEntry("T1-M2-09-5", "M2-09", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-09-5:", "DocRenderer renders fenced ks-question blocks", "m2c"),
    TestEntry("T2-M2-09-1", "M2-09", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-09-1:", "DocRenderer handles INVALID_MERMAID error gracefully", "m2c"),
    TestEntry("T2-M2-09-2", "M2-09", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-09-2:", "DocRenderer sanitizes XSS payloads and javascript: links", "m2c"),
    TestEntry("T2-M2-09-3", "M2-09", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-09-3:", "DocRenderer handles empty and unclosed fences safely", "m2c"),
    TestEntry("T2-M2-09-4", "M2-09", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-09-4:", "CitationLink renders unresolved missing chunkId safely", "m2c"),
    TestEntry("T2-M2-09-5", "M2-09", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-09-5:", "DocRenderer handles malformed ks-question blocks safely", "m2c"),

    # -----------------------------------------------------------------------
    # M2-10: Citation Jump & Reader Highlighting (6 T1 + 6 T2, FE + Rust)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-10-1", "M2-10", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-10-1:", "CitationLink navigates to /reader/:materialId?page=N&chunkId=...", "m2c"),
    TestEntry("T1-M2-10-2", "M2-10", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-10-2:", "PDF reader jumps to page and renders bbox highlight overlay", "m2c"),
    TestEntry("T1-M2-10-3", "M2-10", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-10-3:", "TextReader highlights cited passage via ?chunkId=", "m2c"),
    TestEntry("T1-M2-10-4", "M2-10", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-10-4:", "SlideViewer navigates to cited slide page via ?page=&chunkId=", "m2c"),
    TestEntry("T1-M2-10-5", "M2-10", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-10-5:", "Reader displays active citation banner and snippet", "m2c"),
    TestEntry("T1-M2-10-R1", "M2-10", 1, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t1_m2_10_chunks_resolve_and_artifact_citations", "Rust chunks_resolve and artifact_get citation resolution", "m2c"),
    TestEntry("T2-M2-10-1", "M2-10", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-10-1:", "Reader falls back gracefully on unknown chunkId", "m2c"),
    TestEntry("T2-M2-10-2", "M2-10", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-10-2:", "Reader falls back when chunks_resolve returns empty", "m2c"),
    TestEntry("T2-M2-10-3", "M2-10", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-10-3:", "Reader handles malformed bboxJson without crashing", "m2c"),
    TestEntry("T2-M2-10-4", "M2-10", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-10-4:", "Reader clamps out-of-bounds page param with chunkId", "m2c"),
    TestEntry("T2-M2-10-5", "M2-10", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-10-5:", "Reader resolves ?chunkId= without ?page= param", "m2c"),
    TestEntry("T2-M2-10-R1", "M2-10", 2, "full", "rust_e2e/tests/m2_tasks_skills_e2e.rs", "t2_m2_10_chunks_resolve_ignores_missing_and_deleted", "Rust chunks_resolve ignores missing/duplicate chunk IDs", "m2c"),

    # -----------------------------------------------------------------------
    # M2-11: Generation & Task Workspace UI (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-11-1", "M2-11", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-11-1:", "Generation UI renders 200p chapter selector, detail tiers, out_lang", "m2c"),
    TestEntry("T1-M2-11-2", "M2-11", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-11-2:", "Generation UI invokes skill_estimate_cost preview", "m2c"),
    TestEntry("T1-M2-11-3", "M2-11", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-11-3:", "TaskDrawer updates live progress from task://updated events", "m2c"),
    TestEntry("T1-M2-11-4", "M2-11", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-11-4:", "TaskDrawer supports resume/retry/cancel on interrupted tasks", "m2c"),
    TestEntry("T1-M2-11-5", "M2-11", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-11-5:", "Knowledge Points and Artifacts views display generated items", "m2c"),
    TestEntry("T2-M2-11-1", "M2-11", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-11-1:", "Soft-deleted artifacts excluded from Artifacts list", "m2c"),
    TestEntry("T2-M2-11-2", "M2-11", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-11-2:", "Empty course handles generation controls cleanly", "m2c"),
    TestEntry("T2-M2-11-3", "M2-11", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-11-3:", "task_start_skill role_not_configured error propagated cleanly", "m2c"),
    TestEntry("T2-M2-11-4", "M2-11", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-11-4:", "TaskDrawer handles empty task list cleanly", "m2c"),
    TestEntry("T2-M2-11-5", "M2-11", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-11-5:", "Generation & TaskDrawer labels localize in zh-CN and en-US", "m2c"),

    # -----------------------------------------------------------------------
    # M2-12: Markdown Export (.md cite rewrite + .zip images) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-12-1", "M2-12", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_12_1_markdown_export_rewrites_inline_citations_and_appends_references", "Markdown export rewrites [[cite:...]] to [p.N] and appends References", "m2d"),
    TestEntry("T1-M2-12-2", "M2-12", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_12_2_markdown_zip_bundles_images_and_validates_archive", "Markdown ZIP export bundles images and verifies ZipArchive", "m2d"),
    TestEntry("T1-M2-12-3", "M2-12", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_12_3_markdown_export_preserves_math_mermaid_and_callouts", "Markdown export preserves math, Mermaid, tables, and callouts", "m2d"),
    TestEntry("T1-M2-12-4", "M2-12", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_12_4_markdown_multi_artifact_bundle_export", "Markdown multi-artifact bundle export", "m2d"),
    TestEntry("T1-M2-12-5", "M2-12", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_12_5_markdown_export_exclude_citations_strips_ref_table", "include_citations=false omits References table", "m2d"),
    TestEntry("T2-M2-12-1", "M2-12", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_12_1_markdown_export_missing_bundled_image_handled_cleanly", "Missing image path handled cleanly during Markdown export", "m2d"),
    TestEntry("T2-M2-12-2", "M2-12", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_12_2_markdown_export_unlinked_or_deleted_citation_fallback", "Deleted/unlinked citation falls back gracefully", "m2d"),
    TestEntry("T2-M2-12-3", "M2-12", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_12_3_markdown_export_empty_artifact_content_and_unicode_filename", "Empty content and Unicode CJK filename export cleanly", "m2d"),
    TestEntry("T2-M2-12-4", "M2-12", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_12_4_markdown_export_zip_path_traversal_sanitized", "ZIP image path traversal sanitized", "m2d"),
    TestEntry("T2-M2-12-5", "M2-12", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_12_5_markdown_export_soft_deleted_artifact_rejected", "Soft-deleted artifact rejected from export", "m2d"),

    # -----------------------------------------------------------------------
    # M2-13: DOCX Export (pandoc + reference.docx + <m:oMath>) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-13-1", "M2-13", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_13_1_pandoc_and_reference_docx_asset_available", "pandoc and assets/reference.docx available", "m2d"),
    TestEntry("T1-M2-13-2", "M2-13", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_13_2_docx_export_emits_valid_zip_with_word_document_xml", "DOCX export produces valid ZIP with word/document.xml", "m2d"),
    TestEntry("T1-M2-13-3", "M2-13", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_13_3_docx_export_renders_native_word_omml_math", "DOCX export emits native Word <m:oMath> OMML equations", "m2d"),
    TestEntry("T1-M2-13-4", "M2-13", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_13_4_docx_export_preserves_preprocessed_github_callouts", "DOCX export preserves preprocessed GitHub callouts", "m2d"),
    TestEntry("T1-M2-13-5", "M2-13", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_13_5_docx_export_citation_labels_link_to_their_source", "DOCX page labels link to the matching reference bookmark", "m2d"),
    TestEntry("T2-M2-13-1", "M2-13", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_13_1_docx_export_cjk_plus_omml_mixed_paragraphs", "DOCX handles mixed CJK prose and OMML math", "m2d"),
    TestEntry("T2-M2-13-2", "M2-13", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_13_2_docx_export_missing_pandoc_yields_export_tool_missing", "Missing pandoc yields export_tool_missing", "m2d"),
    TestEntry("T2-M2-13-3", "M2-13", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_13_3_docx_export_empty_content_produces_valid_docx_archive", "Empty Markdown produces valid DOCX archive", "m2d"),
    TestEntry("T2-M2-13-4", "M2-13", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_13_4_docx_export_special_xml_chars_escaped", "Special XML characters escaped in word/document.xml", "m2d"),
    TestEntry("T2-M2-13-5", "M2-13", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_13_5_docx_export_unwritable_output_path_rejected", "Unwritable DOCX output path rejected cleanly", "m2d"),

    # -----------------------------------------------------------------------
    # M2-14: PDF Export (pandoc -> .typ -> typst compile + Noto CJK) (5 T1 + 5 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-14-1", "M2-14", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_14_1_typst_template_asset_and_binary_available", "Typst template asset and typst binary available", "m2d"),
    TestEntry("T1-M2-14-2", "M2-14", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_14_2_pandoc_to_typst_intermediate_preserves_structure", "pandoc -t typst intermediate preserves structure", "m2d"),
    TestEntry("T1-M2-14-3", "M2-14", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_14_3_typst_compile_produces_valid_pdf_bytes", "typst compile produces valid %PDF- bytes", "m2d"),
    TestEntry("T1-M2-14-4", "M2-14", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_14_4_pdf_export_cjk_and_noto_fonts_configured", "PDF export configures Noto CJK fonts cleanly", "m2d"),
    TestEntry("T1-M2-14-5", "M2-14", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_14_5_pdf_export_math_equations_and_callouts_compile", "PDF export compiles math equations and callouts", "m2d"),
    TestEntry("T2-M2-14-1", "M2-14", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_14_1_pdf_export_cjk_mixed_with_latex_math_boundary", "CJK mixed with LaTeX math and tables compiles cleanly", "m2d"),
    TestEntry("T2-M2-14-2", "M2-14", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_14_2_pdf_export_missing_typst_preserves_output_when_fallback_is_required", "When XeLaTeX needs a fallback and Typst is missing, return export_tool_missing and preserve the previous PDF", "m2d"),
    TestEntry("T2-M2-14-3", "M2-14", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_14_3_pdf_export_special_typst_characters_escaped", "Special Typst characters escaped safely", "m2d"),
    TestEntry("T2-M2-14-4", "M2-14", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_14_4_pdf_export_empty_document_compiles_cleanly", "Empty Typst document compiles to valid PDF", "m2d"),
    TestEntry("T2-M2-14-5", "M2-14", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_14_5_pdf_export_missing_pandoc_prevents_typ_generation", "Missing pandoc fails cleanly before Typst compile", "m2d"),

    # -----------------------------------------------------------------------
    # M2-15: Export Binary Discovery, Acquisition & UI (10 T1 + 10 T2)
    # -----------------------------------------------------------------------
    TestEntry("T1-M2-15-R1", "M2-15", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_15_1_export_check_tools_command_and_struct_registered", "export_check_tools and export_artifact commands & DTOs registered", "m2d"),
    TestEntry("T1-M2-15-R2", "M2-15", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_15_2_layered_discovery_prefers_resource_dir_then_settings_then_path", "Layered binary discovery resource_dir -> settings -> PATH", "m2d"),
    TestEntry("T1-M2-15-R3", "M2-15", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_15_3_fetch_export_bins_script_and_license_third_party_exist", "fetch-export-bins.* script and LICENSE-THIRD-PARTY.md present", "m2d"),
    TestEntry("T1-M2-15-R4", "M2-15", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_15_4_export_check_tools_detects_installed_binaries", "Detects installed pandoc and typst binaries", "m2d"),
    TestEntry("T1-M2-15-R5", "M2-15", 1, "full", "rust_e2e/tests/m2_export_e2e.rs", "t1_m2_15_5_export_artifact_supports_all_four_formats", "export_artifact supports markdown, markdown_zip, docx, pdf", "m2d"),
    TestEntry("T2-M2-15-R1", "M2-15", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_15_1_empty_path_returns_unavailable_without_panic", "Empty PATH reports unavailable without panic", "m2d"),
    TestEntry("T2-M2-15-R2", "M2-15", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_15_2_export_tool_missing_error_code_defined_in_error_rs", "export_tool_missing error code defined in error.rs", "m2d"),
    TestEntry("T2-M2-15-R3", "M2-15", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_15_3_invalid_export_format_rejected", "Invalid export format rejected", "m2d"),
    TestEntry("T2-M2-15-R4", "M2-15", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_15_4_settings_override_nonexistent_binary_falls_back_or_errors", "Nonexistent binary path override handled cleanly", "m2d"),
    TestEntry("T2-M2-15-R5", "M2-15", 2, "full", "rust_e2e/tests/m2_export_e2e.rs", "t2_m2_15_5_empty_artifact_ids_list_rejected", "Empty artifactIds list rejected", "m2d"),
    TestEntry("T1-M2-15-F1", "M2-15", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-15-1:", "ExportModal checks tool availability badges on open", "m2d"),
    TestEntry("T1-M2-15-F2", "M2-15", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-15-2:", "ExportModal exports Markdown (.md)", "m2d"),
    TestEntry("T1-M2-15-F3", "M2-15", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-15-3:", "ExportModal exports Markdown ZIP bundle", "m2d"),
    TestEntry("T1-M2-15-F4", "M2-15", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-15-4:", "ExportModal exports DOCX and PDF", "m2d"),
    TestEntry("T1-M2-15-F5", "M2-15", 1, "full", "frontend/m2_views.test.tsx", "T1-M2-15-5:", "ExportModal includeCitations toggle forwarded", "m2d"),
    TestEntry("T2-M2-15-F1", "M2-15", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-15-1:", "ExportModal missing pandoc guidance banner", "m2d"),
    TestEntry("T2-M2-15-F2", "M2-15", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-15-2:", "ExportModal missing typst guidance banner", "m2d"),
    TestEntry("T2-M2-15-F3", "M2-15", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-15-3:", "ExportModal surfaces localized export_tool_missing error", "m2d"),
    TestEntry("T2-M2-15-F4", "M2-15", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-15-4:", "ExportModal handles cancelled save dialog safely", "m2d"),
    TestEntry("T2-M2-15-F5", "M2-15", 2, "full", "frontend/m2_views.test.tsx", "T2-M2-15-5:", "ExportModal zh-CN localization", "m2d"),

    # -----------------------------------------------------------------------
    # Tier 3: Pairwise Cross-Feature M2 Combinations (15)
    # -----------------------------------------------------------------------
    TestEntry("T3-M2-01", "M2-01,M2-02", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_01_gateway_retry_and_anthropic_json_repair", "Gateway 429 retry + Anthropic JSON repair persists KPs", "m2"),
    TestEntry("T3-M2-02", "M2-03,M2-06,M2-11", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_02_schema_and_extract_kp_to_frontend", "0003_m2.sql + extract-kp hydrates Frontend KP list", "m2"),
    TestEntry("T3-M2-03", "M2-04,M2-06", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_03_cross_lang_template_and_custom_prompt", "en-US UI + zh-CN out_lang + custom_prompt lecture generation", "m2"),
    TestEntry("T3-M2-04", "M2-05,M2-06", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_04_when_condition_deep_reasoner_branch", "when conditional deep fact-check invokes Reasoner", "m2"),
    TestEntry("T3-M2-05", "M2-07,M2-08", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_05_task_checkpoint_and_cost_reconciliation", "Pre-run cost estimate vs actual llm_usage reconciliation", "m2"),
    TestEntry("T3-M2-06", "M2-06,M2-09", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_06_lecture_notes_to_doc_renderer", "Generated KnowStar Doc renders KaTeX, Mermaid, Callouts & ks-question", "m2"),
    TestEntry("T3-M2-07", "M2-09,M2-10", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_07_citation_resolve_to_reader_bbox", "Citation resolve navigates to PDF page with bbox highlight", "m2"),
    TestEntry("T3-M2-08", "M2-07,M2-11", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_08_task_recover_resume_to_task_drawer", "Interrupted task recovery + resume reflected in TaskDrawer", "m2"),
    TestEntry("T3-M2-09", "M2-06,M2-12", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_09_artifact_to_markdown_and_zip_export", "Artifact exported to clean .md and .zip image bundle", "m2"),
    TestEntry("T3-M2-10", "M2-09,M2-13", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_10_doc_to_docx_omml_export", "KnowStar Doc equations + callouts exported to DOCX with <m:oMath>", "m2"),
    TestEntry("T3-M2-11", "M2-09,M2-14", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_11_doc_to_typst_pdf_export", "KnowStar Doc compiled via Pandoc -> Typst -> valid %PDF-", "m2"),
    TestEntry("T3-M2-12", "M2-12,M2-15", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_12_export_check_tools_and_modal_warning", "Missing binary discovery surfaces ExportModal guidance", "m2"),
    TestEntry("T3-M2-13", "M2-03,M2-11", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_13_soft_delete_artifact_excluded_across_layers", "Soft-deleted artifact excluded across Rust DB and Frontend", "m2"),
    TestEntry("T3-M2-14", "M2-01,M2-07", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_14_gateway_failure_and_task_retry_failed", "Step HTTP 500 failure recovered via task_retry_failed", "m2"),
    TestEntry("T3-M2-15", "M2-02,M2-04,M2-08", 3, "full", "integration/test_m2_workflows.py", "test_t3_m2_15_anthropic_main_gemini_reasoner_cost_estimate", "Anthropic main + Gemini reasoner deep cost estimate", "m2"),
    TestEntry("T3-M2-16", "M2-01,M2-06,M2-12", 3, "full", "rust_e2e/tests/cross_layer_m2_m3_e2e.rs", "t3_m2_cross_gateway_extract_kp_and_lecture_export_md", "Cross-layer Rust gateway + extract-kp + lecture-notes -> MD/DOCX/PDF export", "m2"),

    # -----------------------------------------------------------------------
    # Tier 4: Real-World M2 Application Scenarios (6)
    # -----------------------------------------------------------------------
    TestEntry("T4-M2-01", "M2-03,M2-04,M2-05,M2-06,M2-07,M2-08,M2-09,M2-10,M2-11", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_01_200p_textbook_3tier_lecture_notes_and_citation_jump", "200-page textbook brief->standard->deep notes + citation jump", "m2"),
    TestEntry("T4-M2-02", "M2-01,M2-03,M2-04,M2-05,M2-06,M2-07,M2-08,M2-11", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_02_200p_textbook_crash_recovery_resume_zero_duplicates", "Crash mid 200-page textbook -> startup recover -> resume -> TaskDrawer", "m2"),
    TestEntry("T4-M2-03", "M2-01,M2-02,M2-04,M2-09,M2-12,M2-13,M2-14,M2-15", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_03_multi_provider_cross_lang_study_to_all_exports", "Anthropic + Gemini + en-US UI / zh-CN out_lang -> MD/ZIP/DOCX/PDF", "m2"),
    TestEntry("T4-M2-04", "M2-01,M2-07,M2-09,M2-10,M2-15", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_04_resilient_doc_pipeline_repair_429_missing_cite_and_mermaid", "Malformed JSON repair + 429 retry + missing chunkId + INVALID_MERMAID", "m2"),
    TestEntry("T4-M2-05", "M2-03,M2-07,M2-10,M2-11", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_05_selective_chapters_and_soft_delete_lifecycle", "Selective chapters (1,3,5) + soft-delete & citation integrity", "m2"),
    TestEntry("T4-M2-06", "M2-09,M2-12,M2-13,M2-14", 4, "full", "integration/test_m2_workflows.py", "test_t4_m2_06_bilingual_cjk_omml_callouts_across_md_docx_pdf", "Bilingual CJK + OMML + callouts across MD, DOCX, and Typst PDF", "m2"),
]
