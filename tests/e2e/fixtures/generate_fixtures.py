"""Deterministic, zero-dependency fixture generator for KnowStar E2E tests.

Uses Python 3.12 stdlib only so all baseline and dry-run checks work immediately
at M0 without requiring M2 ML/document libraries. When Pillow / system CJK fonts
are available (e.g., inside sidecar/.venv at M2+), also produces crisp CJK OCR
raster images.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import stat
import struct
import sys
import zipfile
import zlib
from pathlib import Path
from typing import Dict, List, Tuple

# Minimal 5x7 uppercase/ASCII bitmap font for pure-stdlib legible raster PNG/PDF generation
_FONT_5X7: Dict[str, List[str]] = {
    " ": ["00000", "00000", "00000", "00000", "00000", "00000", "00000"],
    "-": ["00000", "00000", "00000", "11111", "00000", "00000", "00000"],
    ".": ["00000", "00000", "00000", "00000", "00000", "01100", "01100"],
    ":": ["00000", "01100", "01100", "00000", "01100", "01100", "00000"],
    "0": ["01110", "10001", "10011", "10101", "11001", "10001", "01110"],
    "1": ["00100", "01100", "00100", "00100", "00100", "00100", "01110"],
    "2": ["01110", "10001", "00001", "00110", "01000", "10000", "11111"],
    "3": ["11110", "00001", "00001", "01110", "00001", "00001", "11110"],
    "4": ["00010", "00110", "01010", "10010", "11111", "00010", "00010"],
    "5": ["11111", "10000", "11110", "00001", "00001", "10001", "01110"],
    "6": ["00110", "01000", "10000", "11110", "10001", "10001", "01110"],
    "7": ["11111", "00001", "00010", "00100", "01000", "01000", "01000"],
    "8": ["01110", "10001", "10001", "01110", "10001", "10001", "01110"],
    "9": ["01110", "10001", "10001", "01111", "00001", "00010", "01100"],
    "A": ["01110", "10001", "10001", "11111", "10001", "10001", "10001"],
    "B": ["11110", "10001", "10001", "11110", "10001", "10001", "11110"],
    "C": ["01110", "10001", "10000", "10000", "10000", "10001", "01110"],
    "D": ["11110", "10001", "10001", "10001", "10001", "10001", "11110"],
    "E": ["11111", "10000", "10000", "11110", "10000", "10000", "11111"],
    "F": ["11111", "10000", "10000", "11110", "10000", "10000", "10000"],
    "G": ["01110", "10001", "10000", "10111", "10001", "10001", "01110"],
    "H": ["10001", "10001", "10001", "11111", "10001", "10001", "10001"],
    "I": ["01110", "00100", "00100", "00100", "00100", "00100", "01110"],
    "J": ["00111", "00010", "00010", "00010", "10010", "10010", "01100"],
    "K": ["10001", "10010", "10100", "11000", "10100", "10010", "10001"],
    "L": ["10000", "10000", "10000", "10000", "10000", "10000", "11111"],
    "M": ["10001", "11011", "10101", "10101", "10001", "10001", "10001"],
    "N": ["10001", "11001", "10101", "10011", "10001", "10001", "10001"],
    "O": ["01110", "10001", "10001", "10001", "10001", "10001", "01110"],
    "P": ["11110", "10001", "10001", "11110", "10000", "10000", "10000"],
    "Q": ["01110", "10001", "10001", "10001", "10101", "10010", "01101"],
    "R": ["11110", "10001", "10001", "11110", "10100", "10010", "10001"],
    "S": ["01111", "10000", "10000", "01110", "00001", "00001", "11110"],
    "T": ["11111", "00100", "00100", "00100", "00100", "00100", "00100"],
    "U": ["10001", "10001", "10001", "10001", "10001", "10001", "01110"],
    "V": ["10001", "10001", "10001", "10001", "10001", "01010", "00100"],
    "W": ["10001", "10001", "10001", "10101", "10101", "11011", "10001"],
    "X": ["10001", "10001", "01010", "00100", "01010", "10001", "10001"],
    "Y": ["10001", "10001", "01010", "00100", "00100", "00100", "00100"],
    "Z": ["11111", "00001", "00010", "00100", "01000", "10000", "11111"],
    "+": ["00000", "00100", "00100", "11111", "00100", "00100", "00000"],
    "=": ["00000", "00000", "11111", "00000", "11111", "00000", "00000"],
    "/": ["00001", "00010", "00010", "00100", "01000", "01000", "10000"],
    "(": ["00010", "00100", "01000", "01000", "01000", "00100", "00010"],
    ")": ["01000", "00100", "00010", "00010", "00010", "00100", "01000"],
}


def _render_bitmap_rgb(lines: List[str], width: int = 800, height: int = 240, scale: int = 4) -> Tuple[int, int, bytes]:
    """Render uppercase ASCII text onto a white RGB buffer using the 5x7 bitmap font."""
    buf = bytearray([255] * (width * height * 3))
    y_cursor = 36
    for line in lines:
        x_cursor = 32
        for ch in line.upper():
            glyph = _FONT_5X7.get(ch, _FONT_5X7[" "])
            for row_idx, row_bits in enumerate(glyph):
                for col_idx, bit in enumerate(row_bits):
                    if bit == "1":
                        for dy in range(scale):
                            for dx in range(scale):
                                px = x_cursor + col_idx * scale + dx
                                py = y_cursor + row_idx * scale + dy
                                if 0 <= px < width and 0 <= py < height:
                                    off = (py * width + px) * 3
                                    buf[off] = 15
                                    buf[off + 1] = 15
                                    buf[off + 2] = 15
            x_cursor += 6 * scale
            if x_cursor + 6 * scale >= width:
                break
        y_cursor += 11 * scale
    return width, height, bytes(buf)


def _encode_png_rgb(width: int, height: int, rgb_bytes: bytes) -> bytes:
    """Encode raw RGB24 bytes as a valid PNG using Python stdlib zlib/struct."""

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw_rows = bytearray()
    stride = width * 3
    for y in range(height):
        raw_rows.append(0)  # filter type 0
        raw_rows.extend(rgb_bytes[y * stride : (y + 1) * stride])

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw_rows), level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def _try_render_pymupdf_pixmap(lines: List[str], width: int = 900, height: int = 260):
    """Render crisp TrueType vector text via PyMuPDF (retained in slimmed sidecar without Pillow)."""
    try:
        import pymupdf  # type: ignore
    except ImportError:
        return None

    needs_cjk = any("\u4e00" <= ch <= "\u9fff" for line in lines for ch in line)
    font_candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ]
    fontfile = next((p for p in font_candidates if os.path.isfile(p) and (not needs_cjk or "arial" not in p.lower() and "dejavu" not in p.lower())), None)

    doc = pymupdf.open()
    try:
        page = doc.new_page(width=float(width), height=float(height))
        fontname = "china-ss" if needs_cjk else "helv"
        kwargs = {}
        if fontfile is not None:
            fontname = "ksfont"
            kwargs["fontfile"] = fontfile
        y = 52.0
        for line in lines:
            page.insert_text(
                (30.0, y),
                line,
                fontsize=26.0,
                fontname=fontname,
                color=(0.04, 0.04, 0.04),
                **kwargs,
            )
            y += 48.0
        return page.get_pixmap(colorspace=pymupdf.csRGB, alpha=False)
    finally:
        doc.close()


def _try_render_pillow_png(lines: List[str], width: int = 900, height: int = 260) -> bytes | None:
    """Use PyMuPDF or Pillow + system font so CJK & equation OCR fixtures are crisp."""
    pix = _try_render_pymupdf_pixmap(lines, width=width, height=height)
    if pix is not None:
        return bytes(pix.tobytes("png"))

    try:
        from PIL import Image, ImageDraw, ImageFont  # type: ignore
    except ImportError:
        return None

    needs_cjk = any("\u4e00" <= ch <= "\u9fff" for line in lines for ch in line)
    cjk_font_candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyh.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
    ]
    latin_font_candidates = [
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]
    font_candidates = cjk_font_candidates if needs_cjk else (cjk_font_candidates + latin_font_candidates)

    font = None
    for path in font_candidates:
        if os.path.isfile(path):
            try:
                font = ImageFont.truetype(path, 28)
                break
            except OSError:
                continue
    if font is None:
        if needs_cjk:
            return None
        font = ImageFont.load_default()

    img = Image.new("RGB", (width, height), (255, 255, 255))
    draw = ImageDraw.Draw(img)

    y = 30
    for line in lines:
        draw.text((30, y), line, fill=(10, 10, 10), font=font)
        y += 48
    out = io.BytesIO()
    img.save(out, format="PNG")
    return out.getvalue()


def _render_rgb_for_pdf(lines: List[str], width: int = 840, height: int = 240) -> Tuple[int, int, bytes]:
    """Render crisp PyMuPDF / Pillow RGB bytes when available, falling back to 5x7 bitmap."""
    pix = _try_render_pymupdf_pixmap(lines, width=width, height=height)
    if pix is not None:
        return int(pix.width), int(pix.height), bytes(pix.samples)

    png_bytes = _try_render_pillow_png(lines, width=width, height=height)
    if png_bytes is not None:
        from PIL import Image  # type: ignore

        with Image.open(io.BytesIO(png_bytes)) as im:
            rgb = im.convert("RGB")
            return rgb.width, rgb.height, rgb.tobytes()
    return _render_bitmap_rgb(lines, width=width, height=height, scale=4)


def _pdf_escape(text: str) -> str:
    return text.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")


def _build_pdf(
    pages: List[Dict[str, object]],
    outlines: List[Tuple[str, int]] | None = None,
) -> bytes:
    """Build a valid PDF 1.4 with accurate xref offsets, text streams, optional Image XObjects, and outlines."""
    objects: List[bytes] = []

    def add_obj(body: bytes) -> int:
        objects.append(body)
        return len(objects)

    catalog_id = add_obj(b"")  # placeholder 1
    pages_id = add_obj(b"")  # placeholder 2
    font_id = add_obj(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")

    page_ids: List[int] = []
    for page in pages:
        text_lines = page.get("text_lines", [])
        image_rgb = page.get("image_rgb")  # (w, h, rgb_bytes)
        xobjects_entry = ""
        stream_parts: List[str] = []

        if text_lines:
            stream_parts.append("BT")
            y = 740
            for idx, line in enumerate(text_lines):  # type: ignore[arg-type]
                size = 18 if idx == 0 else 12
                stream_parts.append(f"/F1 {size} Tf")
                stream_parts.append(f"1 0 0 1 60 {y} Tm")
                stream_parts.append(f"({_pdf_escape(str(line))}) Tj")
                y -= 28 if idx == 0 else 20
            stream_parts.append("ET")

        if image_rgb is not None:
            w, h, rgb_bytes = image_rgb  # type: ignore[misc]
            compressed = zlib.compress(rgb_bytes)
            img_header = (
                f"<< /Type /XObject /Subtype /Image /Width {w} /Height {h} "
                f"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode "
                f"/Length {len(compressed)} >>\nstream\n"
            ).encode("ascii")
            img_id = add_obj(img_header + compressed + b"\nendstream")
            xobjects_entry = f" /XObject << /Im1 {img_id} 0 R >>"
            stream_parts.append(f"q {w * 0.6:.1f} 0 0 {h * 0.6:.1f} 50 480 cm /Im1 Do Q")

        stream_bytes = "\n".join(stream_parts).encode("latin-1", errors="replace")
        content_id = add_obj(
            f"<< /Length {len(stream_bytes)} >>\nstream\n".encode("ascii") + stream_bytes + b"\nendstream"
        )
        page_obj = (
            f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 612 792] "
            f"/Resources << /Font << /F1 {font_id} 0 R >>{xobjects_entry} >> "
            f"/Contents {content_id} 0 R >>"
        ).encode("ascii")
        page_ids.append(add_obj(page_obj))

    kids_str = " ".join(f"{pid} 0 R" for pid in page_ids)
    objects[pages_id - 1] = f"<< /Type /Pages /Kids [{kids_str}] /Count {len(page_ids)} >>".encode("ascii")

    outlines_ref = ""
    if outlines:
        outline_root_id = add_obj(b"")
        item_ids = [add_obj(b"") for _ in outlines]
        for idx, (title, page_idx) in enumerate(outlines):
            pid = page_ids[min(page_idx, len(page_ids) - 1)]
            prev_s = f" /Prev {item_ids[idx - 1]} 0 R" if idx > 0 else ""
            next_s = f" /Next {item_ids[idx + 1]} 0 R" if idx + 1 < len(item_ids) else ""
            objects[item_ids[idx] - 1] = (
                f"<< /Title ({_pdf_escape(title)}) /Parent {outline_root_id} 0 R"
                f"{prev_s}{next_s} /Dest [{pid} 0 R /Fit] >>"
            ).encode("latin-1", errors="replace")
        objects[outline_root_id - 1] = (
            f"<< /Type /Outlines /First {item_ids[0]} 0 R /Last {item_ids[-1]} 0 R /Count {len(item_ids)} >>"
        ).encode("ascii")
        outlines_ref = f" /Outlines {outline_root_id} 0 R"

    objects[catalog_id - 1] = f"<< /Type /Catalog /Pages {pages_id} 0 R{outlines_ref} >>".encode("ascii")

    buf = bytearray(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")
    offsets: List[int] = [0]
    for obj_num, body in enumerate(objects, start=1):
        offsets.append(len(buf))
        buf.extend(f"{obj_num} 0 obj\n".encode("ascii"))
        buf.extend(body)
        buf.extend(b"\nendobj\n")

    xref_pos = len(buf)
    buf.extend(f"xref\n0 {len(objects) + 1}\n".encode("ascii"))
    buf.extend(b"0000000000 65535 f \n")
    for off in offsets[1:]:
        buf.extend(f"{off:010d} 00000 n \n".encode("ascii"))
    buf.extend(
        f"trailer\n<< /Size {len(objects) + 1} /Root {catalog_id} 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode(
            "ascii"
        )
    )
    return bytes(buf)


def _write_pptx(path: Path, slides: List[Dict[str, object]], png_bytes: bytes | None = None) -> None:
    """Write a valid OOXML .pptx archive with optional speaker notes and embedded PNG."""
    has_notes = any(bool(s.get("notes")) for s in slides)
    has_image = any(bool(s.get("image")) for s in slides) and png_bytes is not None

    overrides = [
        '<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>',
        '<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>',
        '<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>',
    ]
    for idx, s in enumerate(slides, start=1):
        overrides.append(
            f'<Override PartName="/ppt/slides/slide{idx}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>'
        )
        if s.get("notes"):
            overrides.append(
                f'<Override PartName="/ppt/notesSlides/notesSlide{idx}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>'
            )
    if has_notes:
        overrides.append(
            '<Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"/>'
        )

    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Default Extension="png" ContentType="image/png"/>'
        + "".join(overrides)
        + "</Types>"
    )

    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>'
        "</Relationships>"
    )

    sld_ids = "".join(
        f'<p:sldId id="{255 + i}" r:id="rId{i + 1}"/>' for i in range(1, len(slides) + 1)
    )
    presentation_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
        f'<p:sldIdLst>{sld_ids}</p:sldIdLst>'
        '<p:sldSz cx="9144000" cy="6858000" type="screen4x3"/>'
        '<p:notesSz cx="6858000" cy="9144000"/>'
        "</p:presentation>"
    )

    pres_rels_items = [
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>'
    ]
    for i in range(1, len(slides) + 1):
        pres_rels_items.append(
            f'<Relationship Id="rId{i + 1}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i}.xml"/>'
        )
    if has_notes:
        pres_rels_items.append(
            f'<Relationship Id="rId{len(slides) + 2}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="notesMasters/notesMaster1.xml"/>'
        )
    pres_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        + "".join(pres_rels_items)
        + "</Relationships>"
    )

    slide_master = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        "<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>"
        '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'
        '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>'
        "</p:sldMaster>"
    )
    slide_master_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>'
        "</Relationships>"
    )
    slide_layout = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1">'
        '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>'
        "</p:sldLayout>"
    )
    slide_layout_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>'
        "</Relationships>"
    )
    notes_master = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:notesMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld>'
        "</p:notesMaster>"
    )

    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("ppt/presentation.xml", presentation_xml)
        zf.writestr("ppt/_rels/presentation.xml.rels", pres_rels)
        zf.writestr("ppt/slideMasters/slideMaster1.xml", slide_master)
        zf.writestr("ppt/slideMasters/_rels/slideMaster1.xml.rels", slide_master_rels)
        zf.writestr("ppt/slideLayouts/slideLayout1.xml", slide_layout)
        zf.writestr("ppt/slideLayouts/_rels/slideLayout1.xml.rels", slide_layout_rels)
        if has_notes:
            zf.writestr("ppt/notesMasters/notesMaster1.xml", notes_master)
        if has_image and png_bytes is not None:
            zf.writestr("ppt/media/image1.png", png_bytes)

        for idx, s in enumerate(slides, start=1):
            title = str(s.get("title", ""))
            body = str(s.get("body", ""))
            blank = bool(s.get("blank", False))
            shape_only = bool(s.get("shape_only", False))
            has_slide_img = bool(s.get("image")) and png_bytes is not None

            shapes: List[str] = []
            if not blank:
                if shape_only:
                    shapes.append(
                        '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Rect 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>'
                        '<p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="1828800" cy="914400"/></a:xfrm>'
                        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:sp>'
                    )
                else:
                    shapes.append(
                        '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>'
                        '<p:spPr><a:xfrm><a:off x="457200" y="274638"/><a:ext cx="8229600" cy="1143000"/></a:xfrm></p:spPr>'
                        f'<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>'
                    )
                    shapes.append(
                        '<p:sp><p:nvSpPr><p:cNvPr id="3" name="Content 2"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>'
                        '<p:spPr><a:xfrm><a:off x="457200" y="1600200"/><a:ext cx="8229600" cy="4525963"/></a:xfrm></p:spPr>'
                        f'<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp>'
                    )

            if has_slide_img:
                shapes.append(
                    '<p:pic><p:nvPicPr><p:cNvPr id="4" name="Picture 1"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>'
                    '<p:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
                    '<p:spPr><a:xfrm><a:off x="914400" y="3200000"/><a:ext cx="3657600" cy="1828800"/></a:xfrm>'
                    '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
                )

            slide_xml = (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
                'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
                'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
                "<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"
                + "".join(shapes)
                + "</p:spTree></p:cSld></p:sld>"
            )
            zf.writestr(f"ppt/slides/slide{idx}.xml", slide_xml)

            slide_rels = [
                '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>'
            ]
            if s.get("notes"):
                slide_rels.append(
                    f'<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide{idx}.xml"/>'
                )
            if has_slide_img:
                slide_rels.append(
                    '<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>'
                )
            zf.writestr(
                f"ppt/slides/_rels/slide{idx}.xml.rels",
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                + "".join(slide_rels)
                + "</Relationships>",
            )

            if s.get("notes"):
                notes_text = str(s["notes"])
                notes_xml = (
                    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                    '<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
                    'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
                    'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
                    '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
                    '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes Placeholder"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/>'
                    f'<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{notes_text}</a:t></a:r></a:p></p:txBody></p:sp>'
                    "</p:spTree></p:cSld></p:notes>"
                )
                zf.writestr(f"ppt/notesSlides/notesSlide{idx}.xml", notes_xml)
                zf.writestr(
                    f"ppt/notesSlides/_rels/notesSlide{idx}.xml.rels",
                    '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                    '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                    f'<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide{idx}.xml"/>'
                    '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="../notesMasters/notesMaster1.xml"/>'
                    "</Relationships>",
                )


def _write_docx(path: Path) -> None:
    """Write a valid OOXML .docx with Heading1, Heading2, bilingual paragraphs, and a table."""
    content_types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
        "</Types>"
    )
    root_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
        "</Relationships>"
    )
    doc_rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
        "</Relationships>"
    )
    styles_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        '<w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/></w:style>'
        '<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/></w:style>'
        "</w:styles>"
    )

    def para(text: str, style: str | None = None) -> str:
        ppr = f'<w:pPr><w:pStyle w:val="{style}"/></w:pPr>' if style else ""
        return f"<w:p>{ppr}<w:r><w:t>{text}</w:t></w:r></w:p>"

    def table(rows: List[List[str]]) -> str:
        trs = []
        for row in rows:
            tcs = "".join(f"<w:tc><w:p><w:r><w:t>{cell}</w:t></w:r></w:p></w:tc>" for cell in row)
            trs.append(f"<w:tr>{tcs}</w:tr>")
        return "<w:tbl>" + "".join(trs) + "</w:tbl>"

    body_parts = [
        para("Humanities Seminar &amp; Operating Systems Syllabus", "Heading1"),
        para("Week 1: Classic Literature and Modern Systems 教学大纲与操作系统", "Heading2"),
        para("Course readings cover Comparative Literature, Operating Systems Deadlock Prevention, and KS_DOCX_TOKEN."),
        para("Schedule Overview", "Heading2"),
        table([
            ["Week", "Topic", "Reading"],
            ["1", "Romanticism and Tragedy", "Ch.1-2"],
            ["2", "Process Synchronization &amp; Deadlock", "KS_DOCX_TABLE_CELL"],
        ]),
    ]
    document_xml = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">'
        "<w:body>" + "".join(body_parts) + "</w:body></w:document>"
    )

    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", root_rels)
        zf.writestr("word/_rels/document.xml.rels", doc_rels)
        zf.writestr("word/styles.xml", styles_xml)
        zf.writestr("word/document.xml", document_xml)


def _write_epub(path: Path, include_toc: bool = True) -> None:
    """Write a valid OCF EPUB 2/3 archive with uncompressed mimetype first."""
    container_xml = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
        '<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>'
        "</container>"
    )
    toc_item = '<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>' if include_toc else ""
    spine_attr = ' toc="ncx"' if include_toc else ""
    opf = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<package xmlns="http://www.idpf.org/2007/opf" unique-identifier="BookId" version="2.0">'
        '<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
        "<dc:title>KnowStar Literary Monograph</dc:title>"
        "<dc:language>en</dc:language>"
        '<dc:identifier id="BookId">urn:uuid:11111111-2222-3333-4444-555555555555</dc:identifier>'
        "</metadata>"
        "<manifest>"
        f"{toc_item}"
        '<item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>'
        '<item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>'
        "</manifest>"
        f"<spine{spine_attr}>"
        '<itemref idref="ch1"/>'
        '<itemref idref="ch2"/>'
        "</spine>"
        "</package>"
    )
    ncx = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">'
        "<head><meta name=\"dtb:uid\" content=\"urn:uuid:11111111-2222-3333-4444-555555555555\"/></head>"
        "<docTitle><text>KnowStar Literary Monograph</text></docTitle>"
        "<navMap>"
        '<navPoint id="np1" playOrder="1"><navLabel><text>Chapter 1: Narrative Form</text></navLabel><content src="ch1.xhtml"/></navPoint>'
        '<navPoint id="np2" playOrder="2"><navLabel><text>Chapter 2: Modernist Poetics</text></navLabel><content src="ch2.xhtml"/></navPoint>'
        "</navMap>"
        "</ncx>"
    )
    ch1 = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">'
        '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter 1: Narrative Form</title></head>'
        "<body><h1>Chapter 1: Narrative Form</h1>"
        "<p>Narrative perspective shapes reader interpretation across classical and modern works. KS_EPUB_CH1</p></body></html>"
    )
    ch2 = (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd">'
        '<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Chapter 2: Modernist Poetics</title></head>'
        "<body><h1>Chapter 2: Modernist Poetics</h1>"
        "<p>French Renaissance poetry and twentieth-century symbolism converge in comparative studies. KS_EPUB_CH2</p></body></html>"
    )

    with zipfile.ZipFile(path, "w") as zf:
        zf.writestr("mimetype", "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        zf.writestr("META-INF/container.xml", container_xml, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("OEBPS/content.opf", opf, compress_type=zipfile.ZIP_DEFLATED)
        if include_toc:
            zf.writestr("OEBPS/toc.ncx", ncx, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("OEBPS/ch1.xhtml", ch1, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("OEBPS/ch2.xhtml", ch2, compress_type=zipfile.ZIP_DEFLATED)


def generate_all_fixtures(output_dir: Path) -> Dict[str, str]:
    """Generate all deterministic E2E fixtures into `output_dir` and return a manifest map."""
    output_dir.mkdir(parents=True, exist_ok=True)
    files: Dict[str, Path] = {}

    # 1. PNG images (for OCR & PPTX media)
    en_w, en_h, en_rgb = _render_bitmap_rgb(["KNOWSTAR OCR TEST", "EIGENVALUE MATRIX 42"])
    ocr_en_png = _try_render_pillow_png(["KnowStar OCR Test", "Eigenvalue Matrix 42"]) or _encode_png_rgb(en_w, en_h, en_rgb)
    files["ocr_english_png"] = output_dir / "ocr_english.png"
    files["ocr_english_png"].write_bytes(ocr_en_png)

    zh_lines = ["特征值和特征向量", "操作系统死锁检测"]
    ocr_zh_png = _try_render_pillow_png(zh_lines) or _encode_png_rgb(*_render_bitmap_rgb(["ZH OCR FALLBACK", "KS EIGENVALUE 2026"]))
    files["ocr_chinese_png"] = output_dir / "ocr_chinese.png"
    files["ocr_chinese_png"].write_bytes(ocr_zh_png)

    blank_rgb = bytes([255] * (320 * 120 * 3))
    files["ocr_blank_png"] = output_dir / "ocr_blank.png"
    files["ocr_blank_png"].write_bytes(_encode_png_rgb(320, 120, blank_rgb))

    # 2. Digital PDFs
    digital_pdf = _build_pdf(
        pages=[
            {
                "text_lines": [
                    "KnowStar Algorithms Lecture 1",
                    "Binary Search Trees and Asymptotic Complexity",
                    "Merge sort runs in O(n log n) time across all inputs.",
                    "UniqueToken: KS_PDF_PAGE1_BST",
                ]
            },
            {
                "text_lines": [
                    "Chapter 2: Dynamic Programming",
                    "Shortest Path and Bellman-Ford Relaxation",
                    "UniqueToken: KS_PDF_PAGE2_BELLMAN",
                ]
            },
            {
                "text_lines": [
                    "Chapter 3: Graph Traversal",
                    "Dijkstra Priority Queue Shortest Path",
                    "UniqueToken: KS_PDF_PAGE3_DIJKSTRA",
                ]
            },
            {
                "text_lines": [
                    "Chapter 4: Linear Algebra & Eigenvalues",
                    "Characteristic polynomial det(A - lambda I) = 0",
                    "UniqueToken: KS_PDF_PAGE4_EIGEN",
                ]
            },
        ],
        outlines=[
            ("Lecture 1: Binary Search Trees", 0),
            ("Chapter 2: Dynamic Programming", 1),
            ("Chapter 3: Graph Traversal", 2),
            ("Chapter 4: Eigenvalues", 3),
        ],
    )
    files["digital_pdf"] = output_dir / "digital_algorithms.pdf"
    files["digital_pdf"].write_bytes(digital_pdf)

    calc_pdf = _build_pdf(
        pages=[
            {"text_lines": ["Advanced Calculus Chapter 1", "Limits and Continuity", "KS_CALC_PAGE1"]},
            {"text_lines": ["Chapter 2: Derivatives", "Chain rule and implicit differentiation", "KS_CALC_PAGE2"]},
            {"text_lines": ["Chapter 3: Integrals", "Fundamental theorem of calculus", "KS_CALC_PAGE3"]},
            {"text_lines": ["Chapter 4: Linear Systems", "Gaussian elimination and eigenvalues", "KS_CALC_PAGE4"]},
            {"text_lines": ["Chapter 5: Power Series", "Taylor series and Maclaurin expansion around x = 0", "KS_CALC_PAGE5_TAYLOR"]},
        ],
        outlines=[("Limits", 0), ("Derivatives", 1), ("Integrals", 2), ("Linear Systems", 3), ("Taylor Series", 4)],
    )
    files["calculus_pdf"] = output_dir / "stem_calculus_textbook.pdf"
    files["calculus_pdf"].write_bytes(calc_pdf)

    # 3. Scanned (image-only) and Hybrid PDFs
    scan_w, scan_h, scan_rgb = _render_rgb_for_pdf(["SCANNED HANDOUT", "EIGENVALUE FORMULA", "KS SCAN TOKEN 99"])
    scanned_pdf = _build_pdf(pages=[{"text_lines": [], "image_rgb": (scan_w, scan_h, scan_rgb)}])
    files["scanned_pdf"] = output_dir / "scanned_handout.pdf"
    files["scanned_pdf"].write_bytes(scanned_pdf)

    hybrid_pdf = _build_pdf(
        pages=[
            {"text_lines": ["Hybrid Page 1 Native Text", "Digital introduction to linear algebra.", "KS_HYBRID_NATIVE_P1"]},
            {"text_lines": [], "image_rgb": (scan_w, scan_h, scan_rgb)},
        ]
    )
    files["hybrid_pdf"] = output_dir / "hybrid_lecture.pdf"
    files["hybrid_pdf"].write_bytes(hybrid_pdf)

    # 4. PPTX files
    files["pptx_with_notes"] = output_dir / "algorithms_slides.pptx"
    _write_pptx(
        files["pptx_with_notes"],
        slides=[
            {"title": "Algorithms Overview", "body": "Sorting and Divide-and-Conquer O(n log n)", "notes": "Welcome students to algorithms."},
            {"title": "Graph Representations", "body": "Adjacency list vs matrix", "notes": "Explain sparse graphs.", "image": True},
            {"title": "Greedy Shortest Paths", "body": "Relaxing edges iteratively", "notes": "Shortest path Dijkstra algorithm priority queue 最短路径优化 KS_PPTX_NOTE_SLIDE3"},
        ],
        png_bytes=ocr_en_png,
    )

    files["pptx_blank_shapes"] = output_dir / "blank_shapes.pptx"
    _write_pptx(
        files["pptx_blank_shapes"],
        slides=[
            {"blank": True},
            {"shape_only": True},
        ],
    )

    files["pptx_12_slides"] = output_dir / "large_deck_12slides.pptx"
    _write_pptx(
        files["pptx_12_slides"],
        slides=[
            {"title": f"Slide {i}", "body": f"Content block {i}", "image": True}
            for i in range(1, 13)
        ],
        png_bytes=ocr_en_png,
    )

    # 5. DOCX
    files["docx_syllabus"] = output_dir / "literature_syllabus.docx"
    _write_docx(files["docx_syllabus"])

    # 6. EPUB
    files["epub_monograph"] = output_dir / "humanities_monograph.epub"
    _write_epub(files["epub_monograph"], include_toc=True)

    files["epub_no_toc"] = output_dir / "notoc_monograph.epub"
    _write_epub(files["epub_no_toc"], include_toc=False)

    # 7. Markdown & TXT
    files["md_cheatsheet"] = output_dir / "cheatsheet_bilingual.md"
    files["md_cheatsheet"].write_text(
        "# Algorithms Cheat Sheet 算法速记\n\n"
        "## Time Complexity 时间复杂度\n\n"
        "| Algorithm | Average | Worst |\n"
        "| --- | --- | --- |\n"
        "| Merge Sort | $O(n \\log n)$ | $O(n \\log n)$ |\n"
        "| Quick Sort | $O(n \\log n)$ | $O(n^2)$ |\n\n"
        "```python\n"
        "def binary_search(arr, target):\n"
        "    return 0\n"
        "```\n\n"
        "Operating system deadlock occurs under mutual exclusion, hold and wait, no preemption, and circular wait.\n"
        "KS_MD_OMEGA\n",
        encoding="utf-8",
    )

    long_md_sections = ["# Long Structured Study Guide\n"]
    for sec in range(1, 7):
        long_md_sections.append(f"\n## Section {sec}: Deep Theory 第{sec}章\n\n")
        para = (
            f"Section {sec} analyzes eigenvalue decomposition, gradient descent convergence, "
            "and balanced binary search tree invariants. "
            "特征值分解与梯度下降收敛性分析在机器学习和数值线性代数中具有核心地位。"
        )
        long_md_sections.append((" ".join([para] * 14)) + "\n")
    files["md_long"] = output_dir / "long_structured_article.md"
    files["md_long"].write_text("".join(long_md_sections), encoding="utf-8")

    files["txt_bilingual"] = output_dir / "reading_notes.txt"
    files["txt_bilingual"].write_text(
        "KnowStar Reading Notes\n"
        "第一段：操作系统死锁与银行家算法。\n"
        "Second paragraph: Deadlock prevention breaks circular wait. KS_TXT_NOTE\n",
        encoding="utf-8",
    )

    files["txt_bom_crlf"] = output_dir / "bom_crlf_notes.txt"
    files["txt_bom_crlf"].write_bytes(b"\xef\xbb\xbfLine one with BOM\r\nLine two CRLF \xe4\xb8\xad\xe6\x96\x87\r\n")

    files["txt_latin1"] = output_dir / "latin1_legacy.txt"
    files["txt_latin1"].write_bytes(b"Caf\xe9 na\xefve r\xe9sum\xe9 with non-UTF8 bytes.\n")

    # 8. Unicode / space path fixture
    unicode_dir = output_dir / "课程资料 (2026)"
    unicode_dir.mkdir(parents=True, exist_ok=True)
    files["unicode_path_md"] = unicode_dir / "高数笔记 (Lecture 1).md"
    files["unicode_path_md"].write_text("# 高数笔记\n\n泰勒展开与极限。\n", encoding="utf-8")

    # 9. Corrupt, empty, legacy & unsupported edge fixtures
    files["empty_pdf"] = output_dir / "empty_zero.pdf"
    files["empty_pdf"].write_bytes(b"")

    files["empty_txt"] = output_dir / "empty_zero.txt"
    files["empty_txt"].write_bytes(b"")

    files["corrupt_pdf"] = output_dir / "corrupt_truncated.pdf"
    files["corrupt_pdf"].write_bytes(b"%PDF-1.4\n1 0 obj\n<< /Broken ")

    files["corrupt_docx"] = output_dir / "corrupt_zip.docx"
    files["corrupt_docx"].write_bytes(b"NOT_A_ZIP_DOCX_HEADER_12345")

    files["corrupt_pptx"] = output_dir / "corrupt_zip.pptx"
    files["corrupt_pptx"].write_bytes(b"NOT_A_ZIP_PPTX_HEADER_12345")

    files["corrupt_epub"] = output_dir / "corrupt_zip.epub"
    files["corrupt_epub"].write_bytes(b"NOT_A_ZIP_EPUB_HEADER_12345")

    ole2_header = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1" + b"\x00" * 504
    files["legacy_ppt"] = output_dir / "legacy_deck.ppt"
    files["legacy_ppt"].write_bytes(ole2_header)

    files["legacy_doc"] = output_dir / "legacy_doc.doc"
    files["legacy_doc"].write_bytes(ole2_header)

    files["legacy_upper_ppt"] = output_dir / "UPPERCASE_DECK.PPT"
    files["legacy_upper_ppt"].write_bytes(ole2_header)

    files["legacy_upper_doc"] = output_dir / "UPPERCASE_DOC.DOC"
    files["legacy_upper_doc"].write_bytes(ole2_header)

    files["legacy_rtf_doc"] = output_dir / "rtf_disguised.doc"
    files["legacy_rtf_doc"].write_text(r"{\rtf1\ansi Fake RTF inside .doc}", encoding="ascii")

    files["unsupported_zip"] = output_dir / "unsupported_archive.zip"
    with zipfile.ZipFile(files["unsupported_zip"], "w") as zf:
        zf.writestr("readme.txt", "unsupported container")

    files["unsupported_bin"] = output_dir / "unsupported_binary.bin"
    files["unsupported_bin"].write_bytes(b"\x7fELF\x02\x01\x01\x00")

    files["corrupt_png"] = output_dir / "corrupt_image.png"
    files["corrupt_png"].write_bytes(b"\x89PNG\r\n\x1a\nCORRUPTED_PNG_PAYLOAD")

    # 10. M2 / M3 fixtures: 200-page textbook PDF, sample exam PDF, mistake photo PNG
    chapter_specs = [
        ("Limits and Continuity", "Epsilon-delta definitions, squeeze theorem, and asymptotic limits"),
        ("Derivatives and Differentiation", "Chain rule, implicit differentiation, and Taylor linearization"),
        ("Definite and Indefinite Integrals", "Riemann sums, integration by parts, and fundamental theorem"),
        ("Linear Algebra and Eigenvalues", "Matrix rank, orthogonal projections, and det(A - lambda I) = 0"),
        ("Differential Equations", "First-order linear ODEs, characteristic roots, and stability"),
        ("Probability and Distributions", "Bayes theorem, expectation, variance, and normal approximations"),
        ("Vector Calculus", "Gradient, divergence, curl, and Stokes theorem over manifolds"),
        ("Fourier Analysis", "Orthogonal trigonometric series, transforms, and Parseval identity"),
        ("Graph Algorithms", "Shortest paths, Dijkstra priority queues, and dynamic programming"),
        ("Numerical Optimization", "Convexity, gradient descent step size, and Newton-Raphson convergence"),
    ]
    tb_pages: List[Dict[str, object]] = []
    tb_outlines: List[Tuple[str, int]] = []
    for ch_idx, (ch_title, ch_topic) in enumerate(chapter_specs, start=1):
        tb_outlines.append((f"Chapter {ch_idx}: {ch_title}", (ch_idx - 1) * 20))
        for local_p in range(1, 21):
            global_p = (ch_idx - 1) * 20 + local_p
            marker = f"KS_TB200_CH{ch_idx:02d}_P{global_p:03d}"
            header = (
                f"Chapter {ch_idx}: {ch_title}"
                if local_p == 1
                else f"Chapter {ch_idx} Section {local_p}: {ch_title}"
            )
            tb_pages.append(
                {
                    "text_lines": [
                        header,
                        f"Marker: {marker}",
                        f"Core concept ({marker}): {ch_topic} with rigorous proof and worked examples.",
                        f"Key equation for page {global_p}: det(A - lambda I) = 0 and f(x + h) = f(x) + h f'(x).",
                        f"Practice takeaway {global_p}: connect chapter {ch_idx} definitions to problem-solving steps.",
                    ]
                }
            )
    files["textbook_200p_pdf"] = output_dir / "textbook_200p.pdf"
    files["textbook_200p_pdf"].write_bytes(_build_pdf(tb_pages, outlines=tb_outlines))

    sample_exam_pdf = _build_pdf(
        pages=[
            {
                "text_lines": [
                    "Part I: Objective Questions (KS_EXAM_PART1)",
                    "Q1 [MCQ] KS_EXAM_OBJ_Q1: What is the derivative of sin(2x)? (A) 2cos(2x) (B) cos(2x) (C) -2cos(2x) (D) sin(2x)",
                    "Q2 [MCQ] KS_EXAM_OBJ_Q2: For det(A - lambda I) = 0, eigenvalues of diag(3, 5) are: (A) 3, 5 (B) 1, 8 (C) 0, 15 (D) -3, -5",
                    "Q3 [TF] KS_EXAM_OBJ_Q3: True or False: Every continuous function on [a, b] is Riemann integrable. Answer: True",
                ]
            },
            {
                "text_lines": [
                    "Part II: Subjective Problems (KS_EXAM_PART2)",
                    "Q4 [Calculation] KS_EXAM_SUBJ_Q4: Compute the eigenvalues of A = [[4, 1], [2, 3]] and show the characteristic polynomial.",
                    "Q5 [Short Answer] KS_EXAM_SUBJ_Q5: Explain why gradient descent requires bounded step size eta < 2/L for L-smooth convex functions.",
                ]
            },
        ],
        outlines=[
            ("Part I: Objective Questions", 0),
            ("Part II: Subjective Problems", 1),
        ],
    )
    files["sample_exam_pdf"] = output_dir / "sample_exam.pdf"
    files["sample_exam_pdf"].write_bytes(sample_exam_pdf)

    mistake_lines = [
        "Problem: Solve 2x + 5 = 17",
        "Student answer: x = 5",
        "Correct answer: x = 6",
        "KS MISTAKE PHOTO 2026",
    ]
    mistake_png = _try_render_pillow_png(mistake_lines, width=900, height=260) or _encode_png_rgb(
        *_render_bitmap_rgb(["PROBLEM: 2X + 5 = 17", "STUDENT: X = 5", "CORRECT: X = 6", "KS MISTAKE 2026"])
    )
    files["mistake_photo_png"] = output_dir / "mistake_photo.png"
    files["mistake_photo_png"].write_bytes(mistake_png)

    manifest = {k: str(v) for k, v in files.items()}
    (output_dir / "manifest.json").write_text(json.dumps(manifest, indent=2), encoding="utf-8")
    return manifest


def create_fake_soffice_shim(
    bin_dir: Path,
    converted_docx: Path,
    converted_pptx: Path,
    mode: str = "success",
) -> Path:
    """Create an isolated temporary PATH-shimmed `soffice` executable for M1-03 testing."""
    bin_dir.mkdir(parents=True, exist_ok=True)
    helper_py = bin_dir / "_fake_soffice.py"
    helper_py.write_text(
        f"""import shutil, sys, time
from pathlib import Path

MODE = {mode!r}
DOCX_SRC = Path({str(converted_docx)!r})
PPTX_SRC = Path({str(converted_pptx)!r})

if MODE == "fail":
    sys.stderr.write("Simulated soffice conversion failure\\n")
    sys.exit(2)
if MODE == "timeout":
    time.sleep(120)
    sys.exit(0)

args = sys.argv[1:]
outdir = Path(".")
target_fmt = "docx"
src_file = None
for i, a in enumerate(args):
    if a == "--outdir" and i + 1 < len(args):
        outdir = Path(args[i + 1])
    elif a == "--convert-to" and i + 1 < len(args):
        target_fmt = args[i + 1].lower()
    elif not a.startswith("-") and (i == 0 or args[i - 1] not in ("--outdir", "--convert-to")):
        src_file = Path(a)

outdir.mkdir(parents=True, exist_ok=True)
stem = src_file.stem if src_file else "converted"
if target_fmt.startswith("ppt") or (src_file and src_file.suffix.lower() == ".ppt"):
    shutil.copy2(PPTX_SRC, outdir / f"{{stem}}.pptx")
else:
    shutil.copy2(DOCX_SRC, outdir / f"{{stem}}.docx")
""",
        encoding="utf-8",
    )

    py_exe = sys.executable
    if os.name == "nt":
        shim = bin_dir / "soffice.cmd"
        shim.write_text(f'@echo off\r\n"{py_exe}" "{helper_py}" %*\r\n', encoding="utf-8")
        return shim
    shim = bin_dir / "soffice"
    shim.write_text(f'#!/usr/bin/env sh\nexec "{py_exe}" "{helper_py}" "$@"\n', encoding="utf-8")
    shim.chmod(shim.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return shim


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate KnowStar E2E fixtures")
    parser.add_argument(
        "--out",
        type=Path,
        default=Path(__file__).resolve().parent.parent / ".generated",
        help="Output directory for generated fixtures",
    )
    args = parser.parse_args()
    manifest = generate_all_fixtures(args.out)
    print(f"Generated {len(manifest)} fixtures in {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
