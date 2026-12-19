"""Tier 3 (Pairwise Cross-Feature) and Tier 4 (Real-World Skills Manager & SKILL.md) M5 E2E tests.

All file/fixture operations happen inside test bodies so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any, Dict, Optional

import pytest

from sidecar_e2e.rpc_client import REPO_ROOT

E2E_ROOT = Path(__file__).resolve().parents[1]
RUST_MANIFEST = E2E_ROOT / "rust_e2e" / "Cargo.toml"
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"


def _run_m5_driver(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
    bridge_name: Optional[str] = None,
) -> tuple[Path, Dict[str, Any]]:
    safe_tag = scenario.replace("-", "_").lower()
    data_dir = tmp_path / f"{safe_tag}_data"
    bridge_path = tmp_path / (bridge_name or f"{safe_tag}_bridge.json")
    cmd = [
        "cargo",
        "run",
        "--manifest-path",
        str(RUST_MANIFEST),
        "--bin",
        "ks_e2e_driver",
        "--",
        "--scenario",
        scenario,
        "--data-dir",
        str(data_dir),
        "--out",
        str(bridge_path),
    ]
    for k, v in fixtures.items():
        cmd.extend(["--fixture", f"{k}={v}"])

    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)

    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    assert proc.returncode == 0, f"ks_e2e_driver `{scenario}` failed:\n{proc.stdout}\n{proc.stderr}"
    assert bridge_path.is_file(), f"Expected M5 bridge JSON at {bridge_path}"
    return bridge_path, json.loads(bridge_path.read_text(encoding="utf-8"))


def _run_vitest_m5(
    scenario_filter: str,
    *,
    test_file_rel: str = "../../tests/e2e/frontend/cross_layer_m5.test.tsx",
    bridge_path: Optional[Path] = None,
) -> None:
    pnpm_bin = shutil.which("pnpm") or "pnpm"
    env = os.environ.copy()
    env["VITE_CONFIG_NATIVE_IGNORE_WARNING"] = "true"
    if bridge_path is not None:
        env["KS_E2E_BRIDGE_JSON"] = str(bridge_path)

    proc = subprocess.run(
        [
            pnpm_bin,
            "--dir",
            str(DESKTOP_DIR),
            "exec",
            "vitest",
            "run",
            "--config",
            "../../tests/e2e/vitest.config.ts",
            test_file_rel,
            "-t",
            scenario_filter,
        ],
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    assert proc.returncode == 0, (
        f"Vitest M5 `{scenario_filter}` ({test_file_rel}) failed:\n{proc.stdout}\n{proc.stderr}"
    )


@pytest.mark.m5
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m5_01_skill_md_import_to_task_execution_and_ui_inspect(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M5-01: Import SKILL.md -> execute on material -> inspect skill & artifact in Frontend."""
    bridge_path, payload = _run_m5_driver(
        "T3-M5-01",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    imp_id = payload["extra"]["importedSkillId"]
    assert imp_id in payload["skillDetails"]
    assert payload["skillDetails"][imp_id]["source"] == "skill_md"
    assert len(payload.get("artifacts") or []) >= 1
    _run_vitest_m5("T3-M5-01", bridge_path=bridge_path)


@pytest.mark.m5
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m5_02_custom_skill_toggle_and_generation_panel_gating(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M5-02: Save custom skill -> toggle off (rejected) -> toggle on -> run & gate in GenerationPanel."""
    bridge_path, payload = _run_m5_driver(
        "T3-M5-02",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    assert payload["extra"]["disabledSkillRejected"] is True
    skill_id = payload["extra"]["customSkillId"]
    assert any(s["id"] == skill_id and s["enabled"] is True for s in (payload.get("skills") or []))
    _run_vitest_m5("T3-M5-02", bridge_path=bridge_path)


@pytest.mark.m5
@pytest.mark.tier3
@pytest.mark.frontend
def test_t3_m5_03_bilingual_and_theme_persistence_across_skills_views() -> None:
    """T3-M5-03: zh-CN <-> en-US and light <-> dark across SkillsPage, SkillEditorModal, SkillImportModal."""
    _run_vitest_m5("T3-M5-03:", test_file_rel="../../tests/e2e/frontend/m5_views.test.tsx")


@pytest.mark.m5
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m5_01_import_skill_md_execute_generation_and_export_artifact(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M5-01: Import SKILL.md with Jinja literals -> execute on material -> export Markdown -> UI verify."""
    bridge_path, payload = _run_m5_driver(
        "T4-M5-01",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    assert payload["extra"]["jinjaTokensPreserved"] is True
    md_path = Path(payload["exportPaths"]["markdown"])
    assert md_path.is_file() and md_path.stat().st_size > 0
    assert "Taylor theorem" in md_path.read_text(encoding="utf-8")
    _run_vitest_m5("T4-M5-01", bridge_path=bridge_path)


@pytest.mark.m5
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m5_02_duplicate_builtin_customize_toggle_and_guardrails(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M5-02: Export builtin SKILL.md -> re-import -> customize -> toggle -> builtin delete guardrail."""
    bridge_path, payload = _run_m5_driver(
        "T4-M5-02",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    assert payload["extra"]["builtinDeleteRejected"] is True
    assert payload["extra"]["tempDeleteCleaned"] is True
    dup_id = payload["extra"]["customizedSkillId"]
    assert dup_id in payload["skillDetails"]
    _run_vitest_m5("T4-M5-02", bridge_path=bridge_path)
