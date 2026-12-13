"""Static cross-stack contract tests for R1–R5 Research Hub.

All file reads occur inside test functions so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import re

import pytest

try:
    from .test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _read_rust_path_text,
        _resolve_commands_path,
        _strip_rust_comments,
    )
    from .test_m2_contracts import _find_builtin_skills
    from .test_m5_contracts import EXPECTED_BUILTIN_SLUGS
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _read_rust_path_text,
        _resolve_commands_path,
        _strip_rust_comments,
    )
    from test_m2_contracts import _find_builtin_skills
    from test_m5_contracts import EXPECTED_BUILTIN_SLUGS

RESEARCH_COMMANDS = (
    "research_project_list",
    "research_project_upsert",
    "research_project_delete",
    "research_project_add_paper",
    "research_project_remove_paper",
    "research_paper_list",
    "research_paper_get",
    "research_paper_get_by_material",
    "research_paper_create",
    "research_paper_update",
    "research_paper_delete",
    "research_paper_link_material",
    "research_paper_search",
    "research_paper_ingest_pdf",
    "research_paper_import_local_pdf",
    "research_paper_import_by_identifier",
    "research_paper_import_bib",
    "research_zotero_scan_import",
    "research_citations_export",
    "research_note_list",
    "research_note_upsert",
    "research_note_delete",
    "research_note_export_md",
    "research_citation_graph_get",
    "research_citation_graph_fetch",
    "research_artifacts_list",
    "research_compare_matrix_export_csv",
    "research_s2_key_status",
    "research_s2_key_set",
)

RESEARCH_DTOS = (
    "ResearchProjectView",
    "ResearchProjectInput",
    "PaperSearchResult",
    "PaperSearchInput",
    "ProviderSearchStatus",
    "PaperSearchResponse",
    "PaperView",
    "PaperListFilter",
    "PaperListResponse",
    "PaperCreateInput",
    "PaperUpdateInput",
    "PaperNoteView",
    "PaperNoteUpsertInput",
    "CitationExportInput",
    "CitationExportResult",
    "BibImportInput",
    "ZoteroScanInput",
    "BatchPaperImportResult",
    "CitationGraphNode",
    "CitationGraphEdge",
    "CitationGraphViewData",
    "CitationGraphFetchInput",
    "S2ApiKeyStatus",
    "PaperTldrCard",
    "ReproChecklistItem",
)

EXPECTED_RESEARCH_SLUGS = {
    "ks.research.quick-card",
    "ks.research.three-pass",
    "ks.research.bilingual-digest",
    "ks.research.compare-matrix",
    "ks.research.literature-review",
    "ks.research.peer-review",
    "ks.research.repro-checklist",
    "ks.research.idea-spark",
}

EXPECTED_ARTIFACT_SUMMARY_FIELDS = {
    "id",
    "courseId",
    "materialId",
    "planId",
    "taskId",
    "skillId",
    "stage",
    "outputType",
    "title",
    "outLang",
    "detailTier",
    "createdAt",
    "updatedAt",
}

RESEARCH_ERROR_CODES = (
    "research_project_not_found",
    "paper_not_found",
    "paper_note_not_found",
    "ssrf_blocked",
    "download_too_large",
    "invalid_pdf",
    "bibtex_parse_failed",
    "zotero_import_failed",
)


@pytest.mark.research
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_rh_01_migration_0009_and_skills_assets() -> None:
    """Verify 0009_research_hub.sql, db.rs v9, 8 research skills, 12 community skills, and 12 untouched builtins."""
    mig_path = SRC_TAURI / "migrations" / "0009_research_hub.sql"
    assert mig_path.is_file(), f"Missing Research Hub migration: {mig_path}"
    sql_norm = " ".join(mig_path.read_text(encoding="utf-8").lower().split())
    for tbl in (
        "research_project",
        "paper",
        "research_project_paper",
        "paper_citation_edge",
        "paper_note",
    ):
        assert f"create table if not exists {tbl}" in sql_norm, f"0009 missing table {tbl}"

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0009_research_hub.sql" in db_rs and (
        re.search(r"version:\s*9\b", db_rs) or "(9," in db_rs
    ), (
        "db.rs must register migration version 9 (0009_research_hub.sql)"
    )

    # 8 research skills on disk + research_registry.rs
    research_dir = REPO_ROOT / "skills" / "research"
    assert research_dir.is_dir(), f"Missing skills/research directory: {research_dir}"
    found_slugs: set[str] = set()
    for skill_dir in sorted(p for p in research_dir.iterdir() if p.is_dir()):
        yaml_path = skill_dir / "skill.yaml"
        assert yaml_path.is_file(), f"Missing skill.yaml in {skill_dir}"
        yaml_txt = yaml_path.read_text(encoding="utf-8")
        m = re.search(r"^id:\s*([a-zA-Z0-9_.-]+)", yaml_txt, re.MULTILINE)
        assert m, f"Missing id in {yaml_path}"
        found_slugs.add(m.group(1))
        for lang_file in ("prompts/zh-CN.md.j2", "prompts/en-US.md.j2"):
            assert (skill_dir / lang_file).is_file(), f"Missing {lang_file} in {skill_dir}"
    assert found_slugs == EXPECTED_RESEARCH_SLUGS, (
        f"Research skill slugs mismatch: {sorted(found_slugs)} vs {sorted(EXPECTED_RESEARCH_SLUGS)}"
    )

    reg_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "skills" / "research_registry.rs").read_text(encoding="utf-8")
    )
    reg_slugs = set(re.findall(r'slug\s*:\s*"([^"]+)"', reg_rs))
    assert reg_slugs == EXPECTED_RESEARCH_SLUGS

    # 12 community skills including 2 new MIT research skills
    comm_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "skills" / "community.rs").read_text(encoding="utf-8")
    )
    comm_slugs = re.findall(r'slug\s*:\s*"([^"]+)"', comm_rs)
    assert len(comm_slugs) == 12, f"Expected 12 community skills, got {len(comm_slugs)}: {comm_slugs}"
    assert "community.literature-review" in comm_slugs
    assert "community.research-paper-writing" in comm_slugs
    assert (REPO_ROOT / "skills" / "community" / "literature-review" / "SKILL.md").is_file()
    assert (REPO_ROOT / "skills" / "community" / "research-paper-writing" / "SKILL.md").is_file()

    # 12 built-in study skills untouched
    builtin_reg = _strip_rust_comments(
        (SRC_TAURI / "src" / "skills" / "registry.rs").read_text(encoding="utf-8")
    )
    assert set(re.findall(r'slug\s*:\s*"([^"]+)"', builtin_reg)) == EXPECTED_BUILTIN_SLUGS
    assert set(_find_builtin_skills().keys()) == EXPECTED_BUILTIN_SLUGS


@pytest.mark.research
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_rh_02_ipc_dtos_locales_routes_and_artifact_preservation() -> None:
    """Verify 3-way parity for 29 research_* commands, exact DTO parity, RunSkillCommandInput/TutorScopeType, locales, and routes."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_rs_path = _resolve_commands_path()
    types_rs = SRC_TAURI / "src" / "research" / "types.rs"
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_rs_path)

    for cmd in RESEARCH_COMMANDS:
        assert cmd in ts_cmds, f"Research command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"Research command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"Research command missing #[tauri::command] in commands.rs: {cmd}"

    # 25 DTO structs/inputs parity
    for dto in RESEARCH_DTOS:
        ts_fields = _extract_ts_interface_fields(ipc_ts, dto)
        rs_fields = _extract_rust_struct_fields(types_rs, dto)
        assert ts_fields == rs_fields, (
            f"Research DTO field mismatch for {dto}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    # Backward-compatible extensions: RunSkillCommandInput & TutorScopeType & ArtifactSummary preserved
    cmd_rs_text = _read_rust_path_text(commands_rs_path)
    for field in ("paperIds", "paperId", "citationStyle"):
        assert re.search(rf"\b{field}\b", ipc_ts), f"ipc.ts RunSkillRequest missing {field}"
    for rs_field in ("paper_ids", "paper_id", "citation_style"):
        assert rs_field in cmd_rs_text, f"commands.rs RunSkillCommandInput missing {rs_field}"

    assert '"paper"' in ipc_ts and '"research_project"' in ipc_ts, (
        "ipc.ts TutorScopeType must include 'paper' and 'research_project'"
    )
    tutor_repo = (SRC_TAURI / "src" / "tutor" / "repo.rs").read_text(encoding="utf-8")
    assert '"paper"' in tutor_repo and '"research_project"' in tutor_repo

    tasks_types = SRC_TAURI / "src" / "tasks" / "types.rs"
    assert _extract_rust_struct_fields(tasks_types, "ArtifactSummary") == EXPECTED_ARTIFACT_SUMMARY_FIELDS
    assert _extract_ts_interface_fields(ipc_ts, "ArtifactSummary") == EXPECTED_ARTIFACT_SUMMARY_FIELDS

    # Error codes + locale parity
    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys()), "zh-CN / en-US locale key mismatch"
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key]), (
            f"Placeholder mismatch for key {key}"
        )

    for code in RESEARCH_ERROR_CODES:
        assert f'"{code}"' in error_rs, f"error.rs missing {code}"
        assert f"errors.{code}" in en_flat, f"en-US.json missing errors.{code}"
        assert f"errors.{code}" in zh_flat, f"zh-CN.json missing errors.{code}"

    for required_key in (
        "nav.research",
        "reader.selection.translateAcademic",
        "reader.selection.explainFormula",
        "reader.selection.saveResearchNote",
        "skills.stages.research",
        "skills.sources.research",
    ):
        assert required_key in en_flat, f"en-US.json missing {required_key}"
        assert required_key in zh_flat, f"zh-CN.json missing {required_key}"

    # Keep home.welcome & READMEs invariants intact
    assert en_flat["home.welcome"] == "Welcome to KnowStar"
    assert zh_flat["home.welcome"] == "欢迎使用 KnowStar"
    readme_zh = (REPO_ROOT / "README.md").read_text(encoding="utf-8")
    readme_en = (REPO_ROOT / "README.en.md").read_text(encoding="utf-8")
    for tok in ("AGPL-3.0", "SKILL.md"):
        assert tok in readme_zh and tok in readme_en

    # Router & AppShell navigation
    router_tsx = (DESKTOP_DIR / "src" / "app" / "router.tsx").read_text(encoding="utf-8")
    assert '"research"' in router_tsx and '"research/:projectId"' in router_tsx
    assert "ResearchPage" in router_tsx and "ResearchProjectPage" in router_tsx

    app_shell = (DESKTOP_DIR / "src" / "app" / "AppShell.tsx").read_text(encoding="utf-8")
    assert '"/research"' in app_shell and 'key: "research"' in app_shell

    # External paper URL helper kept outside ipc.ts
    external_ts = (DESKTOP_DIR / "src" / "lib" / "external.ts").read_text(encoding="utf-8")
    assert "openExternalPaperUrl" in external_ts and "isSafePaperUrl" in external_ts
