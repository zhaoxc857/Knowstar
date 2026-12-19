"""Tier 3 (Pairwise Cross-Feature) and Tier 4 (Real-World 5-Stage Learning Workflow) M3 E2E tests.

All file/fixture operations happen inside test bodies so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import csv
import json
import os
import shutil
import sqlite3
import subprocess
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from typing import Any, Dict, Optional

import pytest

from sidecar_e2e.rpc_client import REPO_ROOT

E2E_ROOT = Path(__file__).resolve().parents[1]
RUST_MANIFEST = E2E_ROOT / "rust_e2e" / "Cargo.toml"
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"


def _run_rust_m3_cross_layer(test_name: str) -> None:
    env = os.environ.copy()
    env.setdefault("RUST_TEST_THREADS", "2")
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--manifest-path",
            str(RUST_MANIFEST),
            "--test",
            "e2e",
            f"cross_layer_m2_m3_e2e::{test_name}",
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
        f"Rust cross_layer_m2_m3_e2e `{test_name}` failed:\n{proc.stdout}\n{proc.stderr}"
    )


def _run_m3_driver(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
    bridge_name: Optional[str] = None,
) -> Path:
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
    assert bridge_path.is_file(), f"Expected M3 bridge JSON at {bridge_path}"
    return bridge_path


def _run_vitest_m3(
    scenario_filter: str,
    *,
    test_file_rel: str = "../../tests/e2e/frontend/cross_layer_m3.test.tsx",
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
        f"Vitest M3 `{scenario_filter}` ({test_file_rel}) failed:\n{proc.stdout}\n{proc.stderr}"
    )


def _run_m3_driver_and_vitest(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
) -> Dict[str, Any]:
    bridge_path = _run_m3_driver(scenario, fixtures, tmp_path, extra_env=extra_env)
    _run_vitest_m3(scenario, bridge_path=bridge_path)
    return json.loads(bridge_path.read_text(encoding="utf-8"))


def _verify_apkg_file(apkg_path: Path, tmp_path: Path, expected_terms: list[str]) -> int:
    assert apkg_path.is_file() and apkg_path.stat().st_size > 0, f"Missing .apkg: {apkg_path}"
    with zipfile.ZipFile(apkg_path, "r") as zf:
        names = set(zf.namelist())
        db_name = next((n for n in ("collection.anki21", "collection.anki2") if n in names), None)
        assert db_name is not None, f".apkg missing Anki SQLite collection; entries={sorted(names)}"
        db_copy = tmp_path / f"{apkg_path.stem}_{db_name}"
        db_copy.write_bytes(zf.read(db_name))

    conn = sqlite3.connect(str(db_copy))
    try:
        rows = conn.execute("SELECT flds, tags FROM notes").fetchall()
        card_count = int(conn.execute("SELECT COUNT(*) FROM cards").fetchone()[0])
    finally:
        conn.close()

    assert len(rows) > 0 and card_count == len(rows)
    joined = "\n".join(str(flds) for flds, _ in rows)
    for term in expected_terms:
        assert term in joined, f"Expected `{term}` in exported .apkg notes"
    return card_count


def _verify_mindmap_exports(export_paths: Dict[str, str], expected_labels: list[str]) -> None:
    if "markmap_html" in export_paths:
        html_path = Path(export_paths["markmap_html"])
        assert html_path.is_file() and html_path.stat().st_size > 0
        html_text = html_path.read_text(encoding="utf-8")
        assert "<html" in html_text.lower() and "ks-mindmap-data" in html_text
        for lbl in expected_labels:
            assert lbl in html_text, f"Missing `{lbl}` in Markmap HTML"

    if "opml" in export_paths:
        opml_path = Path(export_paths["opml"])
        assert opml_path.is_file() and opml_path.stat().st_size > 0
        root = ET.fromstring(opml_path.read_text(encoding="utf-8"))
        assert root.tag.lower() == "opml"
        assert root.attrib.get("version") == "2.0"
        outlines = root.findall(".//outline")
        assert len(outlines) >= len(expected_labels)
        outline_text = " ".join((o.attrib.get("text") or "") for o in outlines)
        for lbl in expected_labels:
            assert lbl in outline_text, f"Missing `{lbl}` in OPML outlines"

    if "xmind" in export_paths:
        xmind_path = Path(export_paths["xmind"])
        assert xmind_path.is_file() and xmind_path.stat().st_size > 0
        with zipfile.ZipFile(xmind_path, "r") as zf:
            names = set(zf.namelist())
            assert "content.json" in names or "content.xml" in names, f"Invalid .xmind entries: {names}"
            payload = (
                zf.read("content.json").decode("utf-8")
                if "content.json" in names
                else zf.read("content.xml").decode("utf-8")
            )
            for lbl in expected_labels:
                assert lbl in payload, f"Missing `{lbl}` in .xmind content"


# ---------------------------------------------------------------------------
# Tier 3: Pairwise Cross-Feature M3 Combinations (T3-M3-01 .. T3-M3-10)
# ---------------------------------------------------------------------------


@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m3_01_kp_extraction_to_preview_guide_and_quiz(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M3-01: M2 KP extraction -> Stage 1 preview guide & diagnostic quiz -> Preview UI."""
    bridge = _run_m3_driver_and_vitest(
        "T3-M3-01",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    assert len(bridge.get("knowledgePoints") or []) >= 2
    assert any(a.get("stage") == "preview" for a in (bridge.get("artifacts") or []))
    assert len(bridge.get("questions") or []) >= 2


@pytest.mark.m3a
@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m3_02_diagnostic_quiz_weak_kp_to_tiered_practice() -> None:
    """T3-M3-02: Diagnostic quiz wrong answers identify weak KP -> tiered practice generation."""
    _run_rust_m3_cross_layer("t3_m3_02_diagnostic_quiz_weak_kp_to_tiered_practice")


@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m3_03_wrong_practice_to_auto_mistake_and_classify(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M3-03: Wrong practice attempt -> auto-mistake -> ks.mistakes.classify -> Mistakes UI."""
    bridge = _run_m3_driver_and_vitest(
        "T3-M3-03",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    mistakes = bridge.get("mistakes") or []
    assert any(m.get("status") in ("open", "reviewed") and m.get("errorReason") for m in mistakes)


@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m3_04_rubric_appeal_regrade_updates_mistake_and_mastery() -> None:
    """T3-M3-04: Subjective rubric grading -> attempt_appeal re-grade -> mistake & KP mastery update."""
    _run_rust_m3_cross_layer("t3_m3_04_rubric_appeal_regrade_updates_mistake_and_mastery")


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m3_05_photo_ocr_mistake_variant_and_graph_mastery(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M3-05: mistake_photo.png OCR -> mistake -> variant question -> Knowledge Graph mastery UI."""
    bridge = _run_m3_driver_and_vitest(
        "T3-M3-05",
        {"mistake_photo_png": e2e_fixtures["mistake_photo_png"]},
        tmp_path,
    )
    mistakes = bridge.get("mistakes") or []
    assert any(m.get("sourceImagePath") for m in mistakes)
    kg = bridge.get("knowledgeGraph") or {}
    assert len(kg.get("nodes") or []) >= 1


@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m3_06_mistake_notebook_export_md_and_docx() -> None:
    """T3-M3-06: Mistake notebook KnowStar Doc -> Markdown and DOCX (<m:oMath>) export."""
    _run_rust_m3_cross_layer("t3_m3_06_mistake_notebook_export_md_and_docx")


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m3_07_flashcards_fsrs_to_sidecar_anki_apkg_and_csv() -> None:
    """T3-M3-07: Flashcards + FSRS rating -> Rust/Sidecar export_anki (.apkg + .csv)."""
    _run_rust_m3_cross_layer("t3_m3_07_flashcards_fsrs_to_sidecar_anki_apkg_and_csv")


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.full
def test_t3_m3_08_daily_schedule_to_home_today_tasks_and_due_review(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-M3-08: plan_generate_schedule + FSRS due cards -> HomePage Today's Tasks & Review UI."""
    bridge = _run_m3_driver_and_vitest(
        "T3-M3-08",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    assert len(bridge.get("todayTasks") or []) >= 1
    assert len(bridge.get("reviewCards") or []) >= 1


@pytest.mark.m3b
@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.rust
def test_t3_m3_09_knowledge_graph_to_mindmap_exports() -> None:
    """T3-M3-09: Knowledge Graph mastery nodes/edges -> Markmap HTML, .xmind ZIP, OPML 2.0 XML."""
    _run_rust_m3_cross_layer("t3_m3_09_knowledge_graph_to_mindmap_exports")


@pytest.mark.m3
@pytest.mark.tier3
@pytest.mark.frontend
def test_t3_m3_10_bilingual_and_theme_persistence_across_m3_views() -> None:
    """T3-M3-10: zh-CN <-> en-US localization and light <-> dark theme switching across M3 views."""
    _run_vitest_m3("T3-M3-10:", test_file_rel="../../tests/e2e/frontend/m3_views.test.tsx")


# ---------------------------------------------------------------------------
# Tier 4: Real-World 5-Stage Learning Workflows (Scenarios #5, #6, #7, #8, #11)
# ---------------------------------------------------------------------------


@pytest.mark.m3
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m3_05_complete_5_stage_exam_prep_flow(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M3-05 (Scenario #5): 200p textbook + deadline across Preview -> Learn -> Practice+Appeal -> Mistakes -> FSRS Review & Today's Tasks."""
    bridge = _run_m3_driver_and_vitest(
        "T4-M3-05",
        {"textbook_200p_pdf": e2e_fixtures["textbook_200p_pdf"]},
        tmp_path,
    )
    artifacts = bridge.get("artifacts") or []
    stages = {a.get("stage") for a in artifacts}
    assert {"preview", "learn"} <= stages
    assert len(bridge.get("questions") or []) >= 3
    assert len(bridge.get("attempts") or []) >= 2
    assert len(bridge.get("mistakes") or []) >= 1
    assert len(bridge.get("reviewCards") or []) >= 1
    assert len(bridge.get("todayTasks") or []) >= 1


@pytest.mark.m3
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m3_06_exam_paper_import_grading_appeal_mistake_loop(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M3-06 (Scenario #6): sample_exam.pdf parse-exam -> objective/rubric grading -> appeal -> auto-mistake -> classify & variant loop."""
    bridge = _run_m3_driver_and_vitest(
        "T4-M3-06",
        {"sample_exam_pdf": e2e_fixtures["sample_exam_pdf"]},
        tmp_path,
    )
    questions = bridge.get("questions") or []
    attempts = bridge.get("attempts") or []
    mistakes = bridge.get("mistakes") or []
    assert len(questions) >= 5
    assert any(a.get("appealed") is True for a in attempts)
    assert any(m.get("errorReason") for m in mistakes)


@pytest.mark.m3
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m3_07_photo_ocr_mistake_to_graph_cram_fsrs_anki(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M3-07 (Scenario #7): mistake_photo.png OCR -> mistake -> graph mastery -> cram & flashcards -> FSRS -> .apkg & CSV."""
    bridge = _run_m3_driver_and_vitest(
        "T4-M3-07",
        {"mistake_photo_png": e2e_fixtures["mistake_photo_png"]},
        tmp_path,
    )
    export_paths = bridge.get("exportPaths") or {}
    assert "anki_apkg" in export_paths and "anki_csv" in export_paths
    _verify_apkg_file(Path(export_paths["anki_apkg"]), tmp_path, ["2x + 5 = 17"])
    with Path(export_paths["anki_csv"]).open("r", encoding="utf-8") as fh:
        csv_rows = list(csv.reader(fh))
    assert len(csv_rows) >= 2


@pytest.mark.m3
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m3_08_cross_course_plan_schedule_today_tasks_and_mindmap(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M3-08 (Scenario #8): Multi-course plan + deadline -> daily schedule -> Home Today's Tasks -> Markmap/XMind/OPML export."""
    bridge = _run_m3_driver_and_vitest(
        "T4-M3-08",
        {
            "calculus_pdf": e2e_fixtures["calculus_pdf"],
            "digital_pdf": e2e_fixtures["digital_pdf"],
        },
        tmp_path,
    )
    assert len(bridge.get("courses") or []) >= 2
    assert len(bridge.get("todayTasks") or []) >= 2
    export_paths = bridge.get("exportPaths") or {}
    _verify_mindmap_exports(export_paths, ["Taylor", "Dijkstra"])


@pytest.mark.m3
@pytest.mark.tier4
@pytest.mark.full
def test_t4_m3_11_offline_fsrs_progression_anki_and_mindmap_roundtrip(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-M3-11 (Scenario #11): Multi-day FSRS rating progression -> .apkg SQLite + OPML/XMind roundtrip."""
    bridge = _run_m3_driver_and_vitest(
        "T4-M3-11",
        {"calculus_pdf": e2e_fixtures["calculus_pdf"]},
        tmp_path,
    )
    cards = bridge.get("reviewCards") or []
    assert any((c.get("reps") or 0) >= 2 for c in cards)
    export_paths = bridge.get("exportPaths") or {}
    assert "anki_apkg" in export_paths
    _verify_apkg_file(Path(export_paths["anki_apkg"]), tmp_path, ["Taylor"])
    _verify_mindmap_exports(export_paths, ["Taylor"])
