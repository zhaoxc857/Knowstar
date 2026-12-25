"""Generated fixtures exercise the Rust document parsers and OS OCR, not retired Python RPCs."""

from __future__ import annotations

import os
from pathlib import Path
import subprocess

import pytest

from fixtures.generate_fixtures import create_fake_soffice_shim
from integration.rust_runner import env_without_soffice, run_driver_json
from sidecar_e2e.rpc_client import REPO_ROOT
from sidecar_e2e.test_sidecar_parse import _collect_text, _iter_blocks, _iter_sections

pytestmark = [pytest.mark.m1_rust, pytest.mark.rust]


def _results(scenario: str, path: Path, files: dict[str, Path], env=None) -> dict:
    _, bridge = run_driver_json(scenario, files, path, extra_env=env)
    results = bridge["extra"]
    assert results.keys() == files.keys()
    return results


@pytest.fixture(scope="module")
def documents(e2e_fixtures, tmp_path_factory):
    keys = (
        "pptx_with_notes", "docx_syllabus", "epub_monograph", "md_cheatsheet",
        "txt_bilingual", "pptx_blank_shapes", "txt_bom_crlf", "txt_latin1", "epub_no_toc",
        "corrupt_pptx", "corrupt_docx", "corrupt_epub",
        "legacy_ppt", "legacy_doc", "legacy_upper_ppt", "legacy_upper_doc", "legacy_rtf_doc",
    )
    return _results(
        "M1-parse", tmp_path_factory.mktemp("rust_docs"),
        {key: e2e_fixtures[key] for key in keys}, env_without_soffice(),
    )


@pytest.mark.tier1
def test_pptx_notes_and_slide_rendering(documents):
    blocks = list(_iter_blocks(documents["pptx_with_notes"]))
    assert any(b["type"] == "notes" and b["page"] == 3 and "KS_PPTX_NOTE_SLIDE3" in b["text"] for b in blocks)
    slides = [Path(b["slide_image_path"]) for b in blocks if b.get("slide_image_path")]
    assert len(set(slides)) == 3
    assert all(p.read_bytes().startswith(b"\x89PNG\r\n\x1a\n") for p in slides)


@pytest.mark.tier1
def test_docx_headings_bilingual_and_table(documents):
    tree = documents["docx_syllabus"]
    assert len(list(_iter_sections(tree["sections"]))) >= 2
    assert "教学大纲" in _collect_text(tree) and "KS_DOCX_TOKEN" in _collect_text(tree)
    assert any(b["type"] == "table" and "KS_DOCX_TABLE_CELL" in b["text"] for b in _iter_blocks(tree))


@pytest.mark.tier1
def test_epub_chapters(documents):
    tree = documents["epub_monograph"]
    assert len(tree["sections"]) >= 2
    text = _collect_text(tree)
    assert text.index("KS_EPUB_CH1") < text.index("KS_EPUB_CH2")


@pytest.mark.tier1
def test_markdown_headings_code_table_math(documents):
    text = _collect_text(documents["md_cheatsheet"])
    assert all(term in text for term in ("Algorithms Cheat Sheet", "binary_search", "Merge Sort", "O(n^2)", "KS_MD_OMEGA"))


@pytest.mark.tier1
def test_txt_and_fixture_pass_rate(documents):
    text = _collect_text(documents["txt_bilingual"])
    assert "KS_TXT_NOTE" in text and "死锁" in text
    valid = [value for key, value in documents.items() if not key.startswith(("corrupt_", "legacy_"))]
    assert sum(bool(doc.get("sections")) for doc in valid) / len(valid) >= 0.95


@pytest.mark.tier2
def test_corrupt_archives(documents):
    for ext in ("pptx", "docx", "epub"):
        assert documents[f"corrupt_{ext}"]["error"] == "parse_failed"


@pytest.mark.tier2
def test_blank_pptx_without_notes(documents):
    tree = documents["pptx_blank_shapes"]
    assert tree["page_count"] == 2
    assert not any(b["type"] == "notes" for b in _iter_blocks(tree))


@pytest.mark.tier2
def test_txt_bom_crlf_latin1(documents):
    text = _collect_text(documents["txt_bom_crlf"])
    assert "Line one with BOM" in text and "中文" in text and "\ufeff" not in text
    assert "Café" in _collect_text(documents["txt_latin1"])


@pytest.mark.tier2
def test_epub_spine_without_toc(documents):
    text = _collect_text(documents["epub_no_toc"])
    assert text.index("KS_EPUB_CH1") < text.index("KS_EPUB_CH2")


@pytest.mark.tier1
def test_legacy_ppt_without_soffice(documents):
    assert documents["legacy_ppt"]["error"] == "legacy_format_needs_libreoffice"


@pytest.mark.tier1
def test_legacy_doc_without_soffice(documents):
    assert documents["legacy_doc"]["error"] == "legacy_format_needs_libreoffice"


@pytest.mark.tier2
def test_uppercase_legacy_extensions(documents):
    for ext in ("ppt", "doc"):
        assert documents[f"legacy_upper_{ext}"]["error"] == "legacy_format_needs_libreoffice"


@pytest.mark.tier2
def test_rtf_disguised_as_doc(documents):
    assert documents["legacy_rtf_doc"]["error"] == "legacy_format_needs_libreoffice"


def _legacy_with_soffice(tmp_path, fixtures, mode):
    shim = create_fake_soffice_shim(
        tmp_path / "bin", fixtures["docx_syllabus"], fixtures["pptx_with_notes"], mode
    )
    env = {"PATH": str(shim.parent) + os.pathsep + os.environ["PATH"], "KS_DISABLE_SOFFICE": "0"}
    return _results(
        "M1-parse", tmp_path,
        {key: fixtures[key] for key in ("legacy_ppt", "legacy_doc")}, env,
    )


@pytest.mark.tier1
def test_legacy_conversion(tmp_path, e2e_fixtures):
    output = _legacy_with_soffice(tmp_path, e2e_fixtures, "success")
    assert "KS_PPTX_NOTE_SLIDE3" in _collect_text(output["legacy_ppt"])
    assert "KS_DOCX_TOKEN" in _collect_text(output["legacy_doc"])


@pytest.mark.tier2
def test_failed_soffice(tmp_path, e2e_fixtures):
    for doc in _legacy_with_soffice(tmp_path, e2e_fixtures, "fail").values():
        assert doc["error"] == "parse_failed" and "Simulated soffice conversion failure" in doc["message"]


@pytest.mark.tier2
def test_soffice_timeout():
    # Only the Rust unit test can set the private converter timeout to 300 ms.
    name = "legacy_parser_returns_structured_libreoffice_error_and_handles_timeout_and_corrupt_archives"
    result = subprocess.run(
        ["cargo", "test", "-p", "knowstar", "--lib", name], cwd=REPO_ROOT,
        capture_output=True, encoding="utf-8", errors="replace",
    )
    assert result.returncode == 0 and f"{name} ... ok" in result.stdout, result.stdout + result.stderr


@pytest.fixture(scope="module")
def ocr(e2e_fixtures, tmp_path_factory):
    root = tmp_path_factory.mktemp("native_ocr")
    bad_image = root / "bad.png"
    bad_image.write_bytes(b"not an image")
    return _results("M1-ocr", root, {
        "a_english": e2e_fixtures["ocr_english_png"],
        "b_chinese": e2e_fixtures["ocr_chinese_png"],
        "blank": e2e_fixtures["ocr_blank_png"],
        "missing": root / "missing.png",
        "corrupt": bad_image,
    })


@pytest.mark.tier1
def test_ocr_english_image(ocr):
    page = ocr["a_english"]
    assert "EIGENVALUE" in page["text"].upper()
    assert page["blocks"] and all(len(b["bbox"]) == 4 and 0 <= b["confidence"] <= 1 for b in page["blocks"])


@pytest.mark.tier1
def test_ocr_chinese_image(ocr):
    text = ocr["b_chinese"]["text"].replace(" ", "")
    assert "特征" in text or "操作系统" in text, text


@pytest.mark.tier1
def test_ocr_batch_indices(ocr):
    assert [ocr[key]["page"] for key in ("a_english", "b_chinese", "blank")] == [1, 2, 3]


@pytest.mark.tier2
def test_ocr_blank_image(ocr):
    assert not ocr["blank"]["text"].strip() and not ocr["blank"]["blocks"]


@pytest.mark.tier2
def test_ocr_missing_file(ocr):
    assert ocr["missing"]["error"] == "file_not_found"


@pytest.mark.tier2
def test_ocr_corrupt_file(ocr):
    assert ocr["corrupt"]["error"] == "ocr_failed"
