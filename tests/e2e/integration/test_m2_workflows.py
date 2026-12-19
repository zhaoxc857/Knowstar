"""Tier 3 (Pairwise Cross-Feature) and Tier 4 (Real-World Application Workflow) M2 E2E tests.

All file reads and subprocess calls happen strictly inside test functions so
`pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import zipfile
from pathlib import Path
from typing import Dict, Optional

import pytest

from sidecar_e2e.rpc_client import REPO_ROOT

E2E_ROOT = Path(__file__).resolve().parents[1]
RUST_MANIFEST = E2E_ROOT / "rust_e2e" / "Cargo.toml"
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"


def _run_m2_driver(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
    bridge_name: Optional[str] = None,
    features: str = "m2",
) -> tuple[Path, Dict[str, object]]:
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
    assert bridge_path.is_file(), f"Expected bridge JSON at {bridge_path}"
    payload = json.loads(bridge_path.read_text(encoding="utf-8"))
    return bridge_path, payload


def _run_vitest_m2_cross(scenario_filter: str, bridge_path: Path) -> None:
    pnpm_bin = shutil.which("pnpm") or "pnpm"
    env = os.environ.copy()
    env["KS_E2E_BRIDGE_JSON"] = str(bridge_path)
    env["VITE_CONFIG_NATIVE_IGNORE_WARNING"] = "true"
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
            "../../tests/e2e/frontend/cross_layer_m2.test.tsx",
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
        f"Vitest cross_layer_m2 `{scenario_filter}` failed:\n{proc.stdout}\n{proc.stderr}"
    )


def _assert_md_and_zip(export_paths: Dict[str, str], out_lang: str = "en-US") -> None:
    md_path = Path(export_paths["markdown"])
    zip_path = Path(export_paths["markdown_zip"])
    assert md_path.is_file()
    md_txt = md_path.read_text(encoding="utf-8")
    assert "[[cite:" not in md_txt
    assert "[p." in md_txt
    expected_heading = "## 参考来源" if out_lang.lower().startswith("zh") else "## References"
    assert expected_heading in md_txt

    assert zip_path.is_file()
    with zipfile.ZipFile(zip_path, "r") as zf:
        names = zf.namelist()
        assert any(n.endswith(".md") for n in names)
        assert any(n.endswith(".png") for n in names)


def _assert_docx_and_pdf(export_paths: Dict[str, str]) -> None:
    assert "docx" in export_paths, "Missing DOCX export output (pandoc required)"
    docx_path = Path(export_paths["docx"])
    assert docx_path.is_file()
    with zipfile.ZipFile(docx_path, "r") as zf:
        xml = zf.read("word/document.xml").decode("utf-8", errors="replace")
        assert "<m:oMath" in xml, "DOCX word/document.xml missing native Word OMML (<m:oMath>)"

    assert "pdf" in export_paths, "Missing PDF export output (pandoc + typst required)"
    pdf_path = Path(export_paths["pdf"])
    assert pdf_path.is_file()
    raw = pdf_path.read_bytes()
    assert raw.startswith(b"%PDF-"), "Expected valid %PDF- file header"


# ---------------------------------------------------------------------------
# Tier 3: Pairwise Cross-Feature M2 Scenarios (T3-M2-01 .. T3-M2-15)
# ---------------------------------------------------------------------------


@pytest.mark.m2
@pytest.mark.m2a
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_01_gateway_retry_and_anthropic_json_repair(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-01 (M2-01, M2-02): Gateway 429 retry + Anthropic JSON repair persists KPs."""
    _, payload = _run_m2_driver(
        "T3-M2-01",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert payload["tasks"][0]["task"]["status"] == "completed"
    assert len(payload["knowledgePoints"]) >= 2


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.m2c
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_02_schema_and_extract_kp_to_frontend(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-02 (M2-03, M2-06, M2-11): 0003_m2.sql + extract-kp hydrates Frontend KP list."""
    bridge, payload = _run_m2_driver(
        "T3-M2-02",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert len(payload["knowledgePoints"]) >= 2
    _run_vitest_m2_cross("T3-M2-02", bridge)


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_03_cross_lang_template_and_custom_prompt(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-03 (M2-04, M2-06): en-US UI + zh-CN out_lang + custom_prompt lecture generation."""
    _, payload = _run_m2_driver(
        "T3-M2-03",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    art = payload["artifacts"][0]
    assert art["summary"]["outLang"] == "zh-CN"
    assert "第一章" in art["contentMd"]


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_04_when_condition_deep_reasoner_branch(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-04 (M2-05, M2-06): `when` conditional deep fact-check invokes Reasoner."""
    _, payload = _run_m2_driver(
        "T3-M2-04",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    tasks_by_id = {t["task"]["id"]: t for t in payload["tasks"]}
    deep_detail = tasks_by_id[payload["extra"]["deepTaskId"]]
    brief_detail = tasks_by_id[payload["extra"]["briefTaskId"]]

    assert deep_detail["task"]["status"] == "completed"
    deep_checks = [s for s in deep_detail["steps"] if s["stepKey"].endswith(":check")]
    assert len(deep_checks) >= 1, "deep lecture-notes must create at least one :check step"
    assert all(s["status"] == "completed" for s in deep_checks), f"Expected :check completed, got {deep_checks}"
    assert all(s["promptTokens"] > 0 and s["completionTokens"] > 0 for s in deep_checks)

    assert brief_detail["task"]["status"] == "completed"
    brief_checks = [s for s in brief_detail["steps"] if s["stepKey"].endswith(":check")]
    assert len(brief_checks) >= 1
    assert all(s["status"] == "skipped" for s in brief_checks), f"Expected :check skipped, got {brief_checks}"

    assert payload["extra"].get("reasonerCalls", 0) >= 1
    assert payload["artifacts"][0]["summary"]["detailTier"] == "deep"


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_05_task_checkpoint_and_cost_reconciliation(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-05 (M2-07, M2-08): Pre-run estimate vs actual llm_usage reconciliation."""
    _, payload = _run_m2_driver(
        "T3-M2-05",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    est = payload["extra"]["estimatedCost"]
    assert est["promptTokens"] > 0 and est["completionTokens"] > 0
    assert est["stepCount"] >= 2

    task_detail = payload["tasks"][0]
    task = task_detail["task"]
    steps = task_detail["steps"]
    assert task["status"] == "completed"
    assert task["completedSteps"] == task["totalSteps"]
    assert task["progressPct"] == pytest.approx(100.0)
    assert task["actualPromptTokens"] == sum(s["promptTokens"] for s in steps) > 0
    assert task["actualCompletionTokens"] == sum(s["completionTokens"] for s in steps) > 0

    usage = payload["extra"]["llmUsageTotals"]
    assert task["actualPromptTokens"] == usage["promptTokens"]
    assert task["actualCompletionTokens"] == usage["completionTokens"]


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.m2c
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_06_lecture_notes_to_doc_renderer(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-06 (M2-06, M2-09): Generated KnowStar Doc renders KaTeX, Mermaid, Callouts & ks-question."""
    bridge, payload = _run_m2_driver(
        "T3-M2-06",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert len(payload["artifacts"]) >= 1
    _run_vitest_m2_cross("T3-M2-06", bridge)


@pytest.mark.m2
@pytest.mark.m2c
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_07_citation_resolve_to_reader_bbox(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-07 (M2-09, M2-10): Citation resolve navigates to PDF page with bbox highlight."""
    bridge, payload = _run_m2_driver(
        "T3-M2-07",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert len(payload["resolvedChunks"]) >= 1
    _run_vitest_m2_cross("T3-M2-07", bridge)


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.m2c
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_08_task_recover_resume_to_task_drawer(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-08 (M2-07, M2-11): Interrupted task recovery + resume reflected in TaskDrawer."""
    bridge, payload = _run_m2_driver(
        "T3-M2-08",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    steps = {s["stepKey"]: s for s in payload["tasks"][0]["steps"]}
    assert steps["chapters:0:draft"]["attempts"] == 1
    assert payload["extra"]["llmCalls"] == 7
    _run_vitest_m2_cross("T3-M2-08", bridge)


@pytest.mark.m2
@pytest.mark.m2d
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_09_artifact_to_markdown_and_zip_export(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-09 (M2-06, M2-12): Artifact exported to clean .md and .zip image bundle."""
    _, payload = _run_m2_driver(
        "T3-M2-09",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    _assert_md_and_zip(payload["exportPaths"], out_lang="en-US")


@pytest.mark.m2
@pytest.mark.m2d
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_10_doc_to_docx_omml_export(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-10 (M2-09, M2-13): KnowStar Doc equations + callouts exported to DOCX with <m:oMath>."""
    _, payload = _run_m2_driver(
        "T3-M2-10",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    exports = payload["exportPaths"]
    assert "docx" in exports
    with zipfile.ZipFile(exports["docx"], "r") as zf:
        xml = zf.read("word/document.xml").decode("utf-8", errors="replace")
        assert "<m:oMath" in xml


@pytest.mark.m2
@pytest.mark.m2d
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_11_doc_to_typst_pdf_export(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-11 (M2-09, M2-14): KnowStar Doc compiled via Pandoc -> Typst -> valid %PDF-."""
    _, payload = _run_m2_driver(
        "T3-M2-11",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    exports = payload["exportPaths"]
    assert "pdf" in exports
    assert Path(exports["pdf"]).read_bytes().startswith(b"%PDF-")


@pytest.mark.m2
@pytest.mark.m2d
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_12_export_check_tools_and_modal_warning(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-12 (M2-12, M2-15): Missing binary discovery surfaces ExportModal guidance."""
    bridge, payload = _run_m2_driver(
        "T3-M2-12",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    expected_keys = {"pandocAvailable", "pandocPath", "typstAvailable", "typstPath", "fontsAvailable"}
    host_status = payload["extra"]["hostToolsStatus"]
    missing_status = payload["extra"]["missingToolsStatus"]
    assert expected_keys <= set(host_status.keys())
    assert expected_keys <= set(missing_status.keys())
    assert not (missing_status["pandocAvailable"] and missing_status["typstAvailable"])
    assert payload["extra"]["exportToolMissingCode"] == "export_tool_missing"
    _run_vitest_m2_cross("T3-M2-12", bridge)


@pytest.mark.m2
@pytest.mark.m2b
@pytest.mark.m2c
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_13_soft_delete_artifact_excluded_across_layers(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-13 (M2-03, M2-11): Soft-deleted artifact excluded in Rust DB and Frontend view."""
    bridge, payload = _run_m2_driver(
        "T3-M2-13",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    del_id = payload["extra"]["softDeletedArtifactId"]
    assert all(a["summary"]["id"] != del_id for a in payload["artifacts"])
    _run_vitest_m2_cross("T3-M2-13", bridge)


@pytest.mark.m2
@pytest.mark.m2a
@pytest.mark.m2b
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_14_gateway_failure_and_task_retry_failed(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-14 (M2-01, M2-07): Step HTTP 500 failure recovered via task_retry_failed."""
    _, payload = _run_m2_driver(
        "T3-M2-14",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert payload["tasks"][0]["task"]["status"] == "completed"
    steps = {s["stepKey"]: s for s in payload["tasks"][0]["steps"]}
    assert steps["chapters:0:draft"]["attempts"] == 1
    assert payload["extra"]["llmCalls"] == 7


@pytest.mark.m2
@pytest.mark.m2a
@pytest.mark.m2b
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m2_15_anthropic_main_gemini_reasoner_cost_estimate(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M2-15 (M2-02, M2-04, M2-08): Anthropic main + Gemini reasoner deep cost estimate."""
    _, payload = _run_m2_driver(
        "T3-M2-15",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    est = payload["extra"]["estimatedCost"]
    assert est["roleUsed"] == "main+reasoner"
    assert est["promptTokens"] > 0


# ---------------------------------------------------------------------------
# Tier 4: Real-World M2 Application Scenarios (T4-M2-01 .. T4-M2-06)
# ---------------------------------------------------------------------------


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_01_200p_textbook_3tier_lecture_notes_and_citation_jump(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-01 (Scenario #1): 200-page textbook brief->standard->deep notes + citation jump."""
    bridge, payload = _run_m2_driver(
        "T4-M2-01",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    tiers = {a["summary"]["detailTier"] for a in payload["artifacts"]}
    assert tiers == {"brief", "standard", "deep"}
    _run_vitest_m2_cross("T4-M2-01", bridge)


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_02_200p_textbook_crash_recovery_resume_zero_duplicates(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-02 (Scenario #2): Crash mid 200-page textbook -> startup recover -> resume -> TaskDrawer."""
    bridge, payload = _run_m2_driver(
        "T4-M2-02",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert payload["extra"]["zeroDuplicateCalls"] is True
    assert payload["tasks"][0]["task"]["status"] == "completed"
    _run_vitest_m2_cross("T4-M2-02", bridge)


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_03_multi_provider_cross_lang_study_to_all_exports(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-03 (Scenario #3): Anthropic + Gemini + en-US UI / zh-CN out_lang -> MD/ZIP/DOCX/PDF."""
    bridge, payload = _run_m2_driver(
        "T4-M2-03",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    exports = payload["exportPaths"]
    _assert_md_and_zip(exports, out_lang="zh-CN")
    _assert_docx_and_pdf(exports)
    _run_vitest_m2_cross("T4-M2-03", bridge)


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_04_resilient_doc_pipeline_repair_429_missing_cite_and_mermaid(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-04 (Scenario #4): Malformed JSON repair + 429 retry + missing chunkId + INVALID_MERMAID."""
    bridge, payload = _run_m2_driver(
        "T4-M2-04",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    assert len(payload["knowledgePoints"]) >= 1
    _run_vitest_m2_cross("T4-M2-04", bridge)


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_05_selective_chapters_and_soft_delete_lifecycle(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-05 (Scenario #9): Selective chapters (1,3,5) + soft-delete & citation integrity."""
    bridge, payload = _run_m2_driver(
        "T4-M2-05",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    del_id = payload["extra"]["deletedArtifactId"]
    assert all(a["summary"]["id"] != del_id for a in payload["artifacts"])
    _run_vitest_m2_cross("T4-M2-05", bridge)


@pytest.mark.m2
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m2_06_bilingual_cjk_omml_callouts_across_md_docx_pdf(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M2-06 (Scenario #10): Bilingual CJK + OMML + callouts across MD, DOCX, and Typst PDF."""
    bridge, payload = _run_m2_driver(
        "T4-M2-06",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
        features="m2",
    )
    exports = payload["exportPaths"]
    _assert_md_and_zip(exports, out_lang="zh-CN")
    _assert_docx_and_pdf(exports)
    _run_vitest_m2_cross("T4-M2-06", bridge)
