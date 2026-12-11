from __future__ import annotations

import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

import pytest

from ks_sidecar.parsers import _run_soffice_subprocess, parse_document
from ks_sidecar.rpc import RpcException

FIXTURES_DIR = Path(__file__).resolve().parent / "fixtures"

MODERN_FIXTURES: list[tuple[str, str]] = [
    ("sample.pdf", "pdf"),
    ("scanned.pdf", "pdf"),
    ("sample.pptx", "pptx"),
    ("sample.docx", "docx"),
    ("sample.epub", "epub"),
    ("sample.md", "md"),
    ("sample.txt", "txt"),
]


def _collect_blocks(sections: list[dict[str, Any]]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for sec in sections:
        out.extend(sec.get("blocks", []))
        out.extend(_collect_blocks(sec.get("children", [])))
    return out


def _collect_titles(sections: list[dict[str, Any]]) -> list[str]:
    titles: list[str] = []
    for sec in sections:
        titles.append(sec["title"])
        titles.extend(_collect_titles(sec.get("children", [])))
    return titles


def _assert_doctree_schema(doctree: dict[str, Any], expected_kind: str) -> None:
    assert isinstance(doctree["title"], str) and doctree["title"]
    assert doctree["kind"] == expected_kind
    assert doctree["lang"] is None or isinstance(doctree["lang"], str)
    assert isinstance(doctree["page_count"], int) and doctree["page_count"] >= 1
    assert isinstance(doctree["sections"], list) and len(doctree["sections"]) >= 1
    assert isinstance(doctree["warnings"], list)

    def check_section(sec: dict[str, Any]) -> None:
        assert isinstance(sec["title"], str) and sec["title"]
        assert isinstance(sec["level"], int) and sec["level"] >= 1
        assert isinstance(sec["page_start"], int) and sec["page_start"] >= 1
        assert isinstance(sec["page_end"], int) and sec["page_end"] >= sec["page_start"]
        for blk in sec["blocks"]:
            assert blk["type"] in ("text", "table", "image", "notes")
            assert isinstance(blk["page"], int) and blk["page"] >= 1
            if blk.get("bbox") is not None:
                assert len(blk["bbox"]) == 4
            assert blk.get("source") in (None, "native", "ocr", "vision")
        for child in sec["children"]:
            check_section(child)

    for section in doctree["sections"]:
        check_section(section)


def _rpc_parse_with_progress(params: dict[str, Any]) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    proc = subprocess.Popen(
        [sys.executable, "-m", "ks_sidecar"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    progress_events: list[dict[str, Any]] = []
    try:
        assert proc.stdin is not None
        assert proc.stdout is not None
        proc.stdin.write(
            json.dumps({"jsonrpc": "2.0", "id": 42, "method": "parse", "params": params}) + "\n"
        )
        proc.stdin.flush()

        result_msg: dict[str, Any] | None = None
        while True:
            line = proc.stdout.readline()
            assert line, f"sidecar exited prematurely; stderr={proc.stderr.read() if proc.stderr else ''}"
            msg = json.loads(line)
            if "id" not in msg and msg.get("method") == "progress":
                progress_events.append(msg)
                continue
            result_msg = msg
            break

        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 43, "method": "shutdown"}) + "\n")
        proc.stdin.flush()
        proc.stdout.readline()
        assert proc.wait(timeout=10) == 0
        assert result_msg is not None
        return result_msg, progress_events
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)


def test_fixture_suite_pass_rate_and_doctree_snapshots(tmp_path: Path) -> None:
    passed = 0
    total = len(MODERN_FIXTURES)

    for filename, expected_kind in MODERN_FIXTURES:
        path = FIXTURES_DIR / filename
        assert path.is_file(), f"Missing fixture: {path}"
        slides_dir = tmp_path / f"{path.stem}_slides"
        images_dir = tmp_path / f"{path.stem}_images"

        doctree = parse_document(
            path,
            ocr="off" if filename == "scanned.pdf" else "auto",
            render_slides=(expected_kind == "pptx"),
            slides_out_dir=slides_dir if expected_kind == "pptx" else None,
            images_out_dir=images_dir,
        )
        _assert_doctree_schema(doctree, expected_kind)
        passed += 1

    pass_rate = passed / total
    assert pass_rate >= 0.95


def test_pdf_toc_bilingual_and_tables() -> None:
    resp, progress = _rpc_parse_with_progress({"path": str(FIXTURES_DIR / "sample.pdf"), "ocr": "off"})
    assert "result" in resp
    doctree = resp["result"]["doctree"]
    _assert_doctree_schema(doctree, "pdf")
    assert doctree["title"] == "KnowStar Sample PDF"
    assert doctree["page_count"] == 3
    assert doctree["lang"] == "zh-en"

    titles = _collect_titles(doctree["sections"])
    assert "Chapter 1 Introduction" in titles
    assert "Section 1.1 Overview" in titles
    assert "Chapter 2 机器学习与向量检索" in titles
    assert "Chapter 3 Metrics Summary" in titles

    blocks = _collect_blocks(doctree["sections"])
    combined = "\n".join(b.get("text") or "" for b in blocks)
    assert "hybrid retrieval" in combined
    assert "梯度下降算法" in combined
    assert "Recall@10" in combined

    assert len(progress) >= 2
    for evt in progress:
        assert "id" not in evt
        assert evt["params"]["id"] == "42"
        assert evt["params"]["stage"] == "parse"


def test_pptx_notes_tables_images_and_slide_rendering(tmp_path: Path) -> None:
    slides_dir = tmp_path / "slides"
    images_dir = tmp_path / "images"
    doctree = parse_document(
        FIXTURES_DIR / "sample.pptx",
        render_slides=True,
        slides_out_dir=slides_dir,
        images_out_dir=images_dir,
    )
    _assert_doctree_schema(doctree, "pptx")
    assert doctree["page_count"] == 3
    assert len(doctree["sections"]) == 3

    blocks = _collect_blocks(doctree["sections"])
    assert any(b["type"] == "notes" and "Hybrid RRF" in (b["text"] or "") for b in blocks)
    assert any(b["type"] == "table" and "NDCG@10" in (b["text"] or "") for b in blocks)
    assert any(
        b["type"] == "image" and b["image_path"] and Path(b["image_path"]).is_file()
        for b in blocks
    )

    slide_images = [
        Path(b["slide_image_path"])
        for sec in doctree["sections"]
        for b in sec["blocks"]
        if b.get("slide_image_path")
    ]
    assert len(slide_images) == 3
    for png in slide_images:
        assert png.is_file() and png.stat().st_size > 1000


def test_docx_epub_md_txt_parsers() -> None:
    docx_tree = parse_document(FIXTURES_DIR / "sample.docx")
    _assert_doctree_schema(docx_tree, "docx")
    docx_titles = _collect_titles(docx_tree["sections"])
    assert "Course Syllabus" in docx_titles
    assert "Grading Policy" in docx_titles
    docx_blocks = _collect_blocks(docx_tree["sections"])
    assert any(b["type"] == "table" and "Assignments" in (b["text"] or "") for b in docx_blocks)

    epub_tree = parse_document(FIXTURES_DIR / "sample.epub")
    _assert_doctree_schema(epub_tree, "epub")
    assert epub_tree["page_count"] >= 2
    epub_text = "\n".join(b.get("text") or "" for b in _collect_blocks(epub_tree["sections"]))
    assert "RapidOCR" in epub_text
    assert "BGE-M3" in epub_text

    md_tree = parse_document(FIXTURES_DIR / "sample.md")
    _assert_doctree_schema(md_tree, "md")
    md_blocks = _collect_blocks(md_tree["sections"])
    assert any(b["type"] == "table" and "PyMuPDF" in (b["text"] or "") for b in md_blocks)
    assert any("hello knowstar" in (b.get("text") or "") for b in md_blocks)

    txt_tree = parse_document(FIXTURES_DIR / "sample.txt")
    _assert_doctree_schema(txt_tree, "txt")
    txt_titles = _collect_titles(txt_tree["sections"])
    assert any("Introduction" in t for t in txt_titles)
    assert any("向量索引" in t for t in txt_titles)


@pytest.mark.parametrize("legacy_name", ["legacy.doc", "legacy.ppt"])
def test_legacy_formats_without_libreoffice_return_structured_error(
    monkeypatch: pytest.MonkeyPatch,
    legacy_name: str,
) -> None:
    monkeypatch.setattr("ks_sidecar.parsers.find_soffice", lambda: None)
    with pytest.raises(RpcException) as exc_info:
        parse_document(FIXTURES_DIR / legacy_name)
    assert exc_info.value.code == -32010
    assert exc_info.value.data == {"error_code": "legacy_format_needs_libreoffice"}


def test_consecutive_headings_preserved_in_markdown(tmp_path: Path) -> None:
    md_path = tmp_path / "consec.md"
    md_path.write_text(
        "# H1\n\n## H2\n\nBody under H2.\n\n# Part Two\n\n## Part Two A\n\n### Trailing Heading\n",
        encoding="utf-8",
    )
    doctree = parse_document(md_path)
    _assert_doctree_schema(doctree, "md")

    roots = doctree["sections"]
    assert [sec["title"] for sec in roots] == ["H1", "Part Two"]
    assert roots[0]["level"] == 1
    assert [c["title"] for c in roots[0]["children"]] == ["H2"]
    assert roots[0]["children"][0]["level"] == 2
    assert any("Body under H2." in (b.get("text") or "") for b in roots[0]["children"][0]["blocks"])

    assert [c["title"] for c in roots[1]["children"]] == ["Part Two A"]
    assert [c["title"] for c in roots[1]["children"][0]["children"]] == ["Trailing Heading"]


def test_consecutive_headings_preserved_in_docx(tmp_path: Path) -> None:
    from docx import Document

    docx_path = tmp_path / "consec.docx"
    doc = Document()
    doc.add_heading("Parent Heading One", level=1)
    doc.add_heading("Child Heading One-One", level=2)
    doc.add_paragraph("Body under child heading.")
    doc.add_heading("Part Two", level=1)
    doc.add_heading("Part Two A", level=2)
    doc.add_paragraph("Body under part two A.")
    doc.save(str(docx_path))

    doctree = parse_document(docx_path)
    _assert_doctree_schema(doctree, "docx")

    roots = doctree["sections"]
    assert [sec["title"] for sec in roots] == ["Parent Heading One", "Part Two"]
    assert [c["title"] for c in roots[0]["children"]] == ["Child Heading One-One"]
    assert any("Body under child heading." in (b.get("text") or "") for b in roots[0]["children"][0]["blocks"])
    assert [c["title"] for c in roots[1]["children"]] == ["Part Two A"]
    assert any("Body under part two A." in (b.get("text") or "") for b in roots[1]["children"][0]["blocks"])


def test_consecutive_headings_preserved_in_txt(tmp_path: Path) -> None:
    txt_path = tmp_path / "consec.txt"
    txt_path.write_text(
        "Chapter 1\n\n1.1 Sub\n\nBody text under 1.1.\n\nChapter 2\n",
        encoding="utf-8",
    )
    doctree = parse_document(txt_path)
    _assert_doctree_schema(doctree, "txt")

    titles = _collect_titles(doctree["sections"])
    assert titles == ["Chapter 1", "1.1 Sub", "Chapter 2"]
    blocks = _collect_blocks(doctree["sections"])
    assert any("Body text under 1.1." in (b.get("text") or "") for b in blocks)


def test_pptx_group_shape_extraction(tmp_path: Path) -> None:
    from pptx import Presentation
    from pptx.util import Inches

    pptx_path = tmp_path / "grouped.pptx"
    prs = Presentation()
    slide = prs.slides.add_slide(prs.slide_layouts[6])
    outer_group = slide.shapes.add_group_shape()
    tb = outer_group.shapes.add_textbox(Inches(1), Inches(1), Inches(4), Inches(1))
    tb.text_frame.text = "Text Inside Group Shape"
    inner_group = outer_group.shapes.add_group_shape()
    tb_nested = inner_group.shapes.add_textbox(Inches(1), Inches(2), Inches(4), Inches(1))
    tb_nested.text_frame.text = "Nested Group Text"
    prs.save(str(pptx_path))

    slides_dir = tmp_path / "slides"
    doctree = parse_document(pptx_path, render_slides=True, slides_out_dir=slides_dir)
    _assert_doctree_schema(doctree, "pptx")

    combined = "\n".join(b.get("text") or "" for b in _collect_blocks(doctree["sections"]))
    assert "Text Inside Group Shape" in combined
    assert "Nested Group Text" in combined
    assert (slides_dir / "slide_1.png").is_file()


def test_markdown_nested_lists_and_blockquotes_no_duplicate_blocks(tmp_path: Path) -> None:
    md_path = tmp_path / "nested.md"
    md_path.write_text(
        "# Lists\n\n"
        "- Outer 1\n"
        "  - Inner 1\n"
        "- Outer 2\n\n"
        "# Ordered\n\n"
        "1. First\n"
        "   1. Sub\n"
        "2. Second\n\n"
        "# Quotes\n\n"
        "> Outer quote\n"
        ">\n"
        "> > Inner quote\n"
        ">\n"
        "> Trailing quote\n",
        encoding="utf-8",
    )
    doctree = parse_document(md_path)
    _assert_doctree_schema(doctree, "md")

    sections = doctree["sections"]
    assert [s["title"] for s in sections] == ["Lists", "Ordered", "Quotes"]

    list_blocks = sections[0]["blocks"]
    assert len(list_blocks) == 1
    assert "Outer 1" in (list_blocks[0]["text"] or "")
    assert "Inner 1" in (list_blocks[0]["text"] or "")
    assert "Outer 2" in (list_blocks[0]["text"] or "")

    ordered_blocks = sections[1]["blocks"]
    assert len(ordered_blocks) == 1
    assert "First" in (ordered_blocks[0]["text"] or "")
    assert "Sub" in (ordered_blocks[0]["text"] or "")
    assert "Second" in (ordered_blocks[0]["text"] or "")

    quote_blocks = sections[2]["blocks"]
    assert len(quote_blocks) == 1
    assert "Outer quote" in (quote_blocks[0]["text"] or "")
    assert "Inner quote" in (quote_blocks[0]["text"] or "")
    assert "Trailing quote" in (quote_blocks[0]["text"] or "")


def _is_pid_alive(pid: int) -> bool:
    if os.name == "nt":
        import ctypes  # noqa: PLC0415

        PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
        STILL_ACTIVE = 259
        kernel32 = ctypes.windll.kernel32
        handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            return False
        try:
            exit_code = ctypes.c_ulong()
            if kernel32.GetExitCodeProcess(handle, ctypes.byref(exit_code)) == 0:
                return False
            return exit_code.value == STILL_ACTIVE
        finally:
            kernel32.CloseHandle(handle)
    proc_stat = Path(f"/proc/{pid}/stat")
    if proc_stat.is_file():
        try:
            stat_text = proc_stat.read_text(encoding="utf-8", errors="ignore")
            rparen = stat_text.rfind(")")
            if rparen != -1:
                fields = stat_text[rparen + 1 :].split()
                if fields and fields[0] in ("Z", "X"):
                    return False
        except OSError:
            return False
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def test_run_soffice_subprocess_timeout_kills_process_tree(tmp_path: Path) -> None:
    child_pid_file = tmp_path / "child.pid"
    parent_script = tmp_path / "spawn_and_sleep.py"
    parent_script.write_text(
        "import pathlib, subprocess, sys, time\n"
        "child = subprocess.Popen([sys.executable, '-S', '-c', 'import time; time.sleep(30)'])\n"
        f"pathlib.Path({repr(str(child_pid_file))}).write_text(str(child.pid), encoding='utf-8')\n"
        "time.sleep(30)\n",
        encoding="utf-8",
    )

    child_pid: int | None = None
    start = time.monotonic()
    try:
        with pytest.raises(RpcException) as exc_info:
            _run_soffice_subprocess([sys.executable, "-S", str(parent_script)], timeout=2.0)
        elapsed = time.monotonic() - start
        assert exc_info.value.code == -32015
        assert exc_info.value.data == {"error_code": "parse_failed"}
        assert elapsed < 10.0
        assert child_pid_file.is_file()
        child_pid = int(child_pid_file.read_text(encoding="utf-8").strip())
        deadline = time.monotonic() + 2.0
        while _is_pid_alive(child_pid) and time.monotonic() < deadline:
            time.sleep(0.05)
        assert not _is_pid_alive(child_pid)
    finally:
        if child_pid is not None and _is_pid_alive(child_pid):
            if os.name == "nt":
                subprocess.run(["taskkill", "/F", "/PID", str(child_pid)], capture_output=True, check=False)
            else:
                import signal  # noqa: PLC0415

                os.kill(child_pid, signal.SIGKILL)


def test_zero_page_pdf_and_zero_slide_pptx_emit_terminal_progress(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from pptx import Presentation

    empty_pptx = tmp_path / "empty.pptx"
    Presentation().save(str(empty_pptx))
    pptx_events: list[tuple[str, int, int]] = []
    pptx_tree = parse_document(
        empty_pptx,
        render_slides=False,
        emit_progress=lambda stage, done, total: pptx_events.append((stage, done, total)),
    )
    _assert_doctree_schema(pptx_tree, "pptx")
    assert ("parse", 0, 1) in pptx_events
    assert pptx_events[-1] == ("parse", 1, 1)

    dummy_pdf = tmp_path / "empty.pdf"
    dummy_pdf.write_bytes(b"%PDF-1.4\n")

    class _EmptyPdfDoc:
        metadata: dict[str, str] = {"title": "Zero Page"}

        def __len__(self) -> int:
            return 0

        def get_toc(self, simple: bool = True) -> list[Any]:
            return []

        def __enter__(self) -> "_EmptyPdfDoc":
            return self

        def __exit__(self, *args: object) -> None:
            return None

    import pymupdf  # noqa: PLC0415

    monkeypatch.setattr(pymupdf, "open", lambda *_a, **_kw: _EmptyPdfDoc())
    pdf_events: list[tuple[str, int, int]] = []
    pdf_tree = parse_document(
        dummy_pdf,
        ocr="off",
        emit_progress=lambda stage, done, total: pdf_events.append((stage, done, total)),
    )
    _assert_doctree_schema(pdf_tree, "pdf")
    assert ("parse", 0, 1) in pdf_events
    assert pdf_events[-1] == ("parse", 1, 1)


def test_pdf_ocr_rasterization_caps_max_dimension_to_3200px(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import pymupdf  # noqa: PLC0415

    big_pdf = tmp_path / "blueprint.pdf"
    doc = pymupdf.open()
    doc.new_page(width=4000, height=3000)
    doc.save(str(big_pdf))
    doc.close()

    captured_dims: list[tuple[int, int]] = []

    def fake_ocr(img_input: Any) -> dict[str, Any]:
        import io  # noqa: PLC0415
        import numpy as np  # noqa: PLC0415
        from PIL import Image  # noqa: PLC0415

        if isinstance(img_input, np.ndarray):
            h, w = img_input.shape[:2]
            captured_dims.append((w, h))
        else:
            with Image.open(io.BytesIO(img_input)) as img:
                captured_dims.append(img.size)
        return {"text": "Blueprint OCR", "blocks": [{"text": "Blueprint OCR", "bbox": [0, 0, 100, 50]}]}

    monkeypatch.setattr("ks_sidecar.ocr.ocr_image", fake_ocr)
    doctree = parse_document(big_pdf, ocr="force")
    _assert_doctree_schema(doctree, "pdf")
    assert len(captured_dims) == 1
    w, h = captured_dims[0]
    assert max(w, h) <= 3200
    assert w > 0 and h > 0


def test_title_hint_preserves_original_stem_for_metalless_docs(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415
    from docx import Document  # noqa: PLC0415

    uuid_stem = "01941234-5678-7abc-8def-0123456789ab"

    pdf_path = tmp_path / f"{uuid_stem}.pdf"
    doc = pymupdf.open()
    page = doc.new_page()
    page.insert_text((72, 72), "Metadata-less PDF body text.")
    doc.set_metadata({})
    doc.save(str(pdf_path))
    doc.close()

    docx_path = tmp_path / f"{uuid_stem}.docx"
    d = Document()
    d.core_properties.title = ""
    d.add_paragraph("Metadata-less DOCX body text.")
    d.save(str(docx_path))

    md_path = tmp_path / f"{uuid_stem}.md"
    md_path.write_text("Headingless markdown paragraph.", encoding="utf-8")

    txt_path = tmp_path / f"{uuid_stem}.txt"
    txt_path.write_text("Headingless plain text paragraph.", encoding="utf-8")

    for p in (pdf_path, docx_path, md_path, txt_path):
        doctree = parse_document(p, ocr="off", title_hint="Lecture 1")
        _assert_doctree_schema(doctree, p.suffix.lstrip("."))
        assert doctree["title"] == "Lecture 1"
        assert uuid_stem not in _collect_titles(doctree["sections"])
        if p.suffix != ".pdf":
            assert doctree["sections"][0]["title"] == "Lecture 1"


def test_empty_docx_and_empty_spine_epub_emit_terminal_progress(tmp_path: Path) -> None:
    from docx import Document  # noqa: PLC0415
    from ebooklib import epub  # noqa: PLC0415

    empty_docx = tmp_path / "empty_body.docx"
    doc = Document()
    doc._body.clear_content()
    doc.save(str(empty_docx))

    docx_events: list[tuple[str, int, int]] = []
    docx_tree = parse_document(
        empty_docx,
        emit_progress=lambda stage, done, total: docx_events.append((stage, done, total)),
    )
    _assert_doctree_schema(docx_tree, "docx")
    assert ("parse", 0, 1) in docx_events
    assert docx_events[-1] == ("parse", 1, 1)

    empty_epub = tmp_path / "empty_spine.epub"
    book = epub.EpubBook()
    book.set_identifier("empty-spine")
    book.set_title("Empty Spine")
    book.set_language("en")
    book.add_item(epub.EpubNcx())
    book.add_item(epub.EpubNav())
    book.spine = []
    epub.write_epub(str(empty_epub), book)

    epub_events: list[tuple[str, int, int]] = []
    epub_tree = parse_document(
        empty_epub,
        emit_progress=lambda stage, done, total: epub_events.append((stage, done, total)),
    )
    _assert_doctree_schema(epub_tree, "epub")
    assert ("parse", 0, 1) in epub_events
    assert epub_events[-1] == ("parse", 1, 1)


def test_ks_disable_soffice_env_overrides_discovery(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from ks_sidecar.parsers import find_soffice  # noqa: PLC0415

    fake_bin = tmp_path / ("soffice.exe" if os.name == "nt" else "soffice")
    fake_bin.write_text("", encoding="utf-8")
    monkeypatch.setenv("PATH", str(tmp_path))
    monkeypatch.setenv("KS_DISABLE_SOFFICE", "1")
    assert find_soffice() is None


def test_hybrid_scanned_pdf_with_header_triggers_auto_ocr(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import io  # noqa: PLC0415
    import numpy as np  # noqa: PLC0415
    import pymupdf  # noqa: PLC0415
    from PIL import Image  # noqa: PLC0415

    hybrid_pdf = tmp_path / "hybrid_scan.pdf"
    img = Image.new("RGB", (800, 1000), color=(255, 255, 255))
    buf = io.BytesIO()
    img.save(buf, format="PNG")

    doc = pymupdf.open()
    page = doc.new_page(width=600, height=800)
    # Add >30 chars of native header/footer text so old len(native_plain) < 30 missed it
    page.insert_text((40, 30), "University Lecture Notes Chapter 1 - Header Watermark")
    page.insert_image(pymupdf.Rect(20, 60, 580, 760), stream=buf.getvalue())
    doc.save(str(hybrid_pdf))
    doc.close()

    ocr_calls: list[tuple[int, int, int]] = []

    def fake_ocr(img_input: Any) -> dict[str, Any]:
        assert isinstance(img_input, np.ndarray)
        ocr_calls.append(img_input.shape)
        return {
            "text": "Scanned Body Formula E=mc^2",
            "blocks": [{"text": "Scanned Body Formula E=mc^2", "bbox": [10, 10, 200, 40]}],
        }

    monkeypatch.setattr("ks_sidecar.ocr.ocr_image", fake_ocr)
    doctree = parse_document(hybrid_pdf, ocr="auto")
    _assert_doctree_schema(doctree, "pdf")
    assert len(ocr_calls) == 1
    ocr_texts = [
        blk["text"]
        for sec in doctree["sections"]
        for blk in sec["blocks"]
        if blk.get("source") == "ocr" and blk.get("text")
    ]
    assert any("Scanned Body Formula" in t for t in ocr_texts)


def test_single_pass_pdf_markdown_and_heading_parity(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415
    from ks_sidecar.parsers import (  # noqa: PLC0415
        _extract_pdf_page_markdown,
        _extract_pdf_page_markdown_from_dict,
        _pdf_dict_flags,
    )

    sample = Path(__file__).resolve().parent / "fixtures" / "sample.pdf"
    if sample.is_file():
        doctree = parse_document(sample, ocr="off")
        _assert_doctree_schema(doctree, "pdf")
        assert len(doctree["sections"]) >= 1

    pdf_path = tmp_path / "heading_parity.pdf"
    doc = pymupdf.open()
    page = doc.new_page()
    page.insert_text((72, 72), "Chapter 1 Overview", fontsize=22)
    page.insert_text((72, 120), "This is normal body text in the paragraph.", fontsize=11)
    page.insert_text((72, 145), "Second normal body line to establish 11pt median.", fontsize=11)
    doc.save(str(pdf_path))
    doc.close()

    with pymupdf.open(str(pdf_path)) as reopened:
        md_wrapper = _extract_pdf_page_markdown(reopened, 0)
        td = reopened[0].get_text("dict", flags=_pdf_dict_flags(pymupdf))
        md_single, plain_single = _extract_pdf_page_markdown_from_dict(td)
        assert md_wrapper == md_single
        assert "## Chapter 1 Overview" in md_single
        assert "This is normal body text" in plain_single


def test_prepare_vision_image_downscales_large_photo(tmp_path: Path) -> None:
    import base64  # noqa: PLC0415
    import io  # noqa: PLC0415
    from PIL import Image  # noqa: PLC0415
    from ks_sidecar.parsers import prepare_vision_image  # noqa: PLC0415

    large_path = tmp_path / "large.png"
    Image.new("RGB", (2800, 2100), color=(40, 120, 200)).save(large_path, format="PNG")
    prepared = prepare_vision_image(large_path, max_dim=1280)
    assert prepared["downscaled"] is True
    assert prepared["mime"] == "image/jpeg"
    assert max(prepared["width"], prepared["height"]) <= 1280
    decoded = base64.b64decode(prepared["data_base64"])
    with Image.open(io.BytesIO(decoded)) as out_img:
        assert max(out_img.size) <= 1280


def test_run_soffice_subprocess_passes_stdin_devnull(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    real_popen = subprocess.Popen
    real_run = subprocess.run
    popen_stdins: list[Any] = []
    run_stdins: list[Any] = []

    def spy_popen(*args: Any, **kwargs: Any) -> subprocess.Popen[Any]:
        popen_stdins.append(kwargs.get("stdin"))
        return real_popen(*args, **kwargs)

    def spy_run(*args: Any, **kwargs: Any) -> subprocess.CompletedProcess[Any]:
        run_stdins.append(kwargs.get("stdin"))
        return real_run(*args, **kwargs)

    monkeypatch.setattr(subprocess, "Popen", spy_popen)
    monkeypatch.setattr(subprocess, "run", spy_run)

    ok_res = _run_soffice_subprocess(
        [sys.executable, "-c", "print('ok')"],
        timeout=5.0,
    )
    assert ok_res.returncode == 0
    assert ok_res.stdout.strip() == "ok"
    assert popen_stdins == [subprocess.DEVNULL]

    with pytest.raises(RpcException) as exc_info:
        _run_soffice_subprocess(
            [sys.executable, "-c", "import time; time.sleep(30)"],
            timeout=0.2,
        )
    assert exc_info.value.code == -32015
    assert len(popen_stdins) >= 2
    assert all(val == subprocess.DEVNULL for val in popen_stdins)
    if os.name == "nt":
        assert run_stdins == [subprocess.DEVNULL]


def test_run_soffice_subprocess_no_stdin_pipe_deadlock_in_thread_pool() -> None:
    sidecar_dir = Path(__file__).resolve().parents[1]
    driver = "\n".join(
        [
            "import concurrent.futures, sys, threading, time",
            "from ks_sidecar.parsers import _run_soffice_subprocess",
            "ready = threading.Event()",
            "def worker() -> None:",
            "    ready.wait(timeout=5.0)",
            "    time.sleep(0.1)",
            "    res = _run_soffice_subprocess([sys.executable, '-c', \"print('soffice-ok')\"], timeout=5.0)",
            "    sys.stdout.write(f'worker_done:{res.returncode}:{res.stdout.strip()}\\n')",
            "    sys.stdout.flush()",
            "with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:",
            "    fut = pool.submit(worker)",
            "    sys.stdout.write('ready\\n')",
            "    sys.stdout.flush()",
            "    ready.set()",
            "    line = sys.stdin.readline()",
            "    sys.stdout.write(f'stdin_read:{line.strip()}\\n')",
            "    sys.stdout.flush()",
            "    fut.result(timeout=5.0)",
        ]
    )

    proc = subprocess.Popen(
        [sys.executable, "-u", "-c", driver],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        cwd=str(sidecar_dir),
    )
    assert proc.stdin is not None
    assert proc.stdout is not None
    assert proc.stderr is not None

    lines: queue.Queue[str] = queue.Queue()

    def _reader() -> None:
        assert proc.stdout is not None
        for line in proc.stdout:
            lines.put(line.rstrip("\r\n"))

    reader = threading.Thread(target=_reader, daemon=True)
    reader.start()

    try:
        first = lines.get(timeout=5.0)
        assert first == "ready"

        worker_line = lines.get(timeout=5.0)
        assert worker_line == "worker_done:0:soffice-ok"

        proc.stdin.write("unblock\n")
        proc.stdin.flush()

        ack = lines.get(timeout=5.0)
        assert ack == "stdin_read:unblock"
        assert proc.wait(timeout=5.0) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5.0)
        for pipe in (proc.stdin, proc.stdout, proc.stderr):
            try:
                pipe.close()
            except OSError:
                pass
        reader.join(timeout=2.0)


def test_epub_nested_list_and_blockquote_no_duplication(tmp_path: Path) -> None:
    from ebooklib import epub  # noqa: PLC0415

    epub_path = tmp_path / "nested_blocks.epub"
    book = epub.EpubBook()
    book.set_identifier("knowstar-epub-nested-test")
    book.set_title("Nested Block Test")
    book.set_language("en")

    chap = epub.EpubHtml(title="Chapter One", file_name="chap_01.xhtml", lang="en")
    chap.content = (
        "<html><body>"
        "<h1>Chapter One</h1>"
        "<ul>"
        "<li><p>UNIQUE_LI_PARA_ALPHA</p></li>"
        "<li>UNIQUE_OUTER_LI<ul><li><p>UNIQUE_NESTED_LI_BETA</p></li></ul></li>"
        "</ul>"
        "<blockquote><p>UNIQUE_BLOCKQUOTE_GAMMA</p><p>UNIQUE_BLOCKQUOTE_DELTA</p></blockquote>"
        "<table><tr><th>Col</th></tr><tr><td><p>UNIQUE_TABLE_CELL_EPSILON</p></td></tr></table>"
        "</body></html>"
    )
    book.add_item(chap)
    book.toc = (epub.Link("chap_01.xhtml", "Chapter One", "chap_01"),)
    book.spine = ["nav", chap]
    book.add_item(epub.EpubNcx())
    book.add_item(epub.EpubNav())
    epub.write_epub(str(epub_path), book)

    doctree = parse_document(epub_path)
    _assert_doctree_schema(doctree, "epub")
    blocks = _collect_blocks(doctree["sections"])
    combined = "\n".join(b.get("text") or "" for b in blocks)

    assert combined.count("UNIQUE_LI_PARA_ALPHA") == 1
    assert combined.count("UNIQUE_OUTER_LI") == 1
    assert combined.count("UNIQUE_NESTED_LI_BETA") == 1
    assert combined.count("UNIQUE_BLOCKQUOTE_GAMMA") == 1
    assert combined.count("UNIQUE_BLOCKQUOTE_DELTA") == 1
    assert combined.count("UNIQUE_TABLE_CELL_EPSILON") == 1


def test_two_column_academic_pdf_reading_order(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415
    from ks_sidecar.parsers import clear_parse_cache  # noqa: PLC0415

    clear_parse_cache()
    pdf_path = tmp_path / "two_column_paper.pdf"
    doc = pymupdf.open()
    page = doc.new_page(width=595, height=842)

    page.insert_textbox(
        pymupdf.Rect(60, 38, 535, 78),
        "TOP_FULL_TITLE: Dual-Column Academic Layout Reconstruction",
        fontsize=15,
    )
    page.insert_textbox(
        pymupdf.Rect(60, 82, 535, 138),
        "TOP_FULL_ABSTRACT: This abstract spans across both columns from the left margin to the right margin.",
        fontsize=10,
    )
    page.insert_textbox(
        pymupdf.Rect(60, 165, 275, 245),
        "LEFT_COL_PARA_1: First left-column paragraph describing hybrid dense and lexical retrieval.",
        fontsize=10,
    )
    page.insert_textbox(
        pymupdf.Rect(60, 255, 275, 335),
        "LEFT_COL_PARA_2: Second left-column paragraph that must appear before any right-column paragraph.",
        fontsize=10,
    )
    page.insert_textbox(
        pymupdf.Rect(320, 165, 535, 245),
        "RIGHT_COL_PARA_1: First right-column paragraph aligned horizontally alongside left paragraph one.",
        fontsize=10,
    )
    page.insert_textbox(
        pymupdf.Rect(320, 255, 535, 335),
        "RIGHT_COL_PARA_2: Second right-column paragraph concluding the two-column body region.",
        fontsize=10,
    )
    page.insert_textbox(
        pymupdf.Rect(60, 760, 535, 805),
        "BOTTOM_FULL_FOOTER: Proceedings of KnowStar Research Track 2026 - Page 1",
        fontsize=9,
    )
    doc.save(str(pdf_path))
    doc.close()

    doctree = parse_document(pdf_path, ocr="off")
    _assert_doctree_schema(doctree, "pdf")
    combined = "\n".join(
        b.get("text") or ""
        for b in _collect_blocks(doctree["sections"])
        if b["type"] == "text"
    )

    markers = [
        "TOP_FULL_TITLE",
        "TOP_FULL_ABSTRACT",
        "LEFT_COL_PARA_1",
        "LEFT_COL_PARA_2",
        "RIGHT_COL_PARA_1",
        "RIGHT_COL_PARA_2",
        "BOTTOM_FULL_FOOTER",
    ]
    positions = [combined.index(m) for m in markers]
    assert positions == sorted(positions), f"Out-of-order two-column sequence: {positions}"


def test_latex_booktabs_three_line_table_without_vertical_rules(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415
    from ks_sidecar.parsers import clear_parse_cache  # noqa: PLC0415

    clear_parse_cache()
    pdf_path = tmp_path / "booktabs_paper.pdf"
    doc = pymupdf.open()
    page = doc.new_page(width=595, height=842)

    page.insert_text((70, 140), "Table 1: Ablation results on academic retrieval benchmark.", fontsize=11)
    # Three horizontal booktabs rules (\toprule, \midrule, \bottomrule) and ZERO vertical lines
    page.draw_line((70, 170), (500, 170), color=(0, 0, 0), width=1.2)
    page.draw_line((70, 198), (500, 198), color=(0, 0, 0), width=0.8)
    page.draw_line((70, 285), (500, 285), color=(0, 0, 0), width=1.2)

    rows = [
        (188, ("Method", "Params", "NDCG@10")),
        (218, ("BM25", "0M", "68.4")),
        (244, ("BGE-M3", "568M", "84.9")),
        (270, ("KnowStar", "568M", "91.3")),
    ]
    xs = (82, 245, 395)
    for y_pos, cols in rows:
        for x_pos, val in zip(xs, cols, strict=True):
            page.insert_text((x_pos, y_pos), val, fontsize=10.5)

    page.insert_textbox(
        pymupdf.Rect(70, 330, 520, 430),
        "Normal prose paragraph below the booktabs table that should remain plain text and never be misclassified as a table block.",
        fontsize=10.5,
    )
    doc.save(str(pdf_path))
    doc.close()

    doctree = parse_document(pdf_path, ocr="off")
    _assert_doctree_schema(doctree, "pdf")
    table_blocks = [
        b for b in _collect_blocks(doctree["sections"]) if b["type"] == "table"
    ]
    assert len(table_blocks) == 1
    tbl_md = table_blocks[0]["text"] or ""
    for expected_cell in ("Method", "NDCG@10", "BM25", "BGE-M3", "KnowStar", "91.3"):
        assert expected_cell in tbl_md


def test_soffice_user_installation_profile_isolation_and_cleanup(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from urllib.parse import unquote, urlparse  # noqa: PLC0415

    observed_cmds: list[list[str]] = []
    observed_dirs_existed_during_run: list[bool] = []
    observed_profile_paths: list[Path] = []

    class _DummyProc:
        pid = 99999
        returncode = 0
        stdout = None
        stderr = None

        def communicate(self, timeout: float | None = None) -> tuple[str, str]:
            _ = timeout
            return ("converted", "")

        def poll(self) -> int:
            return 0

    def fake_popen(cmd: list[str], **_kwargs: Any) -> _DummyProc:
        observed_cmds.append(list(cmd))
        env_arg = cmd[1]
        assert env_arg.startswith("-env:UserInstallation=file:///")
        uri = env_arg.split("=", 1)[1]
        parsed = urlparse(uri)
        raw_path = unquote(parsed.path)
        if os.name == "nt" and raw_path.startswith("/") and len(raw_path) >= 3 and raw_path[2] == ":":
            raw_path = raw_path[1:]
        p_dir = Path(raw_path)
        observed_profile_paths.append(p_dir)
        observed_dirs_existed_during_run.append(p_dir.is_dir())
        return _DummyProc()

    monkeypatch.setattr(subprocess, "Popen", fake_popen)
    res1 = _run_soffice_subprocess(["soffice", "--headless", "--version"], isolate_profile=True)
    res2 = _run_soffice_subprocess(["soffice", "--headless", "--version"], isolate_profile=True)
    assert res1.returncode == 0 and res2.returncode == 0
    assert len(observed_profile_paths) == 2
    assert observed_profile_paths[0] != observed_profile_paths[1]
    assert all(observed_dirs_existed_during_run)
    assert all(not p.exists() for p in observed_profile_paths)


def test_degraded_ocr_skipped_doctree_is_not_cached(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import pymupdf  # noqa: PLC0415
    from ks_sidecar.parsers import _PARSE_CACHE, clear_parse_cache  # noqa: PLC0415

    clear_parse_cache()
    scan_pdf = tmp_path / "scan_no_models.pdf"
    doc = pymupdf.open()
    doc.new_page(width=400, height=400)
    doc.save(str(scan_pdf))
    doc.close()

    def missing_ocr(_img: Any) -> dict[str, Any]:
        raise RpcException(-32012, "RapidOCR models not found", {"error_code": "ocr_failed"})

    monkeypatch.setattr("ks_sidecar.ocr.ocr_image", missing_ocr)
    degraded = parse_document(scan_pdf, ocr="auto")
    assert any("ocr_skipped" in w for w in degraded["warnings"])
    assert len(_PARSE_CACHE) == 0

    def ready_ocr(_img: Any) -> dict[str, Any]:
        return {
            "text": "RECOVERED_OCR_CONTENT",
            "blocks": [{"text": "RECOVERED_OCR_CONTENT", "bbox": [10, 10, 180, 40]}],
        }

    monkeypatch.setattr("ks_sidecar.ocr.ocr_image", ready_ocr)
    recovered = parse_document(scan_pdf, ocr="auto")
    assert not any("ocr_skipped" in w for w in recovered["warnings"])
    combined = "\n".join(b.get("text") or "" for b in _collect_blocks(recovered["sections"]))
    assert "RECOVERED_OCR_CONTENT" in combined
    assert len(_PARSE_CACHE) == 1


def test_pptx_temp_slides_cleanup_and_hidden_slide_soffice_alignment(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import tempfile as tf  # noqa: PLC0415
    import pymupdf  # noqa: PLC0415
    from pptx import Presentation  # noqa: PLC0415
    from ks_sidecar.parsers import clear_parse_cache  # noqa: PLC0415

    clear_parse_cache()
    temp_root = Path(tf.gettempdir())
    before_temp_dirs = {p.name for p in temp_root.glob("ks_slides_*")}
    no_dir_tree = parse_document(FIXTURES_DIR / "sample.pptx", render_slides=True, slides_out_dir=None)
    after_temp_dirs = {p.name for p in temp_root.glob("ks_slides_*")}
    assert after_temp_dirs - before_temp_dirs == set()
    for blk in _collect_blocks(no_dir_tree["sections"]):
        assert blk.get("slide_image_path") is None

    # Create 3-slide PPTX with Slide 2 hidden (show="0")
    hidden_pptx = tmp_path / "hidden_deck.pptx"
    prs = Presentation()
    layout = prs.slide_layouts[1]
    for idx, heading in enumerate(("Visible One", "Hidden Two", "Visible Three"), start=1):
        sld = prs.slides.add_slide(layout)
        sld.shapes.title.text = heading
        if idx == 2:
            sld._element.set("show", "0")
    prs.save(str(hidden_pptx))

    monkeypatch.setattr("ks_sidecar.parsers.find_soffice", lambda: "fake_soffice")

    def fake_soffice_run(cmd: list[str], **_kwargs: Any) -> subprocess.CompletedProcess[str]:
        out_idx = cmd.index("--outdir")
        out_dir = Path(cmd[out_idx + 1])
        pdf_out = out_dir / "hidden_deck.pdf"
        pdf_doc = pymupdf.open()
        for label in ("PDF Visible 1", "PDF Visible 3"):
            pg = pdf_doc.new_page(width=640, height=360)
            pg.insert_text((80, 180), label, fontsize=24)
        pdf_doc.save(str(pdf_out))
        pdf_doc.close()
        return subprocess.CompletedProcess(args=cmd, returncode=0, stdout="", stderr="")

    monkeypatch.setattr("ks_sidecar.parsers._run_soffice_subprocess", fake_soffice_run)
    slides_dir = tmp_path / "hidden_slides_out"
    tree = parse_document(hidden_pptx, render_slides=True, slides_out_dir=slides_dir)
    _assert_doctree_schema(tree, "pptx")
    assert len(tree["sections"]) == 3
    for idx in (1, 2, 3):
        assert (slides_dir / f"slide_{idx}.png").is_file()


def test_docx_embedded_image_extraction_and_safe_extension_whitelist(tmp_path: Path) -> None:
    import io  # noqa: PLC0415
    from docx import Document  # noqa: PLC0415
    from PIL import Image  # noqa: PLC0415
    from ks_sidecar.parsers import SAFE_IMAGE_EXTENSIONS, _sanitize_extracted_image, clear_parse_cache  # noqa: PLC0415

    clear_parse_cache()
    fig_buf = io.BytesIO()
    Image.new("RGB", (240, 180), color=(25, 110, 195)).save(fig_buf, format="PNG")
    fig_buf.seek(0)

    docx_path = tmp_path / "with_figure.docx"
    doc = Document()
    doc.add_heading("Experiment Results", level=1)
    doc.add_paragraph("Figure 1 shows convergence behavior.")
    doc.add_picture(fig_buf)
    doc.save(str(docx_path))

    images_dir = tmp_path / "docx_images"
    doctree = parse_document(docx_path, images_out_dir=images_dir)
    _assert_doctree_schema(doctree, "docx")
    img_blocks = [b for b in _collect_blocks(doctree["sections"]) if b["type"] == "image"]
    assert len(img_blocks) == 1
    extracted_path = Path(img_blocks[0]["image_path"])
    assert extracted_path.is_file()
    assert extracted_path.suffix.lstrip(".").lower() in SAFE_IMAGE_EXTENSIONS

    # Extension whitelist rejects SVG/script and executable payloads even with spoofed ext
    assert _sanitize_extracted_image(b"<svg><script>alert(1)</script></svg>", "svg") is None
    assert _sanitize_extracted_image(b"<svg><script>alert(1)</script></svg>", "png") is None
    assert _sanitize_extracted_image(b"MZ\x90\x00\x03\x00\x00\x00", "../evil.exe") is None

    # Valid non-whitelisted raster format (TIFF) is safely transcoded to whitelisted .png
    tiff_buf = io.BytesIO()
    Image.new("RGB", (64, 48), color=(90, 40, 120)).save(tiff_buf, format="TIFF")
    transcoded = _sanitize_extracted_image(tiff_buf.getvalue(), "tiff")
    assert transcoded is not None
    assert transcoded[1] == "png"


def test_prepare_vision_image_exif_transpose_reencodes_buffer_and_disk(tmp_path: Path) -> None:
    import base64  # noqa: PLC0415
    import io  # noqa: PLC0415
    from PIL import Image  # noqa: PLC0415
    from ks_sidecar.parsers import clear_vision_cache, prepare_vision_image  # noqa: PLC0415

    clear_vision_cache()
    raw_img = Image.new("RGB", (120, 240), color=(220, 40, 40))
    exif = Image.Exif()
    exif[0x0112] = 6  # Rotate 90 CW -> upright visual size is 240x120
    rotated_path = tmp_path / "exif_rotated.jpg"
    raw_img.save(rotated_path, format="JPEG", exif=exif.tobytes())

    prepared = prepare_vision_image(rotated_path, max_dim=1280)
    assert (prepared["width"], prepared["height"]) == (240, 120)

    decoded_bytes = base64.b64decode(prepared["data_base64"])
    with Image.open(io.BytesIO(decoded_bytes)) as mem_img:
        assert mem_img.size == (240, 120)
        assert mem_img.getexif().get(0x0112, 1) == 1

    with Image.open(rotated_path) as disk_img:
        assert disk_img.size == (240, 120)
        assert disk_img.getexif().get(0x0112, 1) == 1
