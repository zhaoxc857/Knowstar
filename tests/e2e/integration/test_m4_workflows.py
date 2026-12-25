"""Tier 3 (Pairwise Cross-Feature) and Tier 4 (Real-World Contextual AI Tutor) M4 E2E tests.

All file/fixture operations happen inside test bodies so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path
from typing import Any, Dict, Optional

import pytest

from integration.rust_runner import run_driver_json
from sidecar_e2e.rpc_client import REPO_ROOT

DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"


def _run_vitest_m4(
    scenario_filter: str,
    *,
    test_file_rel: str = "../../tests/e2e/frontend/cross_layer_m4.test.tsx",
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
        f"Vitest M4 `{scenario_filter}` ({test_file_rel}) failed:\n{proc.stdout}\n{proc.stderr}"
    )


@pytest.mark.m4
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m4_01_material_rag_tutor_stream_to_citation_jump(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M4-01: Material RAG tutor stream persists citation -> Frontend Playground/Drawer citation jump."""
    bridge_path, payload = run_driver_json(
        "T3-M4-01",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    sess_id = payload["extra"]["primarySessionId"]
    detail = payload["tutorDetails"][sess_id]
    assert len(detail["messages"]) == 2
    assert any(c.get("pageStart") == 5 for c in detail["messages"][1].get("citations", []))
    _run_vitest_m4("T3-M4-01", bridge_path=bridge_path)


@pytest.mark.m4
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m4_02_tutor_cancel_and_multi_turn_history_persistence(tmp_path: Path) -> None:
    """T3-M4-02: Multi-turn tutor history + mid-stream tutor_cancel + follow-up turn succeeds."""
    _, payload = run_driver_json("T3-M4-02", {}, tmp_path)
    assert payload["extra"]["cancelledCleanly"] is True
    sess_id = payload["extra"]["primarySessionId"]
    msgs = payload["tutorDetails"][sess_id]["messages"]
    assert len(msgs) >= 4
    assert msgs[-1]["role"] == "assistant"


@pytest.mark.m4
@pytest.mark.tier3
@pytest.mark.frontend
def test_t3_m4_03_bilingual_and_theme_persistence_across_tutor_views() -> None:
    """T3-M4-03: zh-CN <-> en-US and light <-> dark persistence across TutorDrawer and PlaygroundPage."""
    _run_vitest_m4("T3-M4-03:", test_file_rel="../../tests/e2e/frontend/m4_views.test.tsx")


@pytest.mark.m4
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m4_01_contextual_tutor_grounded_session_and_reader_jump(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M4-01: Multi-material course -> material-scoped AI Tutor RAG answer -> clickable reader page 5 jump."""
    bridge_path, payload = run_driver_json(
        "T4-M4-01",
        {
            "calculus_pdf": e2e_fixtures["calculus_pdf"],
            "digital_pdf": e2e_fixtures["digital_pdf"],
        },
        tmp_path,
    )
    sess_id = payload["extra"]["primarySessionId"]
    detail = payload["tutorDetails"][sess_id]
    asst = detail["messages"][-1]
    assert asst["role"] == "assistant"
    assert any(c.get("pageStart") == 5 for c in asst.get("citations", []))
    _run_vitest_m4("T4-M4-01", bridge_path=bridge_path)


@pytest.mark.m4
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m4_02_tutor_mistake_remediation_and_session_persistence(tmp_path: Path) -> None:
    """T4-M4-02: Wrong attempt -> mistake classify -> mistake-scoped Tutor remediation & persistence."""
    bridge_path, payload = run_driver_json("T4-M4-02", {}, tmp_path)
    assert len(payload.get("mistakes") or []) >= 1
    sess_id = payload["extra"]["primarySessionId"]
    detail = payload["tutorDetails"][sess_id]
    assert detail["session"]["mistakeId"] == payload["extra"]["primaryMistakeId"]
    assert len(detail["messages"]) == 2
    _run_vitest_m4("T4-M4-02", bridge_path=bridge_path)
