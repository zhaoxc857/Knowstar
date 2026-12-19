"""Static cross-stack contract tests for M3 (M3-A & M3-B).

All file reads occur inside test functions so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path

import pytest

try:
    from .test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SIDECAR_DIR,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_tauri_commands,
        _extract_ts_invoked_commands,
        _flatten_keys,
    )
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SIDECAR_DIR,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_tauri_commands,
        _extract_ts_invoked_commands,
        _flatten_keys,
    )

M3A_COMMANDS = [
    "questions_list",
    "question_submit_attempt",
    "attempt_appeal",
]

M3B_COMMANDS = [
    "mistakes_list",
    "mistake_create_from_image",
    "mistake_update_status",
    "review_due_cards",
    "review_submit_rating",
    "knowledge_graph_get",
    "plan_generate_schedule",
    "home_today_tasks",
    "export_anki",
    "export_mindmap",
]


def _find_builtin_skills() -> dict[str, Path]:
    skills_dir = REPO_ROOT / "skills" / "builtin"
    found: dict[str, Path] = {}
    if not skills_dir.is_dir():
        return found
    for yaml_path in sorted(skills_dir.rglob("skill.yaml")):
        text = yaml_path.read_text(encoding="utf-8")
        m = re.search(r'^\s*id\s*:\s*["\']?([a-zA-Z0-9._-]+)["\']?', text, re.MULTILINE)
        if m:
            found[m.group(1)] = yaml_path.parent
    return found


@pytest.mark.m3a
@pytest.mark.m3
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_m3a_migration_0004_m3_schema() -> None:
    """M3-01: Verify 0004_m3.sql defines all 8 M3 tables with UUIDv7 + soft-delete columns."""
    mig_path = SRC_TAURI / "migrations" / "0004_m3.sql"
    assert mig_path.is_file(), f"Missing M3 migration: {mig_path}"
    sql = mig_path.read_text(encoding="utf-8")
    db_rs = (SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8")
    assert "0004_m3.sql" in db_rs or "version: 4" in db_rs or "(4," in db_rs, (
        "db.rs must register migration version 4 (0004_m3.sql)"
    )

    all_tables = (
        "question",
        "question_kp",
        "attempt",
        "mistake",
        "review_card",
        "review_log",
        "flashcard",
        "plan_daily_task",
    )
    for table in all_tables:
        assert re.search(rf"\bCREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+{table}\b", sql, re.IGNORECASE), (
            f"0004_m3.sql missing table {table}"
        )

    soft_delete_tables = ("question", "attempt", "mistake", "review_card", "flashcard", "plan_daily_task")
    for table in soft_delete_tables:
        m = re.search(
            rf"CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+{table}\s*\((.*?)\);",
            sql,
            re.IGNORECASE | re.DOTALL,
        )
        assert m, f"Could not inspect table definition for {table}"
        body = m.group(1).lower()
        assert "id text primary key" in " ".join(body.split()), f"{table} missing id TEXT PRIMARY KEY"
        assert "created_at" in body and "updated_at" in body, f"{table} missing created_at/updated_at"
        assert "deleted_at" in body, f"{table} missing soft-delete deleted_at column"


@pytest.mark.m3a
@pytest.mark.m3
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m3a_skills_and_ipc_parity() -> None:
    """M3-02 / M3-03: Verify M3-A Preview & Practice skills and 3 IPC commands."""
    skills = _find_builtin_skills()
    for skill_id in (
        "ks.preview.guide",
        "ks.preview.prereq-check",
        "ks.preview.diagnostic-quiz",
        "ks.practice.generate",
        "ks.practice.parse-exam",
    ):
        assert skill_id in skills, f"Missing built-in M3-A skill: {skill_id}"
        sdir = skills[skill_id]
        prompts = list(sdir.rglob("*.md.j2"))
        assert any(".zh-CN." in p.name for p in prompts), f"{skill_id} missing zh-CN .md.j2 template"
        assert any(".en-US." in p.name for p in prompts), f"{skill_id} missing en-US .md.j2 template"

    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    src_dir = SRC_TAURI / "src"

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(src_dir)

    for cmd in M3A_COMMANDS:
        assert cmd in ts_cmds, f"M3-A command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M3-A command missing in lib.rs: {cmd}"
        assert cmd in rust_declared, f"M3-A command missing #[tauri::command] fn: {cmd}"


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m3b_fsrs_dep_skills_and_ipc_parity() -> None:
    """M3-04..M3-07: Verify FSRS-7 scheduler implementation, M3-B skills, 10 M3-B IPC commands, and locale parity."""
    review_rs = (SRC_TAURI / "src" / "learning" / "review.rs").read_text(encoding="utf-8")
    assert "mod fsrs7" in review_rs and "pub struct Fsrs" in review_rs, (
        "src/learning/review.rs missing built-in FSRS-7 inference engine"
    )

    skills = _find_builtin_skills()
    for skill_id in (
        "ks.mistakes.classify",
        "ks.mistakes.variant",
        "ks.review.cram-sheet",
        "ks.review.flashcards",
    ):
        assert skill_id in skills, f"Missing built-in M3-B skill: {skill_id}"
        sdir = skills[skill_id]
        prompts = list(sdir.rglob("*.md.j2"))
        assert any(".zh-CN." in p.name for p in prompts), f"{skill_id} missing zh-CN .md.j2 template"
        assert any(".en-US." in p.name for p in prompts), f"{skill_id} missing en-US .md.j2 template"

    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    src_dir = SRC_TAURI / "src"

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(src_dir)

    for cmd in M3B_COMMANDS:
        assert cmd in ts_cmds, f"M3-B command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M3-B command missing in lib.rs: {cmd}"
        assert cmd in rust_declared, f"M3-B command missing #[tauri::command] fn: {cmd}"

    en_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8")))
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys())
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key])


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.rust
@pytest.mark.sidecar
@pytest.mark.contracts
@pytest.mark.tier1
def test_m3b_sidecar_anki_rpc_and_genanki_dep() -> None:
    """M3-07 (Pure-Rust Cutover): Verify genanki/anki.py are pruned from sidecar and export/anki.rs builds collection.anki2 in Rust."""
    pyproject = tomllib.loads((SIDECAR_DIR / "pyproject.toml").read_text(encoding="utf-8"))
    deps = " ".join(pyproject["project"].get("dependencies", [])).lower()
    assert "genanki" not in deps, "sidecar/pyproject.toml must not retain genanki after pure-Rust Anki cutover"

    rpc_py = (SIDECAR_DIR / "ks_sidecar" / "rpc.py").read_text(encoding="utf-8")
    assert '"export_anki"' not in rpc_py, "sidecar rpc.py must not retain export_anki RPC"
    assert not (SIDECAR_DIR / "ks_sidecar" / "anki.py").exists(), "sidecar/ks_sidecar/anki.py must be deleted"

    anki_rs = (SRC_TAURI / "src" / "export" / "anki.rs").read_text(encoding="utf-8")
    assert "collection.anki2" in anki_rs and "KnowStar Basic" in anki_rs, (
        "src-tauri/src/export/anki.rs must build collection.anki2 Anki v2 packages directly in Rust"
    )
