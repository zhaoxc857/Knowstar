"""R1–R5 Research Hub E2E manifest entries (RH-01 .. RH-05)."""

from __future__ import annotations

from typing import List

try:
    from .manifest import TestEntry
except ImportError:
    from manifest import TestEntry


RESEARCH_TESTS: List[TestEntry] = [
    # -----------------------------------------------------------------------
    # RH-01: Migration 0009, Library/Project CRUD, Search & SSRF-Safe Downloader
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-01-1",
        "RH-01",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_01_1_migration_0009_v8_to_v9_and_library_project_crud",
        "Migration 0009 v8->v9, __research_library__ isolation, project/paper CRUD, soft-delete cascade & S2 key",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-01-2",
        "RH-01",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_01_2_multi_source_search_dedup_and_identifier_lookup",
        "Offline 4-provider search deduplication (arXiv/OpenAlex/S2/Crossref) and DOI/arXiv identifier import",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-01-1",
        "RH-01",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_01_1_search_429_partial_degradation_and_filter_sort",
        "Search partial degradation on HTTP 429/500, empty query guard, and year/OA filtering",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-01-2",
        "RH-01",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_01_2_ssrf_url_redirect_size_and_pdf_magic_guards",
        "SSRF URL/IPv4/IPv6/redirect blocking, 100MB size cap, %PDF- magic guard & __research_library__ ingestion",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # RH-02: BibTeX/RIS/APA/GB-T 7714, Zotero Mode A/B, Reading Skills & Notes
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-02-1",
        "RH-02",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_02_1_bibtex_ris_apa_gbt7714_parse_and_export",
        "BibTeX/RIS parsing and BibTeX/RIS/APA 7th/GB-T 7714-2015 citation formatting",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-02-2",
        "RH-02",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_02_2_zotero_mode_a_bib_and_mode_b_sqlite_snapshot_under_lock",
        "Zotero Mode A (.bib + Better BibTeX file) & Mode B (zotero.sqlite read-only snapshot under lock)",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-02-3",
        "RH-02",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_02_3_research_reading_skills_notes_and_tldr_persistence",
        "Research reading skills (quick-card/three-pass/bilingual-digest), tldr_json persistence & page notes export",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-02-1",
        "RH-02",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_02_1_zotero_and_bib_path_traversal_unc_and_malformed_guards",
        "Zotero/BibTeX UNC, drive-relative, path-traversal, non-PDF magic & malformed input guards",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # RH-03: Compare Matrix, Literature Review, Metadata-Only & Community Skills
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-03-1",
        "RH-03",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_03_1_compare_matrix_csv_literature_review_and_community_skills",
        "compare-matrix + CSV export, literature-review + community research skills & rag_search_materials isolation",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-03-1",
        "RH-03",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_03_1_compare_matrix_paper_count_and_metadata_only_tutor_isolation",
        "compare-matrix 2..=12 paper bounds, metadata-only allow_empty_materials & Tutor paper/project isolation",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # RH-04: Peer Review, Repro Checklist & Idea Spark
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-04-1",
        "RH-04",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_04_1_peer_review_repro_checklist_persistence_and_idea_spark",
        "peer-review + rebuttal Tutor session, repro-checklist JSON persistence & idea-spark with community addons",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-04-1",
        "RH-04",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_04_1_repro_checklist_markdown_fallback_and_quick_card_fallback",
        "Deterministic Markdown fallback persistence for repro-checklist and quick-card when JSON block absent",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # RH-05: Citation Graph Fetch, Caching & Offline Mode
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-05-1",
        "RH-05",
        1,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t1_rh_05_1_citation_graph_id_resolution_local_matching_and_4_statuses",
        "Citation graph ID resolution, 24h cache TTL, local paper matching, 4 statuses & 100% offline SQLite read",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-05-1",
        "RH-05",
        2,
        "rust",
        "rust_e2e/tests/research_e2e.rs",
        "t2_rh_05_1_citation_graph_force_refresh_and_partial_provider_failure",
        "Citation graph force_refresh bypasses TTL and falls back cleanly on S2 HTTP 429",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # Research Hub Cross-Stack Contracts (contracts/test_research_contracts.py)
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-01-C1",
        "RH-01",
        1,
        "contracts",
        "contracts/test_research_contracts.py",
        "test_t1_rh_01_migration_0009_and_skills_assets",
        "Migration 0009, db.rs v9, 8 research skills, 12 community skills, and 12 untouched builtins",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-01-C2",
        "RH-01",
        1,
        "contracts",
        "contracts/test_research_contracts.py",
        "test_t1_rh_02_ipc_dtos_locales_routes_and_artifact_preservation",
        "3-way parity for 29 research_* commands, DTOs, RunSkillCommandInput, TutorScopeType, locales & routes",
        milestone="research",
    ),
    # -----------------------------------------------------------------------
    # Research Hub Frontend E2E (frontend/research_views.test.tsx)
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-RH-01-FE-1",
        "RH-01",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-01-FE-1:",
        "ResearchPage search deduplication, S2 key popover, bookmark & OA PDF ingest progress",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-01-FE-2",
        "RH-01",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-01-FE-2:",
        "ResearchPage library filters, BibTeX/RIS/APA/GB-T 7714 export & project creation",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-02-FE-1",
        "RH-02",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-02-FE-1:",
        "PaperImportModal switches identifier, BibTeX/RIS, Zotero & local PDF tabs",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-02-FE-2",
        "RH-02",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-02-FE-2:",
        "MaterialReaderPage research SelectionActionMenu & PaperNotesPanel integration",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-03-FE-1",
        "RH-03",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-03-FE-1:",
        "ResearchProjectPage compare-matrix CSV export, literature review & repro checklist checkboxes",
        milestone="research",
    ),
    TestEntry(
        "T1-RH-05-FE-1",
        "RH-05",
        1,
        "frontend",
        "frontend/research_views.test.tsx",
        "T1-RH-05-FE-1:",
        "CitationGraphView filtering and recommended-node bookmark & OA PDF ingest",
        milestone="research",
    ),
    TestEntry(
        "T2-RH-01-FE-1",
        "RH-01",
        2,
        "frontend",
        "frontend/research_views.test.tsx",
        "T2-RH-01-FE-1:",
        "ResearchPage search error alert & SkillsPage excludes research skills from edit/delete",
        milestone="research",
    ),
]
