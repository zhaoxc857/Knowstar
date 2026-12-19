from __future__ import annotations

import json
from pathlib import Path
import subprocess
import sys
from typing import Any

import numpy as np
import pytest

from ks_sidecar.parsers import (
    SAFE_IMAGE_EXTENSIONS,
    _PARSE_CACHE,
    _extract_pdf_page_markdown,
    _extract_pdf_page_markdown_from_dict,
    _is_decorative_pdf_image,
    _pdf_dict_flags,
    _sanitize_extracted_image,
    clear_parse_cache,
    parse_document,
)
from ks_sidecar.rpc import RpcException

FIXTURES_DIR = Path(__file__).resolve().parent / "fixtures"

PDF_FIXTURES: list[tuple[str, str]] = [
    ("sample.pdf", "pdf"),
    ("scanned.pdf", "pdf"),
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


def _assert_doctree_schema(doctree: dict[str, Any], expected_kind: str = "pdf") -> None:
    assert isinstance(doctree["title"], str) and doctree["title"]
    assert doctree["kind"] == expected_kind
    assert doctree["lang"] is None or isinstance(doctree["lang"], str)
    assert isinstance(doctree["page_count"], int) and doctree["page_count"] >= 1
    assert isinstance(doctree["sections"], list) and len(doctree["sections"]) >= 1
    assert isinstance(doctree["warnings"], list)
    assert isinstance(doctree.get("pending_ocr_pages", []), list)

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


def test_pdf_fixture_suite_and_doctree_snapshots(tmp_path: Path) -> None:
    clear_parse_cache()
    for filename, expected_kind in PDF_FIXTURES:
        path = FIXTURES_DIR / filename
        assert path.is_file(), f"Missing fixture: {path}"
        images_dir = tmp_path / f"{path.stem}_images"
        staging_dir = tmp_path / f"{path.stem}_ocr"

        doctree = parse_document(
            path,
            ocr="auto",
            images_out_dir=images_dir,
            ocr_staging_dir=staging_dir,
        )
        _assert_doctree_schema(doctree, expected_kind)


def test_pdf_toc_bilingual_and_tables() -> None:
    clear_parse_cache()
    resp, progress = _rpc_parse_with_progress(
        {"path": str(FIXTURES_DIR / "sample.pdf"), "ocr": "off"}
    )
    assert "result" in resp
    doctree = resp["result"]["doctree"]
    _assert_doctree_schema(doctree, "pdf")
    assert doctree["title"] == "KnowStar Sample PDF"
    assert doctree["page_count"] == 3
    assert doctree["lang"] == "zh-en"
    assert resp["result"]["pending_ocr_pages"] == []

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


def test_scanned_pdf_stages_150dpi_pending_ocr_pages_and_handles_omitted_staging_dir(
    tmp_path: Path,
) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    scanned_path = FIXTURES_DIR / "scanned.pdf"

    # 1. Without ocr_staging_dir -> records "scanned_page_needs_host_ocr" without crashing
    unstaged = parse_document(scanned_path, ocr="auto", ocr_staging_dir=None)
    _assert_doctree_schema(unstaged, "pdf")
    assert unstaged["page_count"] == 2
    assert unstaged["pending_ocr_pages"] == []
    assert "scanned_page_needs_host_ocr" in unstaged["warnings"]

    # 2. With ocr_staging_dir via JSON-RPC -> stages 150-DPI PNGs for host OS native OCR
    stage_dir = tmp_path / "rpc_ocr_stage"
    resp, _ = _rpc_parse_with_progress(
        {
            "path": str(scanned_path),
            "ocr": "auto",
            "ocr_staging_dir": str(stage_dir),
        }
    )
    assert "result" in resp, resp
    result = resp["result"]
    doctree = result["doctree"]
    _assert_doctree_schema(doctree, "pdf")
    assert "scanned_page_needs_host_ocr" not in doctree["warnings"]

    pending = result["pending_ocr_pages"]
    assert pending == doctree["pending_ocr_pages"]
    assert len(pending) == 2
    for expected_page, entry in enumerate(pending, start=1):
        assert entry["page"] == expected_page
        assert entry["page_width_pt"] == 700.0
        assert entry["page_height_pt"] == 320.0
        assert entry["replace_native_garbled"] is False
        png_path = Path(entry["image_path"])
        assert png_path.is_file()
        pix = pymupdf.Pixmap(str(png_path))
        assert (pix.width, pix.height) == (entry["pix_width"], entry["pix_height"])
        assert 1 <= pix.width <= 1800
        assert 1 <= pix.height <= 1800


def test_corrupt_pdf_raises_structured_parse_failed_error(tmp_path: Path) -> None:
    clear_parse_cache()
    corrupt_pdf = tmp_path / "corrupt.pdf"
    corrupt_pdf.write_bytes(b"%PDF-1.4\nNOT_A_VALID_PDF_XREF_STREAM_GARBAGE\n%%EOF\n")

    with pytest.raises(RpcException) as exc_info:
        parse_document(corrupt_pdf, ocr="off")
    assert exc_info.value.code == -32015
    assert exc_info.value.data == {"error_code": "parse_failed"}


def test_zero_page_pdf_emits_terminal_progress(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    dummy_pdf = tmp_path / "empty.pdf"
    dummy_pdf.write_bytes(b"%PDF-1.4\n")

    class _EmptyPdfDoc:
        metadata: dict[str, str] = {"title": "Zero Page"}

        def __len__(self) -> int:
            return 0

        def get_toc(self, simple: bool = True) -> list[Any]:
            _ = simple
            return []

        def __enter__(self) -> "_EmptyPdfDoc":
            return self

        def __exit__(self, *args: object) -> None:
            return None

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


def test_pdf_ocr_staging_caps_max_dimension_to_1800px(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    big_pdf = tmp_path / "blueprint.pdf"
    with pymupdf.open() as doc:
        doc.new_page(width=4000, height=3000)
        doc.save(str(big_pdf))

    staging_dir = tmp_path / "blueprint_ocr"
    doctree = parse_document(big_pdf, ocr="force", ocr_staging_dir=staging_dir)
    _assert_doctree_schema(doctree, "pdf")
    assert len(doctree["pending_ocr_pages"]) == 1
    entry = doctree["pending_ocr_pages"][0]
    w, h = entry["pix_width"], entry["pix_height"]
    assert max(w, h) <= 1800
    assert w > 0 and h > 0
    assert Path(entry["image_path"]).is_file()


def test_title_hint_preserves_original_stem_for_metalless_pdf(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    uuid_stem = "01941234-5678-7abc-8def-0123456789ab"
    pdf_path = tmp_path / f"{uuid_stem}.pdf"
    with pymupdf.open() as doc:
        page = doc.new_page()
        page.insert_text((72, 72), "Metadata-less PDF body text.")
        doc.set_metadata({})
        doc.save(str(pdf_path))

    doctree = parse_document(pdf_path, ocr="off", title_hint="Lecture 1")
    _assert_doctree_schema(doctree, "pdf")
    assert doctree["title"] == "Lecture 1"
    assert uuid_stem not in _collect_titles(doctree["sections"])


def test_hybrid_scanned_pdf_with_header_triggers_auto_ocr_staging(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    hybrid_pdf = tmp_path / "hybrid_scan.pdf"
    pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 800, 1000), 0)
    pix.clear_with(255)
    png_bytes = pix.tobytes("png")

    with pymupdf.open() as doc:
        page = doc.new_page(width=600, height=800)
        page.insert_text((40, 30), "University Lecture Notes Chapter 1 - Header Watermark")
        page.insert_image(pymupdf.Rect(20, 60, 580, 760), stream=png_bytes)
        doc.save(str(hybrid_pdf))

    staging_dir = tmp_path / "hybrid_ocr"
    doctree = parse_document(hybrid_pdf, ocr="auto", ocr_staging_dir=staging_dir)
    _assert_doctree_schema(doctree, "pdf")
    assert len(doctree["pending_ocr_pages"]) == 1
    entry = doctree["pending_ocr_pages"][0]
    assert entry["page"] == 1
    assert entry["replace_native_garbled"] is False
    assert Path(entry["image_path"]).is_file()

    native_texts = [
        blk["text"]
        for sec in doctree["sections"]
        for blk in sec["blocks"]
        if blk.get("source") == "native" and blk.get("text")
    ]
    assert any("University Lecture Notes" in t for t in native_texts)


def test_single_pass_pdf_markdown_and_heading_parity(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    pdf_path = tmp_path / "heading_parity.pdf"
    with pymupdf.open() as doc:
        page = doc.new_page()
        page.insert_text((72, 72), "Chapter 1 Overview", fontsize=22)
        page.insert_text((72, 120), "This is normal body text in the paragraph.", fontsize=11)
        page.insert_text((72, 145), "Second normal body line to establish 11pt median.", fontsize=11)
        doc.save(str(pdf_path))

    with pymupdf.open(str(pdf_path)) as reopened:
        md_wrapper = _extract_pdf_page_markdown(reopened, 0)
        td = reopened[0].get_text("dict", flags=_pdf_dict_flags(pymupdf))
        md_single, plain_single = _extract_pdf_page_markdown_from_dict(td)
        assert md_wrapper == md_single
        assert "## Chapter 1 Overview" in md_single
        assert "This is normal body text" in plain_single


def test_two_column_academic_pdf_reading_order(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    pdf_path = tmp_path / "two_column_paper.pdf"
    with pymupdf.open() as doc:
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

    clear_parse_cache()
    pdf_path = tmp_path / "booktabs_paper.pdf"
    with pymupdf.open() as doc:
        page = doc.new_page(width=595, height=842)
        page.insert_text((70, 140), "Table 1: Ablation results on academic retrieval benchmark.", fontsize=11)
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

    doctree = parse_document(pdf_path, ocr="off")
    _assert_doctree_schema(doctree, "pdf")
    table_blocks = [
        b for b in _collect_blocks(doctree["sections"]) if b["type"] == "table"
    ]
    assert len(table_blocks) == 1
    tbl_md = table_blocks[0]["text"] or ""
    for expected_cell in ("Method", "NDCG@10", "BM25", "BGE-M3", "KnowStar", "91.3"):
        assert expected_cell in tbl_md


def test_degraded_ocr_unstaged_doctree_is_not_cached(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    scan_pdf = tmp_path / "scan_no_staging.pdf"
    with pymupdf.open() as doc:
        doc.new_page(width=400, height=400)
        doc.save(str(scan_pdf))

    degraded = parse_document(scan_pdf, ocr="auto", ocr_staging_dir=None)
    assert "scanned_page_needs_host_ocr" in degraded["warnings"]
    assert len(_PARSE_CACHE) == 0

    stage_dir = tmp_path / "ocr_stage"
    recovered = parse_document(scan_pdf, ocr="auto", ocr_staging_dir=stage_dir)
    assert "scanned_page_needs_host_ocr" not in recovered["warnings"]
    assert len(recovered["pending_ocr_pages"]) == 1
    assert len(_PARSE_CACHE) == 1


def test_pdf_image_decorative_filter_downscaling_and_pymupdf_sanitizer(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()

    # 1. Tiny <100x100 icon -> decorative True
    tiny_pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 48, 48), 0)
    tiny_pix.clear_with(120)
    assert _is_decorative_pdf_image(tiny_pix.tobytes("png"), 48, 48) is True

    # 2. Low-variance <2048-byte solid-color 140x140 shape -> decorative True
    flat_pix = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 140, 140), 0)
    flat_pix.clear_with(200)
    flat_png = flat_pix.tobytes("png")
    assert len(flat_png) < 2048
    assert _is_decorative_pdf_image(flat_png, 140, 140) is True

    # 3. High-variance large 1900x1400 figure -> kept & downscaled <= 1280
    rng = np.random.default_rng(123)
    noise = rng.integers(0, 256, size=(1400, 1900, 3), dtype=np.uint8).tobytes()
    large_pix = pymupdf.Pixmap(pymupdf.csRGB, 1900, 1400, noise, False)
    large_png = large_pix.tobytes("png")
    assert _is_decorative_pdf_image(large_png, 1900, 1400) is False

    pdf_path = tmp_path / "figures.pdf"
    with pymupdf.open() as doc:
        page = doc.new_page(width=600, height=800)
        page.insert_text((40, 50), "Figure extraction test paragraph. " * 6, fontsize=11)
        page.insert_image(pymupdf.Rect(40, 80, 72, 112), stream=tiny_pix.tobytes("png"))
        page.insert_image(pymupdf.Rect(90, 80, 200, 190), stream=flat_png)
        page.insert_image(pymupdf.Rect(40, 220, 520, 580), stream=large_png)
        doc.save(str(pdf_path))

    out_dir = tmp_path / "extracted_imgs"
    doctree = parse_document(pdf_path, ocr="off", images_out_dir=out_dir)
    img_blocks = [b for b in _collect_blocks(doctree["sections"]) if b["type"] == "image"]
    assert len(img_blocks) == 1
    extracted = Path(img_blocks[0]["image_path"])
    assert extracted.is_file()
    assert extracted.suffix.lstrip(".").lower() in SAFE_IMAGE_EXTENSIONS
    saved_pix = pymupdf.Pixmap(str(extracted))
    assert max(saved_pix.width, saved_pix.height) <= 1280

    # 4. Extension whitelist rejects SVG/script and executable payloads
    assert _sanitize_extracted_image(b"<svg><script>alert(1)</script></svg>", "svg") is None
    assert _sanitize_extracted_image(b"<svg><script>alert(1)</script></svg>", "png") is None
    assert _sanitize_extracted_image(b"MZ\x90\x00\x03\x00\x00\x00", "../evil.exe") is None

    # 5. Valid non-whitelisted raster format (binary PPM P6) is safely transcoded to .png
    ppm_bytes = b"P6\n16 12\n255\n" + (b"\x5a\x28\x78" * (16 * 12))
    transcoded = _sanitize_extracted_image(ppm_bytes, "ppm")
    assert transcoded is not None
    assert transcoded[1] == "png"
    assert transcoded[0].startswith(b"\x89PNG\r\n\x1a\n")
