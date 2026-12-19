"""Opaque-box stdio JSON-RPC 2.0 tests for slimmed ks_sidecar PDF parser.

Non-PDF formats (`pptx`, `docx`, `epub`, `md`, `txt`, `ppt`, `doc`) are parsed natively in
`knowstar_lib::parsers` (tested in `rust_e2e::slimming_r1_r4_e2e`) and must be deterministically
rejected with `unsupported_format` if sent to the slimmed PDF-only Python sidecar.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any, Dict, Iterator, List

import pytest

from sidecar_e2e.rpc_client import SidecarClient


def _iter_sections(sections: List[Dict[str, Any]]) -> Iterator[Dict[str, Any]]:
    for sec in sections:
        yield sec
        yield from _iter_sections(sec.get("children", []))


def _iter_blocks(doctree: Dict[str, Any]) -> Iterator[Dict[str, Any]]:
    for sec in _iter_sections(doctree.get("sections", [])):
        for blk in sec.get("blocks", []):
            yield blk


def _collect_text(doctree: Dict[str, Any]) -> str:
    parts: List[str] = []
    for sec in _iter_sections(doctree.get("sections", [])):
        if sec.get("title"):
            parts.append(str(sec["title"]))
        for blk in sec.get("blocks", []):
            if blk.get("text"):
                parts.append(str(blk["text"]))
    return "\n".join(parts)


def _assert_valid_doctree(doctree: Dict[str, Any], expected_kind: str) -> None:
    assert isinstance(doctree["title"], str)
    assert doctree["kind"] == expected_kind
    assert isinstance(doctree["page_count"], int) and doctree["page_count"] >= 1
    assert isinstance(doctree["sections"], list)
    assert isinstance(doctree.get("warnings", []), list)
    for sec in _iter_sections(doctree["sections"]):
        assert isinstance(sec["title"], str)
        assert isinstance(sec["level"], int) and sec["level"] >= 1
        assert isinstance(sec["page_start"], int) and sec["page_start"] >= 1
        assert isinstance(sec["page_end"], int) and sec["page_end"] >= sec["page_start"]
        for blk in sec.get("blocks", []):
            assert blk["type"] in {"text", "table", "image", "notes"}
            assert isinstance(blk["page"], int) and blk["page"] >= 1


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_1_parse_digital_pdf_doctree_and_progress(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-02-1: Multi-page digital PDF -> DocTree with headings, pages, native source, and progress notifications."""
    res = sidecar.call_with_notifications(
        "parse",
        {"path": str(e2e_fixtures["digital_pdf"]), "kind": "pdf", "ocr": "auto"},
    )
    assert "result" in res.response, res.response
    doctree = res.response["result"]["doctree"]
    _assert_valid_doctree(doctree, "pdf")
    assert doctree["page_count"] == 4
    full_text = _collect_text(doctree)
    assert "KS_PDF_PAGE2_BELLMAN" in full_text
    assert "KS_PDF_PAGE4_EIGEN" in full_text
    blocks = list(_iter_blocks(doctree))
    assert any(b.get("source") == "native" for b in blocks)
    progress_notes = [n for n in res.notifications if n.get("method") == "progress"]
    assert progress_notes, f"Expected progress notifications for PDF parse, got: {res.notifications}"
    for note in progress_notes:
        p = note["params"]
        assert {"id", "stage", "done", "total"} <= set(p.keys())
        assert isinstance(p["done"], int) and isinstance(p["total"], int)
        assert 0 <= p["done"] <= p["total"]
    assert progress_notes[-1]["params"]["done"] == progress_notes[-1]["params"]["total"]


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_6_pdf_fixture_pass_rate_and_non_pdf_rejection(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """All PDF fixtures parse cleanly on slimmed sidecar while non-PDF kinds return structured unsupported_format."""
    pdf_keys = ["digital_pdf", "calculus_pdf", "scanned_pdf", "hybrid_pdf"]
    for idx, key in enumerate(pdf_keys):
        stage_dir = tmp_path / f"stage_{idx}"
        resp = sidecar.call(
            "parse",
            {"path": str(e2e_fixtures[key]), "kind": "pdf", "ocr_staging_dir": str(stage_dir)},
            timeout=90.0,
        )
        assert "result" in resp, f"PDF fixture {key} failed: {resp}"
        _assert_valid_doctree(resp["result"]["doctree"], "pdf")

    for fixture_key, kind in [
        ("pptx_with_notes", "pptx"),
        ("docx_syllabus", "docx"),
        ("epub_monograph", "epub"),
        ("md_cheatsheet", "md"),
        ("txt_bilingual", "txt"),
        ("legacy_ppt", "ppt"),
        ("legacy_doc", "doc"),
    ]:
        err_resp = sidecar.call("parse", {"path": str(e2e_fixtures[fixture_key]), "kind": kind})
        assert "error" in err_resp, f"Expected slimmed sidecar to reject non-PDF kind {kind}"
        assert err_resp["error"].get("data", {}).get("error_code") == "unsupported_format"

    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_1_corrupt_truncated_pdf_resilience(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-02-1: Corrupt PDF returns structured JSON-RPC error without crashing process."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["corrupt_pdf"]), "kind": "pdf"})
    assert "error" in resp
    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_2_zero_byte_pdf_and_missing_file(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T2-M1-02-2: 0-byte PDF and missing file path fail cleanly without hanging."""
    resp_empty = sidecar.call("parse", {"path": str(e2e_fixtures["empty_pdf"]), "kind": "pdf"})
    assert "error" in resp_empty
    resp_missing = sidecar.call("parse", {"path": str(tmp_path / "does_not_exist.pdf"), "kind": "pdf"})
    assert "error" in resp_missing
    assert "result" in sidecar.call("ping")
