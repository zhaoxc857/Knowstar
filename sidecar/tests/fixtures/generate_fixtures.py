from __future__ import annotations

import io
from pathlib import Path

import pymupdf
from docx import Document
from ebooklib import epub
from PIL import Image, ImageDraw
from pptx import Presentation
from pptx.util import Inches

FIXTURES_DIR = Path(__file__).resolve().parent


def _render_text_png_via_pymupdf(
    lines: list[tuple[str, float, str]],
    width: int = 700,
    height: int = 320,
    dpi: int = 200,
) -> bytes:
    with pymupdf.open() as tmp_doc:
        page = tmp_doc.new_page(width=width, height=height)
        y = 70.0
        for text, fontsize, fontname in lines:
            page.insert_text(
                (50, y),
                text,
                fontsize=fontsize,
                fontname=fontname,
                color=(0.05, 0.05, 0.05),
            )
            y += fontsize * 2.1
        pix = page.get_pixmap(dpi=dpi)
        return pix.tobytes("png")


def generate_sample_pdf(out_dir: Path) -> Path:
    dest = out_dir / "sample.pdf"
    with pymupdf.open() as doc:
        p1 = doc.new_page()
        p1.insert_text((50, 72), "Chapter 1 Introduction", fontsize=20, fontname="helv")
        p1.insert_text((50, 110), "Section 1.1 Overview", fontsize=14, fontname="helv")
        p1.insert_text(
            (50, 145),
            "KnowStar is a local-first study assistant supporting hybrid retrieval.",
            fontsize=11,
            fontname="helv",
        )

        p2 = doc.new_page()
        p2.insert_text((50, 72), "Chapter 2 机器学习与向量检索", fontsize=18, fontname="china-s")
        p2.insert_text(
            (50, 115),
            "梯度下降算法用于最小化损失函数，并结合 BGE-M3 生成 1024 维向量。",
            fontsize=12,
            fontname="china-s",
        )

        p3 = doc.new_page()
        p3.insert_text((50, 72), "Chapter 3 Metrics Summary", fontsize=18, fontname="helv")
        # Draw a clean 3x2 table grid so find_tables() recognizes it reliably.
        x0, y0, col_w, row_h = 50, 110, 160, 28
        rows = [["Metric", "Score"], ["Recall@10", "0.94"], ["MRR", "0.89"]]
        for r_idx, row in enumerate(rows):
            for c_idx, cell in enumerate(row):
                rect = pymupdf.Rect(
                    x0 + c_idx * col_w,
                    y0 + r_idx * row_h,
                    x0 + (c_idx + 1) * col_w,
                    y0 + (r_idx + 1) * row_h,
                )
                p3.draw_rect(rect, color=(0.2, 0.2, 0.2), width=0.8)
                p3.insert_text((rect.x0 + 8, rect.y0 + 19), cell, fontsize=11, fontname="helv")

        doc.set_toc(
            [
                [1, "Chapter 1 Introduction", 1],
                [2, "Section 1.1 Overview", 1],
                [1, "Chapter 2 机器学习与向量检索", 2],
                [1, "Chapter 3 Metrics Summary", 3],
            ]
        )
        doc.set_metadata({"title": "KnowStar Sample PDF"})
        doc.save(dest, deflate=True, garbage=4)
    return dest


def generate_scanned_pdf(out_dir: Path) -> Path:
    dest = out_dir / "scanned.pdf"
    page1_png = _render_text_png_via_pymupdf(
        [
            ("Scanned Lecture Note Page One", 24, "helv"),
            ("Gradient descent optimizes neural networks.", 18, "helv"),
        ],
        dpi=150,
    )
    page2_png = _render_text_png_via_pymupdf(
        [
            ("机器学习与梯度下降", 24, "china-s"),
            ("OCR Verification Page Two", 20, "helv"),
        ],
        dpi=150,
    )

    with pymupdf.open() as doc:
        for png_bytes in (page1_png, page2_png):
            page = doc.new_page(width=700, height=320)
            page.insert_image(page.rect, stream=png_bytes)
        doc.save(dest, deflate=True, garbage=4)
    return dest


def generate_ocr_sample_png(out_dir: Path) -> Path:
    dest = out_dir / "ocr_sample.png"
    png_bytes = _render_text_png_via_pymupdf(
        [
            ("KnowStar OCR Verification", 26, "helv"),
            ("机器学习与向量检索系统", 24, "china-s"),
        ],
        width=760,
        height=280,
        dpi=200,
    )
    dest.write_bytes(png_bytes)
    return dest


def generate_sample_pptx(out_dir: Path) -> Path:
    dest = out_dir / "sample.pptx"
    prs = Presentation()
    prs.core_properties.title = "KnowStar Sample Presentation"

    # Slide 1: Title & bullets
    slide1 = prs.slides.add_slide(prs.slide_layouts[1])
    slide1.shapes.title.text = "KnowStar Architecture Overview"
    tf = slide1.placeholders[1].text_frame
    tf.text = "Local-first desktop knowledge assistant"
    p = tf.add_paragraph()
    p.text = "支持中文与英文混合检索"

    # Slide 2: Table & speaker notes
    slide2 = prs.slides.add_slide(prs.slide_layouts[5])
    slide2.shapes.title.text = "Retrieval Benchmark"
    table_shape = slide2.shapes.add_table(3, 2, Inches(1), Inches(1.8), Inches(7), Inches(2))
    table = table_shape.table
    cells = [["Method", "NDCG@10"], ["BM25 Trigram", "0.78"], ["Hybrid RRF", "0.92"]]
    for r_idx, row in enumerate(cells):
        for c_idx, val in enumerate(row):
            table.cell(r_idx, c_idx).text = val
    slide2.notes_slide.notes_text_frame.text = (
        "Speaker notes: Hybrid RRF fuses FTS5 trigram and bge-m3 dense vectors."
    )

    # Slide 3: Embedded image
    slide3 = prs.slides.add_slide(prs.slide_layouts[5])
    slide3.shapes.title.text = "Visual Pipeline Diagram"
    img = Image.new("RGB", (320, 180), color=(37, 99, 235))
    draw = ImageDraw.Draw(img)
    draw.rectangle([20, 20, 300, 160], outline=(255, 255, 255), width=4)
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    buf.seek(0)
    slide3.shapes.add_picture(buf, Inches(1.5), Inches(2.0), width=Inches(4.0))

    prs.save(dest)
    return dest


def generate_sample_docx(out_dir: Path) -> Path:
    dest = out_dir / "sample.docx"
    doc = Document()
    doc.core_properties.title = "KnowStar Sample DOCX"
    doc.add_heading("Course Syllabus", level=1)
    doc.add_paragraph("This course covers neural embeddings, inverted indexes, and RRF fusion.")
    doc.add_heading("Grading Policy", level=2)
    doc.add_paragraph("本课程包含平时作业与期末项目评估。")
    table = doc.add_table(rows=3, cols=2)
    data = [["Component", "Weight"], ["Assignments", "40%"], ["Final Project", "60%"]]
    for r_idx, row in enumerate(data):
        for c_idx, val in enumerate(row):
            table.cell(r_idx, c_idx).text = val
    doc.save(dest)
    return dest


def generate_sample_epub(out_dir: Path) -> Path:
    dest = out_dir / "sample.epub"
    book = epub.EpubBook()
    book.set_identifier("knowstar-sample-epub-001")
    book.set_title("KnowStar Sample EPUB")
    book.set_language("en")
    book.add_author("KnowStar")

    c1 = epub.EpubHtml(title="Foundations", file_name="chap_01.xhtml", lang="en")
    c1.content = (
        "<html><body><h1>Foundations</h1>"
        "<p>Hybrid retrieval combines lexical matching with dense semantic vectors.</p>"
        "<table><tr><th>Stage</th><th>Tool</th></tr><tr><td>OCR</td><td>RapidOCR</td></tr></table>"
        "</body></html>"
    )
    c2 = epub.EpubHtml(title="向量检索", file_name="chap_02.xhtml", lang="zh")
    c2.content = (
        "<html><body><h1>向量检索</h1>"
        "<p>BGE-M3 模型支持中英文跨语言语义相似度计算。</p>"
        "</body></html>"
    )

    book.add_item(c1)
    book.add_item(c2)
    book.toc = (c1, c2)
    book.add_item(epub.EpubNcx())
    book.add_item(epub.EpubNav())
    book.spine = ["nav", c1, c2]
    epub.write_epub(dest, book)
    return dest


def generate_sample_md(out_dir: Path) -> Path:
    dest = out_dir / "sample.md"
    dest.write_text(
        "# KnowStar Markdown Guide\n\n"
        "Local-first study notes with **hybrid retrieval**.\n\n"
        "## 核心特性\n\n"
        "- Fast offline parsing\n"
        "- 中英文向量检索\n\n"
        "| Format | Parser |\n"
        "| --- | --- |\n"
        "| PDF | PyMuPDF |\n"
        "| DOCX | python-docx |\n\n"
        "```python\n"
        "print('hello knowstar')\n"
        "```\n",
        encoding="utf-8",
    )
    return dest


def generate_sample_txt(out_dir: Path) -> Path:
    dest = out_dir / "sample.txt"
    dest.write_text(
        "1. Introduction\n\n"
        "Welcome to KnowStar plain text notes.\n\n"
        "第2章 向量索引\n\n"
        "使用倒数排名融合算法结合全文检索与向量相似度。\n",
        encoding="utf-8",
    )
    return dest


def generate_legacy_dummies(out_dir: Path) -> tuple[Path, Path]:
    doc_path = out_dir / "legacy.doc"
    ppt_path = out_dir / "legacy.ppt"
    doc_path.write_bytes(b"LEGACY_DOC_PLACEHOLDER")
    ppt_path.write_bytes(b"LEGACY_PPT_PLACEHOLDER")
    return doc_path, ppt_path


def generate_all(out_dir: Path = FIXTURES_DIR) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    generate_sample_pdf(out_dir)
    generate_scanned_pdf(out_dir)
    generate_ocr_sample_png(out_dir)
    generate_sample_pptx(out_dir)
    generate_sample_docx(out_dir)
    generate_sample_epub(out_dir)
    generate_sample_md(out_dir)
    generate_sample_txt(out_dir)
    generate_legacy_dummies(out_dir)


if __name__ == "__main__":
    generate_all()
    print(f"Generated fixtures in {FIXTURES_DIR}")
