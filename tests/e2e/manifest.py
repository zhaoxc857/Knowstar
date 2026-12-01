"""Canonical E2E Test Manifest & Coverage Invariant Validator for KnowStar (Tiers 1–4)."""

from __future__ import annotations

from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Tuple


@dataclass(frozen=True)
class TestEntry:
    test_id: str
    feature: str
    tier: int  # 1, 2, 3, or 4
    mode: str  # baseline | m1_sidecar | m1_rust | m1_frontend | full
    file_rel: str
    symbol: str
    description: str


TESTS: List[TestEntry] = [
    # -----------------------------------------------------------------------
    # Tier 1: M0 Baseline Feature Coverage (M0-01 .. M0-13)
    # -----------------------------------------------------------------------
    TestEntry("T1-M0-01", "M0-01", 1, "baseline", "contracts/test_contracts.py", "test_m0_01_workspace_docs_and_governance", "Workspace, AGPL-3.0 LICENSE, READMEs, CONTRIBUTING, .gitignore"),
    TestEntry("T1-M0-02", "M0-02", 1, "baseline", "frontend/m0_baseline.test.tsx", "T1-M0-02:", "AppShell sidebar links and hash router navigation"),
    TestEntry("T1-M0-03", "M0-03", 1, "baseline", "frontend/m0_baseline.test.tsx", "T1-M0-03:", "Bilingual zh-CN <-> en-US and light <-> dark theme toggles"),
    TestEntry("T1-M0-04", "M0-04", 1, "baseline", "contracts/test_contracts.py", "test_m0_04_typed_ipc_and_rust_command_parity", "12 M0 commands parity across ipc.ts, commands.rs, lib.rs, error.rs"),
    TestEntry("T1-M0-05", "M0-05", 1, "baseline", "frontend/m0_baseline.test.tsx", "T1-M0-05:", "Settings (General/Models/About) and Playground streaming UI flow"),
    TestEntry("T1-M0-06", "M0-06", 1, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_06_sqlite_wal_fk_and_idempotent_migrations", "SQLite WAL, foreign_keys=ON, user_version>=1, idempotent migrations"),
    TestEntry("T1-M0-07", "M0-07", 1, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_07_memory_secret_store_crud_and_idempotent_delete", "MemoryStore CRUD and idempotent delete"),
    TestEntry("T1-M0-08", "M0-08", 1, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_08_and_t2_m0_01_02_wiremock_sse_utf8_crlf_errors_and_cancel", "wiremock SSE streaming, reasoning, usage, cancellation"),
    TestEntry("T1-M0-09", "M0-09", 1, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_09_settings_and_provider_caps_and_delete_cascade", "Settings roundtrip, provider upsert, user_edited caps preservation, cascade"),
    TestEntry("T1-M0-10", "M0-10", 1, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_10_live_sidecar_manager_ping", "Live SidecarManager::ping spawning ks_sidecar"),
    TestEntry("T1-M0-11", "M0-11", 1, "baseline", "contracts/test_contracts.py", "test_m0_11_tauri_config_capabilities_and_icons", "tauri.conf.json, tauri.release.conf.json, capabilities, icons"),
    TestEntry("T1-M0-12", "M0-12", 1, "baseline", "sidecar_e2e/test_sidecar_rpc.py", "test_m0_12_sidecar_ping_and_graceful_shutdown", "Sidecar stdio JSON-RPC ping and graceful shutdown"),
    TestEntry("T1-M0-13", "M0-13", 1, "baseline", "contracts/test_contracts.py", "test_m0_13_ci_and_release_workflows", "GitHub Actions ci.yml and release.yml structure & matrix"),

    # -----------------------------------------------------------------------
    # Tier 2: M0 Baseline Boundary & Corner Cases (6)
    # -----------------------------------------------------------------------
    TestEntry("T2-M0-01", "M0-08", 2, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_08_and_t2_m0_01_02_wiremock_sse_utf8_crlf_errors_and_cancel", "SSE chunk split mid-UTF-8 CJK char + CRLF + EOF without trailing newline"),
    TestEntry("T2-M0-02", "M0-08", 2, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_08_and_t2_m0_01_02_wiremock_sse_utf8_crlf_errors_and_cancel", "HTTP 401->auth and 500->http status error mapping"),
    TestEntry("T2-M0-03", "M0-09", 2, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_09_settings_and_provider_caps_and_delete_cascade", "Invalid uiLang rejected with invalid_input"),
    TestEntry("T2-M0-04", "M0-09", 2, "baseline", "rust_e2e/tests/m0_e2e.rs", "t1_m0_09_settings_and_provider_caps_and_delete_cascade", "Blank provider name / bad URL rejected; blank apiKey preserved"),
    TestEntry("T2-M0-05", "M0-12", 2, "baseline", "sidecar_e2e/test_sidecar_rpc.py", "test_m0_12_unknown_method_and_invalid_json_recovery", "Sidecar -32700, -32601, -32600 error resilience"),
    TestEntry("T2-M0-06", "M0-03", 2, "baseline", "frontend/m0_baseline.test.tsx", "T2-M0-06:", "useErrorText unknown error code fallback and empty message handling"),

    # -----------------------------------------------------------------------
    # Tier 1: M1 Feature Coverage (>=5 per M1-01 .. M1-12; 63 total)
    # -----------------------------------------------------------------------
    # M1-01 (6)
    TestEntry("T1-M1-01-1", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_1_import_valid_file_into_explicit_course", "Import valid file into explicit course with SHA-256 & events"),
    TestEntry("T1-M1-01-2", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_2_single_file_import_creates_implicit_course", "Single-file import creates implicit course"),
    TestEntry("T1-M1-01-3", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_3_duplicate_sha256_same_course_deduplicates", "Same-course duplicate SHA-256 deduplication"),
    TestEntry("T1-M1-01-4", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_4_duplicate_sha256_cross_course_reuses_cache", "Cross-course duplicate SHA-256 cache reuse"),
    TestEntry("T1-M1-01-5", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_5_material_list_and_get_detail", "material_list filtering and material_get detail"),
    TestEntry("T1-M1-01-6", "M1-01", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_01_6_material_delete_cascades_and_cleans_artifacts", "material_delete cascades DB rows and artifacts"),

    # M1-02 (6)
    TestEntry("T1-M1-02-1", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_1_parse_digital_pdf_doctree_and_progress", "Parse digital PDF into DocTree + progress notifications"),
    TestEntry("T1-M1-02-2", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_2_parse_pptx_speaker_notes_and_slide_render", "Parse PPTX with speaker notes and render_slides"),
    TestEntry("T1-M1-02-3", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_3_parse_docx_headings_bilingual_and_table", "Parse DOCX headings, bilingual paragraphs, and tables"),
    TestEntry("T1-M1-02-4", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_4_parse_epub_toc_and_chapters", "Parse EPUB TOC and XHTML chapters"),
    TestEntry("T1-M1-02-5", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_5_parse_markdown_headings_code_table_math", "Parse Markdown headings, tables, code, and LaTeX"),
    TestEntry("T1-M1-02-6", "M1-02", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_02_6_parse_txt_and_overall_fixture_pass_rate", "Parse TXT and >=95% overall fixture pass rate"),

    # M1-03 (5)
    TestEntry("T1-M1-03-1", "M1-03", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_03_1_legacy_ppt_without_soffice_returns_32010", "Absent soffice on .ppt -> -32010 legacy_format_needs_libreoffice"),
    TestEntry("T1-M1-03-2", "M1-03", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_03_2_legacy_doc_without_soffice_returns_32010", "Absent soffice on .doc -> -32010 legacy_format_needs_libreoffice"),
    TestEntry("T1-M1-03-3", "M1-03", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t1_m1_03_3_legacy_conversion_with_path_shimmed_soffice", "PATH-shimmed soffice converts .doc/.ppt into valid DocTree"),
    TestEntry("T1-M1-03-4", "M1-03", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_03_4_rust_import_maps_legacy_doc_without_soffice", "Rust material_import maps -32010 to AppError legacy_format_needs_libreoffice"),
    TestEntry("T1-M1-03-5", "M1-03", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-03-5:", "Frontend useErrorText renders localized LibreOffice guidance"),

    # M1-04 (5)
    TestEntry("T1-M1-04-1", "M1-04", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_04_1_ocr_english_image", "RapidOCR recognizes English PNG with bbox & confidence"),
    TestEntry("T1-M1-04-2", "M1-04", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_04_2_ocr_chinese_image", "RapidOCR recognizes Chinese PNG"),
    TestEntry("T1-M1-04-3", "M1-04", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_04_3_ocr_batch_preserves_page_indices", "RapidOCR batch preserves page numbers"),
    TestEntry("T1-M1-04-4", "M1-04", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_04_4_parse_scanned_pdf_triggers_ocr_auto", "Scanned PDF ocr=auto triggers RapidOCR"),
    TestEntry("T1-M1-04-5", "M1-04", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_04_5_parse_hybrid_pdf_preserves_native_and_ocrs_scan", "Hybrid PDF keeps page 1 native and OCRs page 2"),

    # M1-05 (5)
    TestEntry("T1-M1-05-1", "M1-05", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_05_1_direct_vision_when_main_has_vision_cap", "Direct vision routing when main has vision capability"),
    TestEntry("T1-M1-05-2", "M1-05", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_05_2_vision_role_bridge_when_main_lacks_vision", "Vision role bridge synthesis when main lacks vision"),
    TestEntry("T1-M1-05-3", "M1-05", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_05_3_ocr_only_fallback_when_no_vision_capable_model", "OCR-only fallback and visionSkippedReason when no vision model"),
    TestEntry("T1-M1-05-4", "M1-05", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_05_4_enable_vision_false_makes_zero_http_calls", "enableVision=false makes zero vision HTTP calls"),
    TestEntry("T1-M1-05-5", "M1-05", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-05-5:", "Frontend Reader handles visionSkippedReason warning notice"),

    # M1-06 (5)
    TestEntry("T1-M1-06-1", "M1-06", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_06_1_nested_headings_respect_section_boundaries", "Chunks respect heading/section boundaries"),
    TestEntry("T1-M1-06-2", "M1-06", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_06_2_long_section_splits_with_overlap", "Long section splits into ordered chunks with overlap"),
    TestEntry("T1-M1-06-3", "M1-06", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_06_3_pptx_slides_preserve_page_and_speaker_notes", "PPTX slides preserve exact slide page and speaker notes"),
    TestEntry("T1-M1-06-4", "M1-06", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_06_4_multipage_section_tracks_page_range_and_bbox", "Multi-page section preserves page_start..page_end & bbox"),
    TestEntry("T1-M1-06-5", "M1-06", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_06_5_cjk_mixed_token_budget", "CJK mixed text honors token budget"),

    # M1-07 (5)
    TestEntry("T1-M1-07-1", "M1-07", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_07_1_embed_english_1024_dim", "bge-m3 embeds English text to 1024-dim finite vector"),
    TestEntry("T1-M1-07-2", "M1-07", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_07_2_embed_chinese_1024_dim", "bge-m3 embeds Chinese text to 1024-dim finite vector"),
    TestEntry("T1-M1-07-3", "M1-07", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_07_3_embed_batch_preserves_order_and_count", "Batch embedding preserves order across batch_size"),
    TestEntry("T1-M1-07-4", "M1-07", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_07_4_semantic_similarity_ranking", "Semantic cosine similarity higher for related text"),
    TestEntry("T1-M1-07-5", "M1-07", 1, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t1_m1_07_5_cross_lingual_en_zh_alignment", "Cross-lingual EN-ZH similarity alignment"),

    # M1-08 (5)
    TestEntry("T1-M1-08-1", "M1-08", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_08_1_migration_0002_advances_version_and_is_idempotent", "0002_m1.sql advances user_version and is idempotent"),
    TestEntry("T1-M1-08-2", "M1-08", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_08_2_all_m1_tables_and_virtual_tables_exist", "All 8 M1 tables and virtual tables created"),
    TestEntry("T1-M1-08-3", "M1-08", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_08_3_material_delete_cascades_children", "Deleting material cascades child sections/chunks"),
    TestEntry("T1-M1-08-4", "M1-08", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_08_4_fts5_trigram_matches_en_and_zh", "FTS5 trigram matches Chinese >=3-char phrases"),
    TestEntry("T1-M1-08-5", "M1-08", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_08_5_vec0_knn_returns_nearest_chunk", "sqlite-vec vec0 KNN returns nearest chunk"),

    # M1-09 (5)
    TestEntry("T1-M1-09-1", "M1-09", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_09_1_keyword_and_semantic_returns_exact_page_citation", "Hybrid search returns page-anchored SearchHit"),
    TestEntry("T1-M1-09-2", "M1-09", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_09_2_chinese_semantic_and_keyword_hit", "Chinese semantic + keyword retrieval"),
    TestEntry("T1-M1-09-3", "M1-09", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_09_3_course_scoped_search_excludes_other_courses", "Course-scoped rag_search excludes other courses"),
    TestEntry("T1-M1-09-4", "M1-09", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_09_4_material_and_plan_scoped_search", "Material- and plan-scoped rag_search"),
    TestEntry("T1-M1-09-5", "M1-09", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_09_5_rrf_score_monotonic_and_limit_honored", "RRF score descending order and limit honored"),

    # M1-10 (5)
    TestEntry("T1-M1-10-1", "M1-10", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_10_1_course_crud_roundtrip", "Course CRUD IPC logic"),
    TestEntry("T1-M1-10-2", "M1-10", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_10_2_course_promote_and_material_move", "course_promote and material_move_to_course"),
    TestEntry("T1-M1-10-3", "M1-10", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_10_3_study_plan_crud", "Study plan upsert, list, delete"),
    TestEntry("T1-M1-10-4", "M1-10", 1, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t1_m1_10_4_material_read_bytes_returns_exact_file", "material_read_bytes exact content"),
    TestEntry("T1-M1-10-5", "M1-10", 1, "m1_rust", "contracts/test_contracts.py", "test_m1_10_rust_commands_and_error_codes_parity", "16 M1 commands & 9 M1 error codes cross-stack parity"),

    # M1-11 (5)
    TestEntry("T1-M1-11-1", "M1-11", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-11-1:", "PDF reader view & material_read_bytes"),
    TestEntry("T1-M1-11-2", "M1-11", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-11-2:", "PPTX slide viewer, thumbnails, speaker notes"),
    TestEntry("T1-M1-11-3", "M1-11", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-11-3:", "Structured MD/DOCX/EPUB/TXT reader"),
    TestEntry("T1-M1-11-4", "M1-11", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-11-4:", "Citation jump-to-page navigation"),
    TestEntry("T1-M1-11-5", "M1-11", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-11-5:", "Reader warnings and localized error states"),

    # M1-12 (6)
    TestEntry("T1-M1-12-1", "M1-12", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-12-1:", "Courses view lists explicit courses"),
    TestEntry("T1-M1-12-2", "M1-12", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-12-2:", "Single-File mode displays implicit materials"),
    TestEntry("T1-M1-12-3", "M1-12", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-12-3:", "Move to Course action in Single-File mode"),
    TestEntry("T1-M1-12-4", "M1-12", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-12-4:", "Study Plans view renders plans, goal, deadline"),
    TestEntry("T1-M1-12-5", "M1-12", 1, "m1_frontend", "frontend/m1_views.test.tsx", "T1-M1-12-5:", "In-view hybrid search bar"),
    TestEntry("T1-M1-12-6", "M1-12", 1, "m1_frontend", "contracts/test_contracts.py", "test_m1_10_12_frontend_ipc_and_i18n_parity", "zh-CN <-> en-US M1 i18n key & placeholder parity"),

    # -----------------------------------------------------------------------
    # Tier 2: M1 Boundary & Error Cases (>=5 per M1-01 .. M1-12; 61 total)
    # -----------------------------------------------------------------------
    # M1-01 (5)
    TestEntry("T2-M1-01-1", "M1-01", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_01_1_missing_source_path_returns_file_not_found", "Missing source path -> file_not_found"),
    TestEntry("T2-M1-01-2", "M1-01", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_01_2_zero_byte_pdf_fails_cleanly_without_ready_orphan", "Zero-byte PDF fails cleanly with no ready orphan"),
    TestEntry("T2-M1-01-3", "M1-01", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_01_3_unsupported_extension_rejected", "Unsupported extension -> unsupported_format"),
    TestEntry("T2-M1-01-4", "M1-01", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_01_4_unicode_cjk_spaces_and_parentheses_path", "Unicode CJK path with spaces & parentheses"),
    TestEntry("T2-M1-01-5", "M1-01", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_01_5_failed_import_is_not_treated_as_dedup_cache_hit", "Failed prior import not treated as dedup cache hit"),

    # M1-02 (6)
    TestEntry("T2-M1-02-1", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_1_corrupt_truncated_pdf_resilience", "Corrupt truncated PDF error resilience"),
    TestEntry("T2-M1-02-2", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_2_zero_byte_pdf_and_missing_file", "Zero-byte PDF and missing file"),
    TestEntry("T2-M1-02-3", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_3_corrupt_zip_office_and_epub", "Corrupt ZIP disguised as docx/pptx/epub"),
    TestEntry("T2-M1-02-4", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_4_pptx_blank_and_no_notes_slides", "PPTX with 0 notes and blank/shape-only slides"),
    TestEntry("T2-M1-02-5", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_5_txt_bom_crlf_and_latin1_fallback", "TXT UTF-8 BOM, CRLF, and Latin-1 fallback"),
    TestEntry("T2-M1-02-6", "M1-02", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_02_6_epub_without_toc_falls_back_to_spine", "EPUB missing TOC falls back to spine"),

    # M1-03 (5)
    TestEntry("T2-M1-03-1", "M1-03", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_03_1_uppercase_ppt_and_doc_trigger_legacy_handling", "Uppercase .PPT/.DOC trigger -32010 legacy handling"),
    TestEntry("T2-M1-03-2", "M1-03", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_03_2_rtf_disguised_as_doc_without_soffice", "RTF disguised as .doc triggers -32010 cleanly"),
    TestEntry("T2-M1-03-3", "M1-03", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_03_3_soffice_nonzero_exit_returns_structured_error", "Failing soffice exits cleanly with structured error"),
    TestEntry("T2-M1-03-4", "M1-03", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_parse.py", "test_t2_m1_03_4_soffice_timeout_returns_structured_error", "Hung soffice bounded by timeout"),
    TestEntry("T2-M1-03-5", "M1-03", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-03-5:", "Distinct UI error message vs parse_failed"),

    # M1-04 (5)
    TestEntry("T2-M1-04-1", "M1-04", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_04_1_ocr_blank_image_returns_empty", "Blank white PNG returns empty OCR text"),
    TestEntry("T2-M1-04-2", "M1-04", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_04_2_ocr_missing_image_path_returns_error", "Missing image path returns structured error"),
    TestEntry("T2-M1-04-3", "M1-04", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_04_3_ocr_corrupt_png_returns_error", "Corrupt PNG returns structured error"),
    TestEntry("T2-M1-04-4", "M1-04", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_04_4_parse_ocr_off_skips_ocr_on_scanned_pdf", "ocr=off skips RapidOCR on scanned PDF"),
    TestEntry("T2-M1-04-5", "M1-04", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_04_5_parse_ocr_force_runs_ocr_on_digital_pdf", "ocr=force runs OCR on digital PDF"),

    # M1-05 (5)
    TestEntry("T2-M1-05-1", "M1-05", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_05_1_missing_api_key_falls_back_gracefully", "Missing vision API key falls back to OCR-only"),
    TestEntry("T2-M1-05-2", "M1-05", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_05_2_http_500_from_vision_endpoint_does_not_fail_import", "Vision HTTP 500 does not fail import"),
    TestEntry("T2-M1-05-3", "M1-05", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_05_3_zero_images_makes_zero_vision_calls_and_no_false_warning", "Zero images makes 0 vision calls & no false warning"),
    TestEntry("T2-M1-05-4", "M1-05", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_05_4_more_than_10_images_processed_cleanly", ">10 images processed cleanly without deadlock"),
    TestEntry("T2-M1-05-5", "M1-05", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_05_5_dedup_reimport_skips_second_vision_call", "Dedup re-import skips second vision API call"),

    # M1-06 (5)
    TestEntry("T2-M1-06-1", "M1-06", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_06_1_empty_doctree_produces_zero_chunks", "Empty DocTree produces 0 chunks"),
    TestEntry("T2-M1-06-2", "M1-06", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_06_2_giant_unpunctuated_token_splits_safely", "Giant unpunctuated token splits safely"),
    TestEntry("T2-M1-06-3", "M1-06", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_06_3_short_one_sentence_section_not_dropped", "Short 1-sentence section preserved"),
    TestEntry("T2-M1-06-4", "M1-06", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_06_4_multibyte_utf8_emoji_latex_boundary_safe", "Multibyte UTF-8/emoji/LaTeX char-boundary safe"),
    TestEntry("T2-M1-06-5", "M1-06", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_06_5_deeply_nested_section_tree_preserves_leaf_and_ord", "Deeply nested section tree preserves leaf & ord"),

    # M1-07 (5)
    TestEntry("T2-M1-07-1", "M1-07", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_07_1_empty_list_returns_empty", "Empty texts=[] returns empty embeddings"),
    TestEntry("T2-M1-07-2", "M1-07", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_07_2_whitespace_and_empty_string_finite", "Empty/whitespace string returns finite 1024-dim vector"),
    TestEntry("T2-M1-07-3", "M1-07", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_07_3_long_text_truncation", ">3000-word text truncates cleanly"),
    TestEntry("T2-M1-07-4", "M1-07", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_07_4_batch_size_invariance", "batch_size=1 vs 8 numerical consistency"),
    TestEntry("T2-M1-07-5", "M1-07", 2, "m1_sidecar", "sidecar_e2e/test_sidecar_ocr_embed.py", "test_t2_m1_07_5_special_chars_control_emoji_latex", "Special chars, control chars, emoji, LaTeX"),

    # M1-08 (5)
    TestEntry("T2-M1-08-1", "M1-08", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_08_1_wrong_vector_dimension_rejected", "Wrong embedding dim rejected by vec0"),
    TestEntry("T2-M1-08-2", "M1-08", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_08_2_missing_course_fk_rejected", "Missing course_id FK rejected"),
    TestEntry("T2-M1-08-3", "M1-08", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_08_3_wal_concurrent_read_during_write_no_busy", "WAL concurrent read during write tx"),
    TestEntry("T2-M1-08-4", "M1-08", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_08_4_deleted_entities_excluded_from_queries", "Deleted courses/materials excluded from queries"),
    TestEntry("T2-M1-08-5", "M1-08", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_08_5_fts5_special_characters_escaped_safely", "FTS5 special chars safely escaped"),

    # M1-09 (5)
    TestEntry("T2-M1-09-1", "M1-09", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_09_1_empty_whitespace_query_safe", "Empty/whitespace query handled cleanly"),
    TestEntry("T2-M1-09-2", "M1-09", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_09_2_short_sub3char_query_still_finds_hits", "<3-char EN/CJK query still retrieves hits"),
    TestEntry("T2-M1-09-3", "M1-09", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_09_3_limit_bounds_0_1_and_large", "limit=0, 1, and large bounds"),
    TestEntry("T2-M1-09-4", "M1-09", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_09_4_empty_or_unknown_scope_deterministic", "Empty course scope deterministic []"),
    TestEntry("T2-M1-09-5", "M1-09", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_09_5_sql_injection_payload_safe", "SQL injection payload safely parameterized"),

    # M1-10 (5)
    TestEntry("T2-M1-10-1", "M1-10", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_10_1_blank_course_title_rejected", "Blank course title -> invalid_input"),
    TestEntry("T2-M1-10-2", "M1-10", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_10_2_unknown_uuids_return_not_found", "Unknown UUIDs -> *_not_found"),
    TestEntry("T2-M1-10-3", "M1-10", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_10_3_course_promote_validation_boundaries", "course_promote validation boundaries (blank title, missing/deleted course)"),
    TestEntry("T2-M1-10-4", "M1-10", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_10_4_read_slide_image_out_of_range_rejected", "Slide image out-of-range rejected"),
    TestEntry("T2-M1-10-5", "M1-10", 2, "m1_rust", "rust_e2e/tests/m1_e2e.rs", "t2_m1_10_5_plan_upsert_with_unknown_material_rejected", "plan_upsert unknown materialId rejected"),

    # M1-11 (5)
    TestEntry("T2-M1-11-1", "M1-11", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-11-1:", "Missing material ID error state in reader"),
    TestEntry("T2-M1-11-2", "M1-11", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-11-2:", "Failed parseStatus material state in reader"),
    TestEntry("T2-M1-11-3", "M1-11", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-11-3:", "Out-of-bounds citation page clamped safely"),
    TestEntry("T2-M1-11-4", "M1-11", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-11-4:", "Empty slideImages fallback in PPTX reader"),
    TestEntry("T2-M1-11-5", "M1-11", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-11-5:", "Empty sections outline handling"),

    # M1-12 (5)
    TestEntry("T2-M1-12-1", "M1-12", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-12-1:", "Empty states on Courses/Single-File/Plans"),
    TestEntry("T2-M1-12-2", "M1-12", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-12-2:", "Course deletion updates list safely"),
    TestEntry("T2-M1-12-3", "M1-12", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-12-3:", "Single-File view with zero explicit courses"),
    TestEntry("T2-M1-12-4", "M1-12", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-12-4:", "Study plan past deadline & null goal"),
    TestEntry("T2-M1-12-5", "M1-12", 2, "m1_frontend", "frontend/m1_views.test.tsx", "T2-M1-12-5:", "Rapid zh-CN <-> en-US toggle across M1 views"),

    # -----------------------------------------------------------------------
    # Tier 3: Pairwise Cross-Feature Scenarios (15)
    # -----------------------------------------------------------------------
    TestEntry("T3-01", "M1-02,M1-06,M1-07,M1-08,M1-09,M1-11", 3, "full", "integration/test_cross_layer_workflows.py", "test_t3_01_full_import_to_search_and_citation_page", "Full import -> parse -> embed -> search -> citation page"),
    TestEntry("T3-02", "M1-02,M1-04,M1-07", 3, "m1_sidecar", "integration/test_cross_layer_workflows.py", "test_t3_02_scanned_pdf_ocr_to_embed_retrieval", "Scanned PDF -> RapidOCR -> bge-m3 alignment"),
    TestEntry("T3-03", "M1-01,M1-10,M1-12,M1-09", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_03_single_file_promote_and_scoped_search", "Single-file -> promote -> course-scoped search"),
    TestEntry("T3-04", "M1-01,M1-12,M1-08,M1-09", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_04_single_file_move_to_explicit_course", "Single-file -> move to course -> scope shift"),
    TestEntry("T3-05", "M1-01,M1-05,M0-08", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_05_sha256_dedup_prevents_duplicate_vision_calls", "SHA-256 dedup + Vision Bridge cost control"),
    TestEntry("T3-06", "M0-09,M1-05,M1-11,M0-03", 3, "full", "integration/test_cross_layer_workflows.py", "test_t3_06_no_vision_model_ocr_fallback_and_warning", "No vision model -> OCR fallback + localized warning"),
    TestEntry("T3-07", "M1-02", 3, "m1_sidecar", "integration/test_cross_layer_workflows.py", "test_t3_07_pptx_speaker_notes_search_and_slide_image", "PPTX speaker notes -> slide image extraction"),
    TestEntry("T3-08", "M1-01,M1-12,M1-09", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_08_cross_course_study_plan_scoped_search", "Cross-course Study Plan scoped search"),
    TestEntry("T3-09", "M1-03,M0-10,M0-03,M1-12", 3, "full", "integration/test_cross_layer_workflows.py", "test_t3_09_legacy_doc_error_propagation_end_to_end", "Legacy .doc error propagation across layers"),
    TestEntry("T3-10", "M0-06,M1-08,M1-01,M1-09", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_10_delete_material_cascades_plan_and_search", "material_delete cascades search & plan links"),
    TestEntry("T3-11", "M0-02,M0-03,M1-12,M1-11", 3, "m1_frontend", "integration/test_cross_layer_workflows.py", "test_t3_11_bilingual_and_dark_theme_persistence_across_m1_views", "Bilingual & theme persistence across M1 routes"),
    TestEntry("T3-12", "M0-08,M0-09,M1-05", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_12_model_caps_override_enables_direct_vision", "Model caps override enables direct vision"),
    TestEntry("T3-13", "M1-02,M1-07", 3, "m1_sidecar", "integration/test_cross_layer_workflows.py", "test_t3_13_cross_format_bilingual_retrieval_en_zh", "Cross-format bilingual EN-ZH retrieval"),
    TestEntry("T3-14", "M0-10,M1-02,M1-04", 3, "m1_sidecar", "integration/test_cross_layer_workflows.py", "test_t3_14_sidecar_restart_recovery_between_parses", "Sidecar crash recovery between parses"),
    TestEntry("T3-15", "M0-04,M1-10,M0-05", 3, "m1_rust", "integration/test_cross_layer_workflows.py", "test_t3_15_m0_playground_and_m1_import_db_coexistence", "M0 Playground + M1 DB schema coexistence"),

    # -----------------------------------------------------------------------
    # Tier 4: Real-World Multi-Format Study Workflows (6)
    # -----------------------------------------------------------------------
    TestEntry("T4-01", "M1-01,M1-02,M1-06,M1-07,M1-08,M1-09,M1-11,M1-12", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_01_cs_algorithms_course_multi_format_workflow", "CS/Algorithms course (PDF + PPTX + MD)"),
    TestEntry("T4-02", "M1-01,M1-02,M1-04,M1-05,M1-06,M1-07,M1-09,M1-11", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_02_stem_linear_algebra_scanned_plus_digital_vision_workflow", "STEM scanned handout + digital textbook + Vision Bridge"),
    TestEntry("T4-03", "M1-01,M1-02,M1-06,M1-08,M1-09,M1-11,M1-12", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_03_humanities_seminar_epub_plus_docx_syllabus", "Humanities EPUB monograph + DOCX syllabus + Single-File Move"),
    TestEntry("T4-04", "M1-01,M1-08,M1-09,M1-10,M1-12", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_04_final_exam_cross_course_study_plan_workflow", "Final exam cross-course Study Plan workflow"),
    TestEntry("T4-05", "M1-01,M1-02,M1-04,M1-05,M1-07,M1-09,M1-12", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_05_offline_zero_key_single_file_local_ocr_and_embed", "Offline zero-API-key single-file local OCR + embed"),
    TestEntry("T4-06", "M0-03,M1-01,M1-03,M1-10,M1-11,M1-12", 4, "full", "integration/test_cross_layer_workflows.py", "test_t4_06_bilingual_switch_legacy_doc_guidance_and_shim_conversion", "Bilingual switch, legacy .doc guidance & shimmed conversion"),
]

M0_FEATURES = [f"M0-{i:02d}" for i in range(1, 14)]
M1_FEATURES = [f"M1-{i:02d}" for i in range(1, 13)]


def validate_manifest(e2e_root: Path | None = None) -> Tuple[bool, List[str], Dict[str, int]]:
    """Validate coverage minimums and confirm every registered entry maps to a real test symbol on disk."""
    root = e2e_root or Path(__file__).resolve().parent
    errors: List[str] = []

    seen_ids: set[str] = set()
    for entry in TESTS:
        if entry.test_id in seen_ids:
            errors.append(f"Duplicate test_id: {entry.test_id}")
        seen_ids.add(entry.test_id)

        target_file = root / entry.file_rel
        if not target_file.is_file():
            errors.append(f"Missing test file for {entry.test_id}: {target_file}")
        else:
            content = target_file.read_text(encoding="utf-8")
            if entry.symbol not in content:
                errors.append(f"Symbol '{entry.symbol}' for {entry.test_id} not found in {entry.file_rel}")

    t1_by_feat = Counter(e.feature for e in TESTS if e.tier == 1)
    t2_by_feat = Counter(e.feature for e in TESTS if e.tier == 2)
    t3_count = sum(1 for e in TESTS if e.tier == 3)
    t4_count = sum(1 for e in TESTS if e.tier == 4)
    m0_t2_count = sum(1 for e in TESTS if e.tier == 2 and e.feature.startswith("M0-"))

    for feat in M0_FEATURES:
        if t1_by_feat[feat] < 1:
            errors.append(f"M0 feature {feat} has 0 Tier 1 tests")
    if m0_t2_count < 6:
        errors.append(f"M0 Tier 2 tests {m0_t2_count} < 6")

    for feat in M1_FEATURES:
        if t1_by_feat[feat] < 5:
            errors.append(f"M1 feature {feat} has {t1_by_feat[feat]} Tier 1 tests (< 5)")
        if t2_by_feat[feat] < 5:
            errors.append(f"M1 feature {feat} has {t2_by_feat[feat]} Tier 2 tests (< 5)")

    if t3_count < 12:
        errors.append(f"Tier 3 count {t3_count} < 12")
    if t4_count < 5:
        errors.append(f"Tier 4 count {t4_count} < 5")
    if len(TESTS) < 138:
        errors.append(f"Total test count {len(TESTS)} < 138")

    summary = {
        "total": len(TESTS),
        "tier1": sum(1 for e in TESTS if e.tier == 1),
        "tier2": sum(1 for e in TESTS if e.tier == 2),
        "tier3": t3_count,
        "tier4": t4_count,
        "m1_tier1": sum(1 for e in TESTS if e.tier == 1 and e.feature.startswith("M1-")),
        "m1_tier2": sum(1 for e in TESTS if e.tier == 2 and e.feature.startswith("M1-")),
    }
    return len(errors) == 0, errors, summary


if __name__ == "__main__":
    ok, errs, stats = validate_manifest()
    print(f"Manifest stats: {stats}")
    if not ok:
        for e in errs:
            print(f"ERROR: {e}")
        raise SystemExit(1)
    print("Manifest validation PASSED")
