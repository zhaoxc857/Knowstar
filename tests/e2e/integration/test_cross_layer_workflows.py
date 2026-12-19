"""Tier 3 (Pairwise Cross-Feature) and Tier 4 (Real-World Application Workflow) E2E tests.

These tests orchestrate genuine multi-step sidecar JSON-RPC pipelines, dedicated Rust
`cross_layer_e2e` integration tests, and full-stack Rust (`ks_e2e_driver`) -> Sidecar ->
Frontend (`vitest.config.ts`) workflows against real generated fixtures.
"""

from __future__ import annotations

import json
import math
import os
import shutil
import subprocess
from pathlib import Path
from typing import Dict, List, Optional

import pytest

from fixtures.generate_fixtures import create_fake_soffice_shim
from sidecar_e2e.rpc_client import REPO_ROOT, SidecarClient
from sidecar_e2e.test_sidecar_parse import _collect_text, _iter_blocks

E2E_ROOT = Path(__file__).resolve().parents[1]
RUST_MANIFEST = E2E_ROOT / "rust_e2e" / "Cargo.toml"
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"


def _cosine(a: List[float], b: List[float]) -> float:
    dot = sum(x * y for x, y in zip(a, b))
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    return 0.0 if (na == 0.0 or nb == 0.0) else dot / (na * nb)


def _env_without_soffice() -> Dict[str, str]:
    parts = [
        p
        for p in os.environ.get("PATH", "").split(os.pathsep)
        if not (Path(p) / "soffice").exists()
        and not (Path(p) / "soffice.exe").exists()
        and not (Path(p) / "soffice.cmd").exists()
    ]
    return {"PATH": os.pathsep.join(parts), "KS_DISABLE_SOFFICE": "1"}


def _run_rust_cross_layer(test_name: str) -> None:
    proc = subprocess.run(
        [
            "cargo",
            "test",
            "--manifest-path",
            str(RUST_MANIFEST),
            "--test",
            "e2e",
            f"cross_layer_e2e::{test_name}",
        ],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    assert proc.returncode == 0, f"Rust cross_layer_e2e `{test_name}` failed:\n{proc.stdout}\n{proc.stderr}"


def _run_driver(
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
    assert bridge_path.is_file(), f"Expected bridge JSON at {bridge_path}"
    return bridge_path


def _run_vitest_cross(scenario_filter: str, bridge_path: Path) -> None:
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
            "../../tests/e2e/frontend/cross_layer.test.tsx",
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
    assert proc.returncode == 0, f"Vitest cross-layer `{scenario_filter}` failed:\n{proc.stdout}\n{proc.stderr}"


def _run_driver_and_vitest(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
) -> Dict[str, object]:
    bridge_path = _run_driver(scenario, fixtures, tmp_path, extra_env=extra_env)
    _run_vitest_cross(scenario, bridge_path)
    return json.loads(bridge_path.read_text(encoding="utf-8"))


# ---------------------------------------------------------------------------
# Tier 3: Pairwise Cross-Feature Scenarios (T3-01 .. T3-15)
# ---------------------------------------------------------------------------


@pytest.mark.full
@pytest.mark.tier3
def test_t3_01_full_import_to_search_and_citation_page(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-01: Digital PDF import (Rust+Sidecar parse+embed) -> rag_search -> Frontend reader page 3."""
    _run_driver_and_vitest(
        "T3-01",
        {"digital_pdf": e2e_fixtures["digital_pdf"]},
        tmp_path,
    )


@pytest.mark.m1_sidecar
@pytest.mark.tier3
def test_t3_02_scanned_pdf_ocr_to_embed_retrieval(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T3-02: Scanned PDF -> RapidOCR text+bbox -> bge-m3 embedding aligns with scanned query."""
    parsed = sidecar.call("parse", {"path": str(e2e_fixtures["scanned_pdf"]), "kind": "pdf", "ocr": "auto"}, timeout=90.0)
    ocr_blocks = [b for b in _iter_blocks(parsed["result"]["doctree"]) if b.get("source") == "ocr"]
    assert ocr_blocks
    assert all(b.get("bbox") and len(b["bbox"]) == 4 for b in ocr_blocks)
    ocr_text = " ".join(b.get("text") or "" for b in ocr_blocks)
    embs = sidecar.call(
        "embed",
        {"texts": ["eigenvalue formula scanned handout", ocr_text, "classical music opera"]},
        timeout=120.0,
    )["result"]["embeddings"]
    assert _cosine(embs[0], embs[1]) > _cosine(embs[0], embs[2])


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_03_single_file_promote_and_scoped_search() -> None:
    """T3-03: Implicit single-file course promoted to explicit course retains searchable chunks."""
    _run_rust_cross_layer("t3_03_single_file_promote_and_scoped_search")


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_04_single_file_move_to_explicit_course() -> None:
    """T3-04: Move single-file material into existing explicit course and verify course-scoped search."""
    _run_rust_cross_layer("t3_04_single_file_move_to_explicit_course")


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_05_sha256_dedup_prevents_duplicate_vision_calls() -> None:
    """T3-05: SHA-256 dedup + cross-course cache reuse prevents duplicate Vision Bridge HTTP calls."""
    _run_rust_cross_layer("t3_05_sha256_dedup_prevents_duplicate_vision_calls")


@pytest.mark.full
@pytest.mark.tier3
def test_t3_06_no_vision_model_ocr_fallback_and_warning(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-06: Missing vision capability -> RapidOCR fallback + localized Frontend warning banner."""
    _run_driver_and_vitest(
        "T3-06",
        {"scanned_pdf": e2e_fixtures["scanned_pdf"]},
        tmp_path,
    )


@pytest.mark.m1_sidecar
@pytest.mark.tier3
def test_t3_07_pptx_speaker_notes_search_and_slide_image(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-07: PPTX speaker note term on slide 3 is extracted with page=3 and 3 slide PNGs on disk."""
    slides_dir = tmp_path / "t3_07_slides"
    resp = sidecar.call(
        "parse",
        {
            "path": str(e2e_fixtures["pptx_with_notes"]),
            "kind": "pptx",
            "render_slides": True,
            "slides_out_dir": str(slides_dir),
        },
        timeout=90.0,
    )
    assert "result" in resp, resp
    blocks = list(_iter_blocks(resp["result"]["doctree"]))
    notes_p3 = [b for b in blocks if b["type"] == "notes" and b["page"] == 3]
    assert notes_p3 and "KS_PPTX_NOTE_SLIDE3" in (notes_p3[0].get("text") or "")

    slide_imgs = [b.get("slide_image_path") for b in blocks if b.get("slide_image_path")]
    assert len(slide_imgs) == 3, f"Expected 3 slide PNGs, got {len(slide_imgs)}"
    for p in slide_imgs:
        fp = Path(p)
        assert fp.is_file() and fp.read_bytes().startswith(b"\x89PNG\r\n\x1a\n")


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_08_cross_course_study_plan_scoped_search() -> None:
    """T3-08: Study plan linking courses A and B scopes rag_search exclusively to plan materials."""
    _run_rust_cross_layer("t3_08_cross_course_study_plan_scoped_search")


@pytest.mark.full
@pytest.mark.tier3
def test_t3_09_legacy_doc_error_propagation_end_to_end(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T3-09: Legacy .doc without soffice -> Rust legacy_format_needs_libreoffice -> Frontend guidance."""
    _run_driver_and_vitest(
        "T3-09",
        {"legacy_doc": e2e_fixtures["legacy_doc"]},
        tmp_path,
        extra_env=_env_without_soffice(),
    )


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_10_delete_material_cascades_plan_and_search() -> None:
    """T3-10: material_delete removes chunks from search and cleans plan_material links."""
    _run_rust_cross_layer("t3_10_delete_material_cascades_plan_and_search")


@pytest.mark.m1_frontend
@pytest.mark.tier3
def test_t3_11_bilingual_and_dark_theme_persistence_across_m1_views() -> None:
    """T3-11: zh-CN <-> en-US and dark theme persist across /courses, /plans, /files, and reader routes."""
    pnpm_bin = shutil.which("pnpm") or "pnpm"
    env = os.environ.copy()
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
            "../../tests/e2e/frontend/m1_views.test.tsx",
            "-t",
            "T3-11",
        ],
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    assert proc.returncode == 0, f"M1 Vitest T3-11 failed:\n{proc.stdout}\n{proc.stderr}"


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_12_model_caps_override_enables_direct_vision() -> None:
    """T3-12: Manual set_model_caps(vision=true) survives refetch and enables direct vision routing."""
    _run_rust_cross_layer("t3_12_model_caps_override_enables_direct_vision")


@pytest.mark.m1_sidecar
@pytest.mark.tier3
def test_t3_13_cross_format_bilingual_retrieval_en_zh(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T3-13: Parse EN PDF + bilingual DOCX + MD and verify cross-lingual bge-m3 alignment."""
    p_pdf = _collect_text(sidecar.call("parse", {"path": str(e2e_fixtures["digital_pdf"]), "kind": "pdf"})["result"]["doctree"])
    p_docx = _collect_text(sidecar.call("parse", {"path": str(e2e_fixtures["docx_syllabus"]), "kind": "docx"})["result"]["doctree"])
    p_md = _collect_text(sidecar.call("parse", {"path": str(e2e_fixtures["md_cheatsheet"]), "kind": "md"})["result"]["doctree"])
    assert "Eigenvalues" in p_pdf and "教学大纲" in p_docx and "KS_MD_OMEGA" in p_md

    embs = sidecar.call(
        "embed",
        {"texts": ["操作系统死锁预防", p_docx[:400], "Roman architecture aqueducts"]},
        timeout=120.0,
    )["result"]["embeddings"]
    assert _cosine(embs[0], embs[1]) > _cosine(embs[0], embs[2])


@pytest.mark.m1_sidecar
@pytest.mark.tier3
def test_t3_14_sidecar_restart_recovery_between_parses(e2e_fixtures: Dict[str, Path]) -> None:
    """T3-14: Killing sidecar process between parses recovers cleanly on respawn including RapidOCR."""
    with SidecarClient() as c1:
        r1 = c1.call("parse", {"path": str(e2e_fixtures["md_cheatsheet"]), "kind": "md"})
        assert "result" in r1
        c1.proc.kill()
        c1.proc.wait(timeout=5)

    with SidecarClient() as c2:
        r2 = c2.call("parse", {"path": str(e2e_fixtures["txt_bilingual"]), "kind": "txt"})
        assert "result" in r2
        r_ocr = c2.call(
            "parse",
            {"path": str(e2e_fixtures["scanned_pdf"]), "kind": "pdf", "ocr": "auto"},
            timeout=90.0,
        )
        assert "result" in r_ocr
        assert any(b.get("source") == "ocr" for b in _iter_blocks(r_ocr["result"]["doctree"]))


@pytest.mark.m1_rust
@pytest.mark.tier3
def test_t3_15_m0_playground_and_m1_import_db_coexistence() -> None:
    """T3-15: M0 provider/settings tables and M1 material/chunk tables coexist in one DB."""
    _run_rust_cross_layer("t3_15_m0_playground_and_m1_import_db_coexistence")


# ---------------------------------------------------------------------------
# Tier 4: Real-World Application Workloads (T4-01 .. T4-06)
# ---------------------------------------------------------------------------


@pytest.mark.full
@pytest.mark.tier4
def test_t4_01_cs_algorithms_course_multi_format_workflow(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-01: CS/Algorithms course (PDF + PPTX + MD) -> Rust+Sidecar import/search -> Frontend slide 3."""
    _run_driver_and_vitest(
        "T4-01",
        {
            "digital_pdf": e2e_fixtures["digital_pdf"],
            "pptx_with_notes": e2e_fixtures["pptx_with_notes"],
            "md_cheatsheet": e2e_fixtures["md_cheatsheet"],
        },
        tmp_path,
    )


@pytest.mark.full
@pytest.mark.tier4
def test_t4_02_stem_linear_algebra_scanned_plus_digital_vision_workflow(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-02: STEM scanned handout + digital textbook + Vision Bridge -> Frontend page 5 Taylor citation."""
    _run_driver_and_vitest(
        "T4-02",
        {
            "scanned_pdf": e2e_fixtures["scanned_pdf"],
            "calculus_pdf": e2e_fixtures["calculus_pdf"],
        },
        tmp_path,
    )


@pytest.mark.full
@pytest.mark.tier4
def test_t4_03_humanities_seminar_epub_plus_docx_syllabus(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-03: Humanities EPUB + DOCX + Single-File TXT Move -> Rust+Sidecar -> Frontend TextReader."""
    _run_driver_and_vitest(
        "T4-03",
        {
            "epub_monograph": e2e_fixtures["epub_monograph"],
            "docx_syllabus": e2e_fixtures["docx_syllabus"],
            "txt_bilingual": e2e_fixtures["txt_bilingual"],
        },
        tmp_path,
    )


@pytest.mark.full
@pytest.mark.tier4
def test_t4_04_final_exam_cross_course_study_plan_workflow(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-04: Cross-course study plan ('期末冲刺：高数 + 操作系统') -> PlanDetailPage search & jump."""
    _run_driver_and_vitest(
        "T4-04",
        {
            "calculus_pdf": e2e_fixtures["calculus_pdf"],
            "docx_syllabus": e2e_fixtures["docx_syllabus"],
        },
        tmp_path,
    )


@pytest.mark.full
@pytest.mark.tier4
def test_t4_05_offline_zero_key_single_file_local_ocr_and_embed(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-05: Zero-API-key offline workflow: single-file hybrid PDF -> RapidOCR -> promote -> Frontend."""
    _run_driver_and_vitest(
        "T4-05",
        {"hybrid_pdf": e2e_fixtures["hybrid_pdf"]},
        tmp_path,
    )


@pytest.mark.full
@pytest.mark.tier4
def test_t4_06_bilingual_switch_legacy_doc_guidance_and_shim_conversion(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T4-06: Legacy .doc error -> shimmed soffice cross-course dedup -> Frontend bilingual guidance & reader."""
    # Step 1: Verify real Rust import without soffice returns legacy_format_needs_libreoffice
    err_bridge = _run_driver(
        "T3-09",
        {"legacy_doc": e2e_fixtures["legacy_doc"]},
        tmp_path,
        extra_env=_env_without_soffice(),
        bridge_name="t4_06_err_bridge.json",
    )
    err_payload = json.loads(err_bridge.read_text(encoding="utf-8"))
    err_code = err_payload["importError"]["code"]
    assert err_code == "legacy_format_needs_libreoffice"

    # Step 2: Run full T4-06 with PATH-shimmed soffice -> cross-course SHA-256 dedup + Frontend verification
    shim_dir = tmp_path / "t4_06_shim"
    create_fake_soffice_shim(
        shim_dir,
        converted_docx=e2e_fixtures["docx_syllabus"],
        converted_pptx=e2e_fixtures["pptx_with_notes"],
        mode="success",
    )
    shim_env = {"PATH": f"{shim_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    bridge = _run_driver_and_vitest(
        "T4-06",
        {
            "legacy_doc": e2e_fixtures["legacy_doc"],
            "expected_error_code": err_code,
        },
        tmp_path,
        extra_env=shim_env,
    )
    assert bridge["extra"]["dedupSha256Match"] is True
