"""Static cross-stack contract tests for M5 (Skills Manager, Custom Skills & SKILL.md Import).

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
        _extract_rust_struct_fields_from_texts,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _resolve_commands_path,
        _strip_rust_comments,
    )
    from .test_m2_contracts import _find_builtin_skills
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_struct_fields_from_texts,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _resolve_commands_path,
        _strip_rust_comments,
    )
    from test_m2_contracts import _find_builtin_skills

M5_COMMANDS = [
    "skill_list",
    "skill_get",
    "skill_toggle",
    "skill_save_custom",
    "skill_import_md",
    "skill_delete_custom",
]

EXPECTED_BUILTIN_SLUGS = {
    "ks.learn.extract-kp",
    "ks.learn.lecture-notes",
    "ks.preview.guide",
    "ks.preview.prereq-check",
    "ks.preview.diagnostic-quiz",
    "ks.practice.generate",
    "ks.practice.parse-exam",
    "ks.practice.grade-subjective",
    "ks.practice.transfer-challenge",
    "ks.mistakes.classify",
    "ks.mistakes.variant",
    "ks.review.cram-sheet",
    "ks.review.study-guide",
    "ks.review.flashcards",
}


@pytest.mark.m5
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_m5_01_1_migration_0006_schema_and_builtin_skills() -> None:
    """T1-M5-01-1: Verify 0006_m5_skills.sql columns/index, db.rs v6 registration, and 14 builtin skills."""
    mig_path = SRC_TAURI / "migrations" / "0006_m5_skills.sql"
    assert mig_path.is_file(), f"Missing M5 migration: {mig_path}"
    sql = mig_path.read_text(encoding="utf-8")
    sql_norm = " ".join(sql.lower().split())

    assert "alter table skill add column prompt_templates_json" in sql_norm, (
        "0006_m5_skills.sql must add prompt_templates_json column to skill"
    )
    assert "alter table skill add column skill_md" in sql_norm, (
        "0006_m5_skills.sql must add skill_md column to skill"
    )
    assert "idx_skill_source" in sql_norm, "0006_m5_skills.sql must create idx_skill_source index"

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0006_m5_skills.sql" in db_rs or "(6," in db_rs, (
        "db.rs must register migration version 6 (0006_m5_skills.sql)"
    )

    registry_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "skills" / "registry.rs").read_text(encoding="utf-8")
    )
    registered_slugs = set(re.findall(r'slug\s*:\s*"([^"]+)"', registry_rs))
    assert registered_slugs == EXPECTED_BUILTIN_SLUGS, (
        f"registry.rs builtin slugs mismatch: got={sorted(registered_slugs)} expected={sorted(EXPECTED_BUILTIN_SLUGS)}"
    )

    disk_skills = _find_builtin_skills()
    assert set(disk_skills.keys()) == EXPECTED_BUILTIN_SLUGS, (
        f"skills/builtin/*/skill.yaml mismatch: got={sorted(disk_skills.keys())}"
    )


@pytest.mark.m5
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_m5_02_1_skills_ipc_dtos_docs_and_locale_parity() -> None:
    """T1-M5-02-1: Verify 6 M5 commands, DTO parity, error codes, /skills route, locales, and READMEs."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    loader_rs = (SRC_TAURI / "src" / "skills" / "loader.rs").read_text(encoding="utf-8")
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(_resolve_commands_path())

    for cmd in M5_COMMANDS:
        assert cmd in ts_cmds, f"M5 command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M5 command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"M5 command missing #[tauri::command] fn: {cmd}"

    for struct_name in ("SkillView", "SkillDetail", "SaveCustomSkillInput"):
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(loader_rs, struct_name)
        assert ts_fields == rs_fields, (
            f"M5 DTO field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    assert re.search(r"export\s+type\s+SkillSummary\s*=\s*SkillView\b", ipc_ts), (
        "ipc.ts must export SkillSummary = SkillView alias"
    )

    loader_clean = _strip_rust_comments(loader_rs, blank_strings=False)
    loader_blank = _strip_rust_comments(loader_clean, blank_strings=True)
    for struct_name in ("SkillStepDef", "SkillOutputDef"):
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields_from_texts(
            [loader_clean],
            [loader_blank],
            struct_name,
            require_camel_case=False,
        )
        assert rs_fields is not None, f"Rust struct {struct_name} not found in loader.rs"
        assert ts_fields == rs_fields, (
            f"M5 struct mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    for code in ("skill_not_found", "skill_invalid"):
        assert f'"{code}"' in error_rs, f"error.rs missing {code}"

    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys()), "Locale key parity mismatch"
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key]), (
            f"Placeholder mismatch for key {key}"
        )

    for code in ("skill_not_found", "skill_invalid"):
        assert f"errors.{code}" in en_flat, f"en-US.json missing errors.{code}"
        assert f"errors.{code}" in zh_flat, f"zh-CN.json missing errors.{code}"
    skills_en_keys = [k for k in en_flat if k.startswith("skills.")]
    assert len(skills_en_keys) >= 20, f"Expected >=20 skills.* locale keys, got {len(skills_en_keys)}"

    router_tsx = (DESKTOP_DIR / "src" / "app" / "router.tsx").read_text(encoding="utf-8")
    assert "SkillsPage" in router_tsx and '"skills"' in router_tsx, (
        "router.tsx must mount SkillsPage on /skills"
    )
    assert "comingSoon" not in router_tsx, "router.tsx must not leave /skills as a comingSoon stub"
    skills_page = DESKTOP_DIR / "src" / "features" / "skills" / "SkillsPage.tsx"
    assert skills_page.is_file(), f"Missing SkillsPage.tsx at {skills_page}"

    readme_zh = (REPO_ROOT / "README.md").read_text(encoding="utf-8")
    readme_en = (REPO_ROOT / "README.en.md").read_text(encoding="utf-8")
    assert "Skills 管理器" in readme_zh and "SKILL.md" in readme_zh, (
        "README.md must document Skills 管理器 and SKILL.md"
    )
    assert "Skills Manager" in readme_en and "SKILL.md" in readme_en, (
        "README.en.md must document Skills Manager and SKILL.md"
    )


@pytest.mark.m5
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_review_study_guide_and_skill_recommendation_contract() -> None:
    """Verify ks.review.study-guide bilingual templates and skill_recommend_for_review DTO/IPC parity."""
    skills = _find_builtin_skills()
    assert "ks.review.study-guide" in skills, "Missing built-in ks.review.study-guide skill"
    prompts_dir = skills["ks.review.study-guide"] / "prompts"
    for fname in (
        "unit.zh-CN.md.j2",
        "unit.en-US.md.j2",
        "fact-check.zh-CN.md.j2",
        "fact-check.en-US.md.j2",
        "overview.zh-CN.md.j2",
        "overview.en-US.md.j2",
    ):
        assert (prompts_dir / fname).is_file(), f"Missing ks.review.study-guide template: {fname}"

    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    recommend_rs = (SRC_TAURI / "src" / "skills" / "recommend.rs").read_text(encoding="utf-8")

    assert "skill_recommend_for_review" in _extract_ts_invoked_commands(ipc_ts)
    assert "skill_recommend_for_review" in _extract_rust_registered_commands(lib_rs)
    assert "skill_recommend_for_review" in _extract_rust_tauri_commands(_resolve_commands_path())

    for struct_name in (
        "ReviewSkillRecommendRequest",
        "RecommendedSkillItem",
        "ReviewScopeStats",
        "ReviewSkillRecommendation",
    ):
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(recommend_rs, struct_name)
        assert ts_fields == rs_fields, (
            f"Review recommend DTO mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )
