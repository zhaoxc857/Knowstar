"""Opaque-box sidecar E2E tests for M1-02 (DocTree parsers) and M1-03 (legacy .ppt/.doc)."""

from __future__ import annotations

import os
import shutil
import sys
from pathlib import Path
from typing import Any, Dict, Iterator, List

import pytest

E2E_ROOT = Path(__file__).resolve().parents[1]
if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from fixtures.generate_fixtures import create_fake_soffice_shim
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


# ---------------------------------------------------------------------------
# Tier 1: M1-02 Format Parsers (6 equivalence classes + >=95% pass rate)
# ---------------------------------------------------------------------------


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
    # Check progress notification contract (must be non-empty and complete at total)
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
def test_t1_m1_02_2_parse_pptx_speaker_notes_and_slide_render(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-M1-02-2: PPTX with speaker notes + render_slides=true outputs slide PNGs and notes blocks."""
    slides_dir = tmp_path / "slides_out"
    images_dir = tmp_path / "images_out"
    resp = sidecar.call(
        "parse",
        {
            "path": str(e2e_fixtures["pptx_with_notes"]),
            "kind": "pptx",
            "render_slides": True,
            "slides_out_dir": str(slides_dir),
            "images_out_dir": str(images_dir),
        },
        timeout=90.0,
    )
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "pptx")
    assert doctree["page_count"] == 3
    blocks = list(_iter_blocks(doctree))
    notes_blocks = [b for b in blocks if b["type"] == "notes"]
    assert notes_blocks, "Expected speaker notes blocks in PPTX DocTree"
    assert any("KS_PPTX_NOTE_SLIDE3" in (b.get("text") or "") and b["page"] == 3 for b in notes_blocks)
    slide_imgs = [b.get("slide_image_path") for b in blocks if b.get("slide_image_path")]
    assert len(slide_imgs) == 3, f"Expected 3 rendered slide images, got {len(slide_imgs)}: {slide_imgs}"
    assert all(Path(p).is_file() and Path(p).stat().st_size > 0 for p in slide_imgs)


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_3_parse_docx_headings_bilingual_and_table(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-02-3: DOCX with Heading1/Heading2, bilingual paragraphs, and table."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["docx_syllabus"]), "kind": "docx"})
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "docx")
    full_text = _collect_text(doctree)
    assert "KS_DOCX_TOKEN" in full_text
    assert "KS_DOCX_TABLE_CELL" in full_text
    assert "教学大纲" in full_text
    blocks = list(_iter_blocks(doctree))
    assert any(b["type"] == "table" for b in blocks)


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_4_parse_epub_toc_and_chapters(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-02-4: EPUB with TOC + multiple XHTML chapters."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["epub_monograph"]), "kind": "epub"})
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "epub")
    assert len(list(_iter_sections(doctree["sections"]))) >= 2
    full_text = _collect_text(doctree)
    assert "KS_EPUB_CH1" in full_text
    assert "KS_EPUB_CH2" in full_text


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_5_parse_markdown_headings_code_table_math(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-02-5: Markdown with ATX headings, table, fenced code, and LaTeX."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["md_cheatsheet"]), "kind": "md"})
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "md")
    full_text = _collect_text(doctree)
    assert "KS_MD_OMEGA" in full_text
    assert "算法速记" in full_text
    assert len(list(_iter_sections(doctree["sections"]))) >= 2


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_02_6_parse_txt_and_overall_fixture_pass_rate(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-02-6: Plain text bilingual UTF-8 and >= 95% pass rate across all valid format fixtures."""
    valid_keys = [
        ("digital_pdf", "pdf"),
        ("calculus_pdf", "pdf"),
        ("pptx_with_notes", "pptx"),
        ("docx_syllabus", "docx"),
        ("epub_monograph", "epub"),
        ("md_cheatsheet", "md"),
        ("txt_bilingual", "txt"),
    ]
    passed = 0
    for key, kind in valid_keys:
        resp = sidecar.call("parse", {"path": str(e2e_fixtures[key]), "kind": kind}, timeout=90.0)
        if "result" in resp and resp["result"].get("doctree", {}).get("page_count", 0) >= 1:
            passed += 1
    rate = passed / len(valid_keys)
    assert rate >= 0.95, f"Fixture parse pass rate {rate:.2%} below 95% ({passed}/{len(valid_keys)})"
    txt_resp = sidecar.call("parse", {"path": str(e2e_fixtures["txt_bilingual"]), "kind": "txt"})
    assert "KS_TXT_NOTE" in _collect_text(txt_resp["result"]["doctree"])


# ---------------------------------------------------------------------------
# Tier 2: M1-02 Parser Boundaries (6 cases)
# ---------------------------------------------------------------------------


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_1_corrupt_truncated_pdf_resilience(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-02-1: Corrupt PDF returns structured JSON-RPC error without crashing process."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["corrupt_pdf"]), "kind": "pdf"})
    assert "error" in resp
    ping_after = sidecar.call("ping")
    assert "result" in ping_after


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


@pytest.mark.m1_sidecar
@pytest.mark.tier2
@pytest.mark.parametrize(
    ("fixture_key", "kind"),
    [("corrupt_docx", "docx"), ("corrupt_pptx", "pptx"), ("corrupt_epub", "epub")],
)
def test_t2_m1_02_3_corrupt_zip_office_and_epub(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], fixture_key: str, kind: str
) -> None:
    """T2-M1-02-3: Corrupt ZIP disguised as .docx/.pptx/.epub returns error and leaves worker alive."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures[fixture_key]), "kind": kind})
    assert "error" in resp
    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_4_pptx_blank_and_no_notes_slides(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-02-4: PPTX with 0 speaker notes and blank/shapes-only slides parses without NoneType crash."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["pptx_blank_shapes"]), "kind": "pptx"})
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "pptx")
    assert doctree["page_count"] == 2


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_5_txt_bom_crlf_and_latin1_fallback(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-02-5: UTF-8 BOM + CRLF and non-UTF8 Latin-1 bytes decode gracefully."""
    resp_bom = sidecar.call("parse", {"path": str(e2e_fixtures["txt_bom_crlf"]), "kind": "txt"})
    assert "result" in resp_bom, resp_bom
    text_bom = _collect_text(resp_bom["result"]["doctree"])
    assert "Line one with BOM" in text_bom
    assert not text_bom.startswith("\ufeff")

    resp_l1 = sidecar.call("parse", {"path": str(e2e_fixtures["txt_latin1"]), "kind": "txt"})
    assert "result" in resp_l1, resp_l1
    assert "Caf" in _collect_text(resp_l1["result"]["doctree"])


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_02_6_epub_without_toc_falls_back_to_spine(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-02-6: EPUB omitting toc.ncx falls back to spine chapter order cleanly."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["epub_no_toc"]), "kind": "epub"})
    assert "result" in resp, resp
    full_text = _collect_text(resp["result"]["doctree"])
    assert "KS_EPUB_CH1" in full_text and "KS_EPUB_CH2" in full_text


# ---------------------------------------------------------------------------
# Tier 1 & Tier 2: M1-03 Legacy .ppt / .doc Handling
# ---------------------------------------------------------------------------


def _env_without_soffice() -> Dict[str, str]:
    """Filter PATH entries containing soffice just in case a host has it installed."""
    parts = [p for p in os.environ.get("PATH", "").split(os.pathsep) if not (Path(p) / "soffice").exists() and not (Path(p) / "soffice.exe").exists()]
    return {"PATH": os.pathsep.join(parts), "KS_DISABLE_SOFFICE": "1"}


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_03_1_legacy_ppt_without_soffice_returns_32010(e2e_fixtures: Dict[str, Path]) -> None:
    """T1-M1-03-1: Without soffice, parsing .ppt returns -32010 and data.error_code == legacy_format_needs_libreoffice."""
    with SidecarClient(env_overrides=_env_without_soffice()) as client:
        resp = client.call("parse", {"path": str(e2e_fixtures["legacy_ppt"]), "kind": "ppt"})
        assert "error" in resp
        assert resp["error"]["code"] == -32010
        assert resp["error"].get("data", {}).get("error_code") == "legacy_format_needs_libreoffice"


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_03_2_legacy_doc_without_soffice_returns_32010(e2e_fixtures: Dict[str, Path]) -> None:
    """T1-M1-03-2: Without soffice, parsing .doc returns -32010 and data.error_code == legacy_format_needs_libreoffice."""
    with SidecarClient(env_overrides=_env_without_soffice()) as client:
        resp = client.call("parse", {"path": str(e2e_fixtures["legacy_doc"]), "kind": "doc"})
        assert "error" in resp
        assert resp["error"]["code"] == -32010
        assert resp["error"].get("data", {}).get("error_code") == "legacy_format_needs_libreoffice"


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_03_3_legacy_conversion_with_path_shimmed_soffice(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-M1-03-3: With soffice on PATH (isolated temp shim), .doc and .ppt convert and parse into valid DocTree."""
    shim_dir = tmp_path / "shim_ok"
    create_fake_soffice_shim(
        shim_dir,
        converted_docx=e2e_fixtures["docx_syllabus"],
        converted_pptx=e2e_fixtures["pptx_with_notes"],
        mode="success",
    )
    env = {"PATH": f"{shim_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    assert shutil.which("soffice", path=env["PATH"]) is not None

    with SidecarClient(env_overrides=env) as client:
        r_doc = client.call("parse", {"path": str(e2e_fixtures["legacy_doc"]), "kind": "doc"})
        assert "result" in r_doc, r_doc
        assert "KS_DOCX_TOKEN" in _collect_text(r_doc["result"]["doctree"])

        r_ppt = client.call("parse", {"path": str(e2e_fixtures["legacy_ppt"]), "kind": "ppt"})
        assert "result" in r_ppt, r_ppt
        assert "KS_PPTX_NOTE_SLIDE3" in _collect_text(r_ppt["result"]["doctree"])


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_03_1_uppercase_ppt_and_doc_trigger_legacy_handling(e2e_fixtures: Dict[str, Path]) -> None:
    """T2-M1-03-1: Case-insensitive .PPT and .DOC without explicit kind still trigger -32010 legacy handling."""
    with SidecarClient(env_overrides=_env_without_soffice()) as client:
        for key in ("legacy_upper_ppt", "legacy_upper_doc"):
            resp = client.call("parse", {"path": str(e2e_fixtures[key])})
            assert resp["error"]["code"] == -32010
            assert resp["error"].get("data", {}).get("error_code") == "legacy_format_needs_libreoffice"


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_03_2_rtf_disguised_as_doc_without_soffice(e2e_fixtures: Dict[str, Path]) -> None:
    """T2-M1-03-2: Non-OLE2 / RTF file named .doc without soffice returns structured -32010 error."""
    with SidecarClient(env_overrides=_env_without_soffice()) as client:
        resp = client.call("parse", {"path": str(e2e_fixtures["legacy_rtf_doc"]), "kind": "doc"})
        assert resp["error"]["code"] == -32010
        assert resp["error"].get("data", {}).get("error_code") == "legacy_format_needs_libreoffice"


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_03_3_soffice_nonzero_exit_returns_structured_error(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T2-M1-03-3: Failing soffice subprocess returns structured JSON-RPC error without crashing sidecar."""
    shim_dir = tmp_path / "shim_fail"
    create_fake_soffice_shim(
        shim_dir,
        converted_docx=e2e_fixtures["docx_syllabus"],
        converted_pptx=e2e_fixtures["pptx_with_notes"],
        mode="fail",
    )
    env = {"PATH": f"{shim_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    with SidecarClient(env_overrides=env) as client:
        resp = client.call("parse", {"path": str(e2e_fixtures["legacy_doc"]), "kind": "doc"})
        assert "error" in resp
        assert resp["error"]["code"] != -32010 or resp["error"].get("data", {}).get("error_code") != "legacy_format_needs_libreoffice"
        assert "result" in client.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_03_4_soffice_timeout_returns_structured_error(
    e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T2-M1-03-4: Hung soffice subprocess is bounded by timeout and returns structured error."""
    shim_dir = tmp_path / "shim_timeout"
    create_fake_soffice_shim(
        shim_dir,
        converted_docx=e2e_fixtures["docx_syllabus"],
        converted_pptx=e2e_fixtures["pptx_with_notes"],
        mode="timeout",
    )
    env = {"PATH": f"{shim_dir}{os.pathsep}{os.environ.get('PATH', '')}"}
    with SidecarClient(env_overrides=env) as client:
        assert "result" in client.call("ping", timeout=30.0)
        resp = client.call("parse", {"path": str(e2e_fixtures["legacy_doc"]), "kind": "doc"}, timeout=150.0)
        assert "error" in resp
        assert "result" in client.call("ping")
