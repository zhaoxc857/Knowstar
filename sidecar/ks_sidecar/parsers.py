from __future__ import annotations

import copy
import gc
import hashlib
import itertools
import json
import logging
import re
import threading
import unicodedata
from collections import Counter, OrderedDict
from pathlib import Path
from typing import Any

from ks_sidecar.memory import touch_activity, trim_process_memory
from ks_sidecar.pdf_clock_table import ClockTable, clock_tables
from ks_sidecar.pdf_math import math_layout, normalize_table_symbols
from ks_sidecar.pdf_overprint import restore_overprinted_bits
from ks_sidecar.rpc import ProgressFn, RpcException

logger = logging.getLogger(__name__)

PARSE_CACHE_MAX_ENTRIES = 64
PARSE_CACHE_MAX_BYTES = 16 * 1024 * 1024
MAX_STAGED_OCR_DIM = 1800

_parse_cache_lock = threading.Lock()
_PARSE_CACHE: OrderedDict[tuple[Any, ...], dict[str, Any]] = OrderedDict()
_PARSE_CACHE_SIZES: dict[tuple[Any, ...], int] = {}
_PARSE_CACHE_TOTAL_BYTES = 0

SUPPORTED_KINDS = {"pdf"}
EXTENSION_TO_KIND = {
    ".pdf": "pdf",
}

SAFE_IMAGE_EXTENSIONS: frozenset[str] = frozenset(
    {"png", "jpg", "jpeg", "webp", "gif", "bmp"}
)
_UNSAFE_PAYLOAD_PREFIXES = (
    b"<svg",
    b"<?xml",
    b"<!doctype",
    b"<html",
    b"<script",
    b"mz",
)


def _estimate_doctree_bytes(doctree: dict[str, Any]) -> int:
    total = len(str(doctree.get("title") or ""))

    def _walk(sections: list[dict[str, Any]]) -> int:
        acc = 0
        for sec in sections:
            acc += len(str(sec.get("title") or "")) + 64
            for blk in sec.get("blocks", ()):
                txt = blk.get("text")
                if isinstance(txt, str):
                    acc += len(txt) * 2
                acc += 64
            acc += _walk(sec.get("children", ()))
        return acc

    return total + _walk(doctree.get("sections", ()))


def clear_parse_cache() -> None:
    """Clear the LRU SHA-256 content-hash PDF document parse cache."""
    global _PARSE_CACHE_TOTAL_BYTES
    with _parse_cache_lock:
        _PARSE_CACHE.clear()
        _PARSE_CACHE_SIZES.clear()
        _PARSE_CACHE_TOTAL_BYTES = 0


def _sha256_file(path: Path) -> str:
    with path.open("rb") as fh:
        if hasattr(hashlib, "file_digest"):
            return hashlib.file_digest(fh, "sha256").hexdigest()
        hasher = hashlib.sha256()
        while chunk := fh.read(1024 * 1024):
            hasher.update(chunk)
        return hasher.hexdigest()


def _cached_doctree_outputs_exist(doctree: dict[str, Any]) -> bool:
    """Verify all extracted image_path and pending_ocr_pages artifacts referenced by a cached doctree exist."""

    def _sections_ok(sections: list[dict[str, Any]]) -> bool:
        for sec in sections:
            for blk in sec.get("blocks", ()):
                for field in ("slide_image_path", "image_path"):
                    ref_path = blk.get(field)
                    if ref_path and not Path(ref_path).is_file():
                        return False
            if not _sections_ok(sec.get("children", ())):
                return False
        return True

    for pending in doctree.get("pending_ocr_pages", ()):
        staged_img = pending.get("image_path") if isinstance(pending, dict) else None
        if staged_img and not Path(staged_img).is_file():
            return False

    return _sections_ok(doctree.get("sections", ()))


def detect_lang(text: str) -> str | None:
    if not text:
        return None
    cjk_count = 0
    latin_count = 0
    for ch in text:
        if "\u4e00" <= ch <= "\u9fff":
            cjk_count += 1
        elif ("a" <= ch <= "z") or ("A" <= ch <= "Z"):
            latin_count += 1
    total = cjk_count + latin_count
    if total == 0:
        return None
    if cjk_count >= 5 and latin_count >= 15:
        return "zh-en"
    return "zh" if cjk_count >= latin_count else "en"


def _make_block(
    block_type: str,
    page: int,
    *,
    text: str | None = None,
    bbox: list[float] | None = None,
    source: str | None = "native",
    image_path: str | None = None,
    slide_image_path: str | None = None,
) -> dict[str, Any]:
    return {
        "type": block_type,
        "text": text,
        "page": int(page),
        "bbox": bbox,
        "source": source,
        "image_path": image_path,
        "slide_image_path": slide_image_path,
    }


def _make_section(
    title: str,
    level: int,
    page_start: int,
    page_end: int,
    blocks: list[dict[str, Any]] | None = None,
    children: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    return {
        "title": title,
        "level": int(level),
        "page_start": int(page_start),
        "page_end": int(page_end),
        "blocks": blocks if blocks is not None else [],
        "children": children if children is not None else [],
    }


def _rows_to_markdown_table(rows: list[list[str]]) -> str:
    if not rows:
        return ""
    col_count = max(len(r) for r in rows)
    if col_count == 0:
        return ""
    normalized = [
        [cell.replace("|", "\\|").replace("\n", " ").strip() for cell in (r + [""] * (col_count - len(r)))]
        for r in rows
    ]
    header = "| " + " | ".join(normalized[0]) + " |"
    sep = "| " + " | ".join(["---"] * col_count) + " |"
    body = ["| " + " | ".join(r) + " |" for r in normalized[1:]]
    return "\n".join([header, sep, *body])


def _gather_text_from_sections(sections: list[dict[str, Any]]) -> str:
    parts: list[str] = []
    for sec in sections:
        if sec.get("title"):
            parts.append(str(sec["title"]))
        for blk in sec.get("blocks", []):
            if blk.get("text"):
                parts.append(str(blk["text"]))
        parts.append(_gather_text_from_sections(sec.get("children", [])))
    return "\n".join(p for p in parts if p)


def _finalize_section_pages(sec: dict[str, Any]) -> None:
    pages: list[int] = []
    for blk in sec["blocks"]:
        if isinstance(blk.get("page"), int):
            pages.append(blk["page"])
    for child in sec["children"]:
        _finalize_section_pages(child)
        pages.append(child["page_start"])
        pages.append(child["page_end"])
    if pages:
        sec["page_start"] = min(sec["page_start"], min(pages))
        sec["page_end"] = max(sec["page_end"], max(pages))


def _build_nested_sections(
    flat_items: list[tuple[int, str, int, int, list[dict[str, Any]]]],
    fallback_title: str,
) -> list[dict[str, Any]]:
    if not flat_items:
        return [_make_section(fallback_title, 1, 1, 1, blocks=[])]

    roots: list[dict[str, Any]] = []
    stack: list[tuple[int, dict[str, Any]]] = []
    for level, title, p_start, p_end, blocks in flat_items:
        node = _make_section(title, level, p_start, p_end, blocks=blocks)
        while stack and stack[-1][0] >= level:
            stack.pop()
        if stack:
            stack[-1][1]["children"].append(node)
        else:
            roots.append(node)
        stack.append((level, node))

    for root in roots:
        _finalize_section_pages(root)
    return roots


# ---------------------------------------------------------------------------
# PDF Parser (PyMuPDF + two-column layout + booktabs tables + 150-DPI OCR staging)
# ---------------------------------------------------------------------------

_PDF_PUA_BULLETS = str.maketrans({
    "\uf070": "•",
    "\uf06c": "•",
    "\uf0a7": "•",
    "\uf0b7": "•",
    "\uf0d8": "•",
    "\uf0fc": "•",
})
_PDF_PUA_STRIP_RE = re.compile(
    r"[\ue000-\uf8ff\ufffd\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\ufeff\u200b-\u200f\u202a-\u202e\u2060-\u206f]"
)
_EXT_LATIN_MOJIBAKE_CLUSTER_RE = re.compile(r"[\u00a1-\u00ff]{2,}")
_GARBLED_TEXT_MEANINGFUL_RE = re.compile(r"[A-Za-z0-9\u4e00-\u9fff\u3400-\u4dbf]")

_PdfTextBlockMeta = tuple[float, float, float, float, list[tuple[float, str]]]


def _clean_pdf_span_text(raw: str) -> str:
    if not raw:
        return ""
    cleaned = raw.translate(_PDF_PUA_BULLETS)
    cleaned = _PDF_PUA_STRIP_RE.sub("", cleaned)
    return cleaned.strip()


def _is_garbled_pdf_text(raw_text: str, cleaned_text: str) -> bool:
    """Detect broken ToUnicode CMap / CID-encoded / mojibake PDF text layers that require OCR."""
    raw_non_ws = re.sub(r"\s+", "", raw_text)
    if len(raw_non_ws) < 12:
        return False

    cleaned_non_ws = re.sub(r"\s+", "", cleaned_text)
    corrupt_chars = sum(
        1
        for ch in raw_non_ws
        if ch == "\ufffd"
        or ("\ue000" <= ch <= "\uf8ff" and ch not in "\uf070\uf06c\uf0a7\uf0b7\uf0d8\uf0fc")
        or ord(ch) < 0x20
        or (0x7F <= ord(ch) <= 0x9F)
    )
    if corrupt_chars >= 8 and (corrupt_chars / len(raw_non_ws)) >= 0.18:
        return True
    if len(raw_non_ws) >= 24 and (len(cleaned_non_ws) / len(raw_non_ws)) < 0.55:
        return True

    if len(cleaned_non_ws) < 16:
        return False

    # Classic GBK / UTF-8 decoded as Latin-1 in broken Chinese PDF fonts (e.g., "ÐÅÏ¢ÂÛ", "Ãû³Æ").
    ext_latin = sum(1 for ch in cleaned_non_ws if 0x00A1 <= ord(ch) <= 0x00FF)
    ext_clusters = _EXT_LATIN_MOJIBAKE_CLUSTER_RE.findall(cleaned_non_ws)
    cjk_count = sum(1 for ch in cleaned_non_ws if "\u4e00" <= ch <= "\u9fff")
    if (
        ext_latin >= 8 and (ext_latin / len(cleaned_non_ws)) >= 0.15
        and (len(ext_clusters) >= 3 or (cjk_count == 0 and sum(len(c) for c in ext_clusters) >= 6))
    ):
        return True

    # CID / custom symbol font remapping where almost every glyph becomes raw punctuation/symbols.
    if len(cleaned_non_ws) >= 30:
        meaningful = len(_GARBLED_TEXT_MEANINGFUL_RE.findall(cleaned_non_ws))
        if (meaningful / len(cleaned_non_ws)) < 0.35:
            return True

    return False


def _pdf_dict_flags(pymupdf_mod: Any) -> int:
    base = int(getattr(pymupdf_mod, "TEXTFLAGS_DICT", 0))
    preserve_images = int(getattr(pymupdf_mod, "TEXT_PRESERVE_IMAGES", 0))
    return base & ~preserve_images


def _order_pdf_blocks_two_column_aware(
    blocks_meta: list[_PdfTextBlockMeta],
    page_w: float,
) -> list[_PdfTextBlockMeta]:
    if len(blocks_meta) < 2 or page_w < 120.0:
        return sorted(blocks_meta, key=lambda b: (round(b[0] / 8.0), b[2]))

    best_split: float | None = None
    best_score: tuple[int, float] = (-1, -1.0)
    for ratio in (0.50, 0.48, 0.52, 0.45, 0.55, 0.42, 0.58):
        cand_x = page_w * ratio
        left_cands: list[_PdfTextBlockMeta] = []
        right_cands: list[_PdfTextBlockMeta] = []
        full_cands: list[_PdfTextBlockMeta] = []
        for blk in blocks_meta:
            _by0, _by1, bx0, bx1, _lines = blk
            bw = bx1 - bx0
            if bx1 <= cand_x + 6.0 and bw <= page_w * 0.58:
                left_cands.append(blk)
            elif bx0 >= cand_x - 6.0 and bw <= page_w * 0.58:
                right_cands.append(blk)
            else:
                full_cands.append(blk)

        if not left_cands or not right_cands:
            continue
        left_lines = sum(len(b[4]) for b in left_cands)
        right_lines = sum(len(b[4]) for b in right_cands)
        if left_lines < 2 or right_lines < 2:
            continue

        gutter = min(b[2] for b in right_cands) - max(b[3] for b in left_cands)
        if gutter < 6.0:
            continue

        left_min_y = min(b[0] for b in left_cands)
        left_max_y = max(b[1] for b in left_cands)
        right_min_y = min(b[0] for b in right_cands)
        right_max_y = max(b[1] for b in right_cands)
        y_overlap = min(left_max_y, right_max_y) - max(left_min_y, right_min_y)
        if y_overlap < 4.0 and abs(left_min_y - right_min_y) > 24.0:
            continue

        col_chars = sum(len(t) for b in left_cands + right_cands for _, t in b[4])
        full_chars = sum(len(t) for b in full_cands for _, t in b[4])
        if col_chars < 16:
            continue
        if full_chars > col_chars * 3 and left_lines <= 2 and right_lines <= 2:
            continue

        score = (len(left_cands) + len(right_cands), gutter)
        if score > best_score:
            best_score = score
            best_split = cand_x

    if best_split is None:
        return sorted(blocks_meta, key=lambda b: (round(b[0] / 8.0), b[2]))

    raw_left: list[_PdfTextBlockMeta] = []
    raw_right: list[_PdfTextBlockMeta] = []
    full_blocks: list[_PdfTextBlockMeta] = []
    for blk in blocks_meta:
        _by0, _by1, bx0, bx1, _lines = blk
        bw = bx1 - bx0
        if bx1 <= best_split + 6.0 and bw <= page_w * 0.58:
            raw_left.append(blk)
        elif bx0 >= best_split - 6.0 and bw <= page_w * 0.58:
            raw_right.append(blk)
        else:
            full_blocks.append(blk)

    all_col = raw_left + raw_right
    left_blocks: list[_PdfTextBlockMeta] = []
    right_blocks: list[_PdfTextBlockMeta] = []
    for side, bucket in (("L", raw_left), ("R", raw_right)):
        for blk in bucket:
            by0, by1, bx0, bx1, lines_out = blk
            cx = (bx0 + bx1) * 0.5
            others = [o for o in all_col if o is not blk]
            if (
                others
                and len(lines_out) == 1
                and len(lines_out[0][1]) <= 40
                and abs(cx - page_w * 0.5) <= page_w * 0.14
            ):
                others_min_y = min(o[0] for o in others)
                others_max_y = max(o[1] for o in others)
                if by1 < others_min_y - 6.0 or by0 > others_max_y + 10.0:
                    full_blocks.append(blk)
                    continue
            if side == "L":
                left_blocks.append(blk)
            else:
                right_blocks.append(blk)

    if not left_blocks or not right_blocks:
        return sorted(blocks_meta, key=lambda b: (round(b[0] / 8.0), b[2]))

    full_blocks.sort(key=lambda b: (round(b[0] / 8.0), b[2]))
    left_blocks.sort(key=lambda b: (b[0], b[2]))
    right_blocks.sort(key=lambda b: (b[0], b[2]))

    ordered: list[_PdfTextBlockMeta] = []
    li = 0
    ri = 0
    for f_blk in full_blocks:
        fy_top = f_blk[0]
        band_left: list[_PdfTextBlockMeta] = []
        band_right: list[_PdfTextBlockMeta] = []
        while li < len(left_blocks) and (left_blocks[li][0] + left_blocks[li][1]) * 0.5 < fy_top:
            band_left.append(left_blocks[li])
            li += 1
        while ri < len(right_blocks) and (right_blocks[ri][0] + right_blocks[ri][1]) * 0.5 < fy_top:
            band_right.append(right_blocks[ri])
            ri += 1
        ordered.extend(band_left)
        ordered.extend(band_right)
        ordered.append(f_blk)

    if li < len(left_blocks):
        ordered.extend(left_blocks[li:])
    if ri < len(right_blocks):
        ordered.extend(right_blocks[ri:])
    return ordered


def _extract_pdf_page_markdown_from_dict(
    text_dict: dict[str, Any], page: Any = None, *, tables: list[ClockTable] | None = None
) -> tuple[str, str]:
    layout = math_layout(text_dict.get("blocks", ()), page)
    if tables is not None:
        try:
            tables.extend(clock_tables(page, text_dict))
        except Exception as exc:  # noqa: BLE001
            logger.debug("Using original timing-table text: %s", exc)
        # Only suppress spans emitted in a complete table block below.
        layout.update((token, "") for t in tables for token in t.spans)
    page_w = float(text_dict.get("width") or 0.0)
    parsed_blocks: list[tuple[tuple[float, float, float, float], list[tuple[float, float, float, float, float, str]]]] = []
    all_sizes: list[float] = []
    max_x1 = 0.0
    min_x0 = float("inf")

    for block in text_dict.get("blocks", []):
        if block.get("type") != 0:
            continue
        bbox = block.get("bbox") or (0.0, 0.0, 0.0, 0.0)
        bx0, by0, bx1, by1 = float(bbox[0]), float(bbox[1]), float(bbox[2]), float(bbox[3])
        line_entries: list[tuple[float, float, float, float, float, str]] = []
        for line in block.get("lines", []):
            lb = line.get("bbox") or (bx0, by0, bx1, by1)
            lx0, ly0, lx1, ly1 = float(lb[0]), float(lb[1]), float(lb[2]), float(lb[3])
            parts: list[str] = []
            sizes: list[float] = []
            for span in line.get("spans", []):
                t = _clean_pdf_span_text(str(layout.get(id(span), span.get("text", ""))))
                if t:
                    sz = float(span.get("size", 0.0))
                    parts.append(t)
                    sizes.append(sz)
                    all_sizes.append(sz)
            if parts and sizes:
                line_entries.append((lx0, ly0, lx1, ly1, max(sizes), " ".join(parts)))
                max_x1 = max(max_x1, lx1)
                min_x0 = min(min_x0, lx0)
        if line_entries:
            parsed_blocks.append(((bx0, by0, bx1, by1), line_entries))

    if not parsed_blocks or not all_sizes:
        return "", ""

    if page_w <= 0.0:
        page_w = (max_x1 + min_x0) if min_x0 < float("inf") else max_x1

    blocks_meta: list[_PdfTextBlockMeta] = []
    for (bx0, by0, bx1, by1), line_entries in parsed_blocks:
        if page_w > 120.0 and (bx1 - bx0) > page_w * 0.55 and len(line_entries) >= 2:
            crosses_center = any(
                le[0] < page_w * 0.46 and le[2] > page_w * 0.54 for le in line_entries
            )
            if not crosses_center:
                left_le = [le for le in line_entries if le[2] <= page_w * 0.52]
                right_le = [le for le in line_entries if le[0] >= page_w * 0.48]
                if left_le and right_le and len(left_le) + len(right_le) == len(line_entries):
                    for sub in (left_le, right_le):
                        sub.sort(key=lambda le: (le[1], le[0]))
                        blocks_meta.append(
                            (
                                min(le[1] for le in sub),
                                max(le[3] for le in sub),
                                min(le[0] for le in sub),
                                max(le[2] for le in sub),
                                [(le[4], le[5]) for le in sub],
                            )
                        )
                    continue
        blocks_meta.append(
            (by0, by1, bx0, bx1, [(le[4], le[5]) for le in line_entries])
        )

    sorted_sizes = sorted(all_sizes)
    median_size = sorted_sizes[len(sorted_sizes) // 2]
    ordered_blocks = _order_pdf_blocks_two_column_aware(blocks_meta, page_w)

    md_parts: list[str] = []
    plain_parts: list[str] = []
    for _by0, _by1, _bx0, _bx1, lines_out in ordered_blocks:
        block_lines: list[str] = []
        plain_lines: list[str] = []
        for sz, txt in lines_out:
            plain_lines.append(txt)
            if (
                median_size > 0
                and sz >= median_size * 1.25
                and r"\frac{" not in txt
                and not re.match(r"^(?:[A-Za-zΑ-ω][′']?(?:_\{[^}]+\})?(?:\([A-Za-z, ]+\))?)?\s*=", txt)
                and 2 <= len(txt) <= 100
                and not txt.startswith("#")
            ):
                block_lines.append(f"## {txt}")
            else:
                block_lines.append(txt)
        md_parts.append("\n".join(block_lines))
        plain_parts.append("\n".join(plain_lines))
    joined_md = "\n\n".join(md_parts).strip()
    joined_plain = "\n\n".join(plain_parts).strip()
    if joined_md:
        return joined_md, joined_plain
    return "", ""


def _extract_pdf_page_markdown(doc: Any, page_idx: int) -> str:
    import pymupdf

    page = doc[page_idx]
    try:
        text_dict = page.get_text("dict", flags=_pdf_dict_flags(pymupdf))
        joined_md, _ = _extract_pdf_page_markdown_from_dict(text_dict, page)
        if joined_md:
            return joined_md
    except Exception as exc:  # noqa: BLE001
        logger.debug("Fast PDF dict extraction fallback on page %d: %s", page_idx + 1, exc)

    return page.get_text("text").strip()


def _inspect_pdf_table_candidates(
    page: Any,
) -> tuple[bool, list[tuple[float, float, float, float]]]:
    """Detect grid table signals and horizontal-rule clusters for LaTeX booktabs three-line tables."""
    try:
        pw = max(1.0, float(page.rect.width))
        ph = max(1.0, float(page.rect.height))
        drawings = page.get_drawings()
        if not drawings or len(drawings) > 1500:
            return False, []

        h_ys: set[int] = set()
        v_xs: set[int] = set()
        rects: list[tuple[int, int]] = []
        raw_h_rules: list[tuple[float, float, float]] = []

        for d in drawings:
            has_stroke = d.get("color") is not None
            has_fill = d.get("fill") is not None
            if not has_stroke and not has_fill:
                continue

            d_rect = d.get("rect")
            if d_rect is not None:
                rw = float(d_rect.width)
                rh = float(d_rect.height)
                if rw >= 40.0 and 0.0 <= rh <= 3.5:
                    y_mid = (float(d_rect.y0) + float(d_rect.y1)) * 0.5
                    raw_h_rules.append((y_mid, float(d_rect.x0), float(d_rect.x1)))
                    h_ys.add(round(y_mid / 4.0))

            for item in d.get("items", ()):
                op = item[0]
                if op == "l" and has_stroke:
                    p1, p2 = item[1], item[2]
                    x0, x1 = min(float(p1.x), float(p2.x)), max(float(p1.x), float(p2.x))
                    y0, y1 = min(float(p1.y), float(p2.y)), max(float(p1.y), float(p2.y))
                    dx = x1 - x0
                    dy = y1 - y0
                    if dy <= 2.0 and dx >= 40.0:
                        y_mid = (y0 + y1) * 0.5
                        h_ys.add(round(y_mid / 4.0))
                        raw_h_rules.append((y_mid, x0, x1))
                    elif dx <= 2.0 and dy >= 18.0:
                        v_xs.add(round(((x0 + x1) * 0.5) / 4.0))
                elif op == "re":
                    r = item[1]
                    rw = float(r.width)
                    rh = float(r.height)
                    if rw >= 40.0 and 0.0 <= rh <= 3.5:
                        y_mid = (float(r.y0) + float(r.y1)) * 0.5
                        h_ys.add(round(y_mid / 4.0))
                        raw_h_rules.append((y_mid, float(r.x0), float(r.x1)))
                    elif has_stroke and 25.0 <= rw <= pw * 0.85 and 10.0 <= rh <= 180.0:
                        rects.append((round(float(r.x0) / 4.0), round(float(r.y0) / 4.0)))

        has_grid = len(h_ys) >= 3 and len(v_xs) >= 2
        if not has_grid and len(rects) >= 4:
            by_y: dict[int, int] = {}
            by_x: dict[int, int] = {}
            for x, y in rects:
                by_y[y] = by_y.get(y, 0) + 1
                by_x[x] = by_x.get(x, 0) + 1
            if (
                sum(1 for c in by_y.values() if c >= 2) >= 2
                and sum(1 for c in by_x.values() if c >= 2) >= 2
            ):
                has_grid = True

        merged_rules: list[tuple[float, float, float]] = []
        for y_mid, x0, x1 in sorted(raw_h_rules, key=lambda r: (r[0], r[1])):
            if (
                merged_rules
                and abs(y_mid - merged_rules[-1][0]) <= 2.5
                and x0 <= merged_rules[-1][2] + 12.0
            ):
                py, px0, px1 = merged_rules[-1]
                merged_rules[-1] = ((py + y_mid) * 0.5, min(px0, x0), max(px1, x1))
            else:
                merged_rules.append((y_mid, x0, x1))

        clusters: list[list[tuple[float, float, float]]] = []
        for rule in merged_rules:
            ry, rx0, rx1 = rule
            rw = max(1.0, rx1 - rx0)
            placed = False
            for cluster in clusters:
                cy, cx0, cx1 = cluster[-1]
                cw = max(1.0, cx1 - cx0)
                x_overlap = min(rx1, cx1) - max(rx0, cx0)
                if 6.0 <= (ry - cy) <= 360.0 and x_overlap >= 0.5 * min(rw, cw):
                    cluster.append(rule)
                    placed = True
                    break
                if abs(ry - cy) < 6.0 and x_overlap >= 0.5 * min(rw, cw):
                    placed = True
                    break
            if not placed:
                clusters.append([rule])

        booktabs_rects: list[tuple[float, float, float, float]] = []
        for cluster in clusters:
            if len(cluster) >= 3:
                y_top = cluster[0][0]
                y_bot = cluster[-1][0]
                x_min = min(r[1] for r in cluster)
                x_max = max(r[2] for r in cluster)
                if (y_bot - y_top) >= 16.0 and (x_max - x_min) >= 50.0:
                    booktabs_rects.append(
                        (
                            max(0.0, x_min - 6.0),
                            max(0.0, y_top - 4.0),
                            min(pw, x_max + 6.0),
                            min(ph, y_bot + 4.0),
                        )
                    )

        return has_grid, booktabs_rects
    except Exception:  # noqa: BLE001
        return True, []


def _page_may_have_table(page: Any) -> bool:
    has_grid, booktabs_rects = _inspect_pdf_table_candidates(page)
    return has_grid or bool(booktabs_rects)


def _unroll_multiline_table_rows(rows: list[list[str]]) -> list[list[str]]:
    """Split synchronized multi-line booktabs body bands (between \\midrule and \\bottomrule) into rows."""
    out: list[list[str]] = []
    for row in rows:
        split_cells = [[ln.strip() for ln in cell.splitlines() if ln.strip()] for cell in row]
        non_empty_counts = [len(parts) for parts in split_cells if parts]
        if (
            len(non_empty_counts) >= 2
            and min(non_empty_counts) >= 2
            and len(set(non_empty_counts)) == 1
        ):
            line_count = non_empty_counts[0]
            for line_idx in range(line_count):
                out.append(
                    [parts[line_idx] if line_idx < len(parts) else "" for parts in split_cells]
                )
        else:
            out.append([" ".join(parts) for parts in split_cells])
    return out


def _is_valid_academic_table(rows: list[list[str]]) -> bool:
    if len(rows) < 2:
        return False
    col_count = max((len(r) for r in rows), default=0)
    if col_count < 2:
        return False

    non_empty_lengths: list[int] = []
    multi_col_rows = 0
    total_slots = len(rows) * col_count
    for row in rows:
        populated = [c for c in row if c]
        if len(populated) >= 2:
            multi_col_rows += 1
        for cell in populated:
            if len(cell) > 220:
                return False
            non_empty_lengths.append(len(cell))

    if multi_col_rows < 2 or not non_empty_lengths:
        return False
    if len(non_empty_lengths) / max(1, total_slots) < 0.45:
        return False
    avg_len = sum(non_empty_lengths) / len(non_empty_lengths)
    return avg_len <= 80.0


def _bboxes_overlap_substantially(
    a: list[float] | tuple[float, float, float, float],
    b: list[float] | tuple[float, float, float, float],
) -> bool:
    ix0 = max(float(a[0]), float(b[0]))
    iy0 = max(float(a[1]), float(b[1]))
    ix1 = min(float(a[2]), float(b[2]))
    iy1 = min(float(a[3]), float(b[3]))
    if ix1 <= ix0 or iy1 <= iy0:
        return False
    inter = (ix1 - ix0) * (iy1 - iy0)
    area_a = max(1.0, (float(a[2]) - float(a[0])) * (float(a[3]) - float(a[1])))
    area_b = max(1.0, (float(b[2]) - float(b[0])) * (float(b[3]) - float(b[1])))
    return inter / min(area_a, area_b) >= 0.45


def _cell_symbols(value: str) -> Counter[str]:
    # Formula layout may reorder the text runs and add TeX decoration.
    # A clipped bounding box can also contain the next cell's first digit.
    text = unicodedata.normalize("NFKC", value.replace(r"\overline", ""))
    return Counter(c for c in text if c.isalnum() and c not in "Τഥ")


def _restore_table_labels(page: Any, table: Any, rows: list[list[str]], blocks: list[dict[str, Any]]) -> None:
    """Restore precisely the same label in the table as in the native page text."""
    layout = math_layout(blocks, page)
    labels: dict[str, list[tuple[float, float, str]]] = {}
    for block in blocks:
        for line in block.get("lines", []):
            for span in line.get("spans", []):
                label = layout.get(id(span), "")
                if not ("_{" in label or r"\overline{" in label):
                    continue
                bare = label.removeprefix(r"\overline{").removesuffix("}") if label.startswith(r"\overline{") else label
                if not re.fullmatch(r"\d{0,2}[a-zA-Z]{1,5}(?:_\{[a-zA-Z0-9]{1,4}\})?", bare):
                    continue
                key = re.sub(r"[_{}]", "", bare)
                x, y = span["origin"]
                labels.setdefault(key, []).append((x, y, label))
    if not labels:
        return
    for row, band in zip(rows, table.rows):
        for j, (text, cell) in enumerate(zip(row, band.cells)):
            if cell is None:
                continue
            x0, y0, x1, y1 = cell
            candidates = [
                label for x, y, label in labels.get("".join(text.split()), [])
                if x0 <= x < x1 and y0 <= y < y1
            ]
            if len(candidates) == 1:
                row[j] = candidates[0]


def _native_table_rows(page: Any, table: Any) -> list[list[str]]:
    """Recover broken Cambria Math accents and slashes using the page renderer."""
    import pymupdf

    rows = [[str(cell or "").strip() for cell in (row or [])] for row in (table.extract() or [])]
    try:
        restore_overprinted_bits(page, table, rows)
    except Exception as exc:  # noqa: BLE001
        logger.debug("Keeping original table bits without paint evidence: %s", exc)
    budget = 64
    unresolved = False
    math_table = any("ഥ" in c or "Τ" in c for r in rows for c in r)
    geometry = None
    for i, row in enumerate(rows):
        for j, original in enumerate(row):
            if not budget or not math_table:
                break
            accent = "ഥ" in original or "Τ" in original
            if not accent and not any("\U0001d400" <= c <= "\U0001d7ff" for c in original):
                continue
            budget -= 1
            try:
                if geometry is None:
                    geometry = getattr(table, "rows", None) or []
                rect = geometry[i].cells[j] if i < len(geometry) else None
                if not rect:
                    continue
                raw = page.get_text("dict", flags=_pdf_dict_flags(pymupdf), clip=rect)
                if not any(
                    span.get("font") == "CambriaMath"
                    and (not accent or "ഥ" in span.get("text", "") or "Τ" in span.get("text", ""))
                    for block in raw.get("blocks", ())
                    for line in block.get("lines", ())
                    for span in line.get("spans", ())
                ):
                    continue
                if original == "ഥ":
                    # A detached overbar in its own row is a drawing fragment.
                    return []
                _, repaired = _extract_pdf_page_markdown_from_dict(raw, page)
                if not repaired or "ഥ" in repaired or "Τ" in repaired:
                    continue
                if "ഥ" in original and r"\overline{" not in repaired:
                    continue
                if "Τ" in original and "/" not in repaired:
                    continue
                if not accent and not any(s in repaired for s in (r"\overline{", "^{", "_{")):
                    continue
                if _cell_symbols(original) != _cell_symbols(repaired):
                    unresolved |= accent
                    continue
                # Preserve synchronized row bands in booktabs tables.
                lines = original.splitlines()
                bands = repaired.split("\n\n")
                if len(lines) == 1:
                    row[j] = " ".join(repaired.split())
                elif len(bands) == len(lines):
                    row[j] = "\n".join(" ".join(part.split()) for part in bands)
                elif accent:
                    row[j] = repaired
            except Exception as exc:  # noqa: BLE001
                logger.debug("Using original table cell (%d, %d): %s", i, j, exc)
    if unresolved and len(rows) >= 2 and not _is_valid_academic_table(rows):
        # A sparse overlay on prose or a drawing can straddle glyphs in
        # other cells. Its text remains available in the page extraction.
        return []
    rows = [r for r in rows if r]
    blocks: list[dict[str, Any]] = []
    have_labels = hasattr(table, "rows") and any(
        re.fullmatch(r"(?:\d{1,2}\s*[A-Za-z]{1,5}(?:\s*\d{1,3})?|[A-Za-z]{1,5}\s+[A-Za-z0-9]{1,4})", c)
        for row in rows for c in row
    )
    if have_labels or any(re.search("[\ue000-\uf8ffሻ]", cell) for row in rows for cell in row):
        try:
            data = page.get_text("dict", flags=_pdf_dict_flags(pymupdf))
            blocks = data.get("blocks", [])
            if have_labels:
                _restore_table_labels(page, table, rows, blocks)
        except (RuntimeError, ValueError, TypeError, AttributeError, OSError, LookupError, ArithmeticError) as exc:
            logger.debug("Table font data unavailable: %s", exc)
    return normalize_table_symbols(rows, blocks)


def _restore_gray_axes(page: Any, table: Any, rows: list[list[str]]) -> list[list[str]]:
    """Use the actual external labels of a bit grid, including rotated Gray codes."""
    if len(rows) not in (2, 4) or len(rows[0]) != 4:
        return rows
    if not all(len(r) == 4 and all(v in ("0", "1", "x", "X", "×") for v in r) for r in rows):
        return rows
    import pymupdf

    x, y, end, bottom = table.bbox
    width = (end - x) / 4
    height = (bottom - y) / len(rows)
    if min(width, height) < 4:
        return rows
    around = pymupdf.Rect(x - 1.2 * width, y - height, end, bottom)
    words = page.get_text("words", clip=around)

    def labels(n: int, horizontal: bool) -> list[str]:
        result = []
        bits = 2 if n == 4 else 1
        for i in range(n):
            cx = x + width * (i + 0.5 if horizontal else -0.55)
            cy = y + height * (-0.42 if horizontal else i + 0.5)
            found = {
                text for a, b, c, d, text, *_ in words
                if abs((a + c) / 2 - cx) <= 0.34 * width
                and abs((b + d) / 2 - cy) <= 0.34 * height
                and len(text) == bits and not text.strip("01")
            }
            if len(found) != 1:
                return []
            result.append(found.pop())
        if len(set(result)) != n or any(
            (int(a, 2) ^ int(b, 2)).bit_count() != 1 for a, b in itertools.pairwise(result)
        ):
            return []
        return result

    columns = labels(4, True)
    side = labels(len(rows), False)
    if not columns or not side:
        return rows
    caption = ""
    clip = pymupdf.Rect(x, bottom, end, bottom + height)
    data = page.get_text("dict", flags=_pdf_dict_flags(pymupdf), clip=clip)
    _, text = _extract_pdf_page_markdown_from_dict(data, page)
    names = set(text.split())
    if len(names) == 1 and re.fullmatch(r"[A-Z]_\{\d+\}\^\{[a-z](?:[+\-−]\d+)?\}", text.split()[0]):
        caption = text.split()[0]
    return [[caption, *columns], *[[label, *row] for label, row in zip(side, rows, strict=True)]]


def _complete_binary_table(
    page: Any, clip: Any, table: Any, rows: list[list[str]]
) -> tuple[Any, list[list[str]]]:
    """Recover ruled rows cut off by the extent of text-based column guides."""
    import pymupdf

    if not 3 <= len(rows) <= 256 or not 3 <= len(rows[0]) <= 32:
        return table, rows
    if not all(v in {"0", "1", "X", "x"} for row in rows for v in row):
        return table, rows
    cells = table.rows[0].cells
    if len(cells) != len(rows[0]) or not all(cells):
        return table, rows

    # Text guides sit on the left edge of each bit, with the final guide at
    # the last bit's right edge. A wider label can cross these boundaries.
    half = (cells[-1][2] - cells[-1][0]) / 2
    centers = [cell[0] + half for cell in cells]
    if half <= 0 or any(b - a <= 2 * half for a, b in itertools.pairwise(centers)):
        return table, rows
    _, top, _, bottom = table.bbox
    step = (bottom - top) / len(rows)
    bounds = pymupdf.Rect(
        clip.x0, max(clip.y0, top - 2.2 * step),
        clip.x1, min(clip.y1, bottom + 1.2 * step),
    )
    # Stay inside the horizontal rules; the candidate clip includes padding.
    guides = [bounds.x0 + 6]
    guides.extend((a + b) / 2 for a, b in itertools.pairwise(centers))
    guides.append(bounds.x1 - 6)
    finder = page.find_tables(
        clip=bounds, horizontal_strategy="lines", vertical_strategy="explicit",
        vertical_lines=guides,
    )
    for candidate in finder.tables:
        if candidate.col_count != len(cells) or not 1 <= candidate.row_count - len(rows) <= 3:
            continue
        recovered = _native_table_rows(page, candidate)
        if len(recovered) != candidate.row_count:
            continue
        labels, body = recovered[0], recovered[1:]
        if not all(re.fullmatch(r"[A-Za-z]{1,12}(?:_\{[A-Za-z0-9]+\})?", v) for v in labels):
            continue
        if not all(v in {"0", "1", "X", "x"} for row in body for v in row):
            continue
        # Require every original cell in order. At most one new data row
        # may appear at either end. Never infer values from a pattern.
        if any(
            body[start:start + len(rows)] == rows
            and len(body) - start - len(rows) in (0, 1)
            for start in (0, 1)
        ):
            return candidate, recovered
    return table, rows


def _extract_pdf_page_tables(
    page: Any, page_num: int, recovered: list[ClockTable] | None = None
) -> list[dict[str, Any]]:
    import pymupdf

    blocks = [
        _make_block(
            "table", page_num, text=_rows_to_markdown_table(t.rows),
            bbox=list(t.bbox), source="native",
        )
        for t in recovered or ()
    ]
    seen_bboxes = [list(t.bbox) for t in recovered or ()]
    has_grid, booktabs_rects = _inspect_pdf_table_candidates(page)
    if not has_grid and not booktabs_rects:
        return blocks

    if has_grid:
        try:
            finder = page.find_tables(strategy="lines_strict")
            tables = getattr(finder, "tables", None) or []
            for tbl in tables:
                if any(_bboxes_overlap_substantially(tbl.bbox, t.bbox) for t in recovered or ()):
                    continue
                clean_rows = _native_table_rows(page, tbl)
                clean_rows = [r for r in clean_rows if any(r)]
                try:
                    clean_rows = _restore_gray_axes(page, tbl, clean_rows)
                except Exception as exc:  # noqa: BLE001
                    logger.debug("Keeping original grid on page %d: %s", page_num, exc)
                md_tbl = _rows_to_markdown_table(clean_rows)
                if md_tbl and len(clean_rows) >= 2:
                    bbox = (
                        [float(x) for x in tbl.bbox]
                        if getattr(tbl, "bbox", None)
                        else None
                    )
                    blocks.append(
                        _make_block("table", page_num, text=md_tbl, bbox=bbox, source="native")
                    )
                    if bbox is not None:
                        seen_bboxes.append(bbox)
        except Exception as exc:  # noqa: BLE001
            logger.debug("PDF grid table extraction skipped on page %d: %s", page_num, exc)

    for rect_tuple in booktabs_rects:
        if any(_bboxes_overlap_substantially(rect_tuple, sb) for sb in seen_bboxes):
            continue
        try:
            clip_rect = pymupdf.Rect(*rect_tuple)
            finder = page.find_tables(
                clip=clip_rect,
                horizontal_strategy="lines",
                vertical_strategy="text",
            )
            tables = getattr(finder, "tables", None) or []
            if not tables:
                finder = page.find_tables(
                    clip=clip_rect,
                    horizontal_strategy="text",
                    vertical_strategy="text",
                )
                tables = getattr(finder, "tables", None) or []

            for tbl in tables:
                clean_rows = _native_table_rows(page, tbl)
                try:
                    tbl, clean_rows = _complete_binary_table(page, clip_rect, tbl, clean_rows)
                except Exception as exc:  # noqa: BLE001
                    logger.debug("Keeping original PDF table on page %d: %s", page_num, exc)
                unrolled = _unroll_multiline_table_rows(clean_rows)
                unrolled = [r for r in unrolled if any(r)]
                if not _is_valid_academic_table(unrolled):
                    continue
                md_tbl = _rows_to_markdown_table(unrolled)
                if not md_tbl:
                    continue
                bbox = (
                    [float(x) for x in tbl.bbox]
                    if getattr(tbl, "bbox", None)
                    else list(rect_tuple)
                )
                if any(_bboxes_overlap_substantially(bbox, sb) for sb in seen_bboxes):
                    continue
                blocks.append(
                    _make_block("table", page_num, text=md_tbl, bbox=bbox, source="native")
                )
                seen_bboxes.append(bbox)
        except Exception as exc:  # noqa: BLE001
            logger.debug("PDF booktabs table extraction skipped on page %d: %s", page_num, exc)

    return blocks


_HEADING_NOISE_RE = re.compile(
    r"^(?:[\d\s./\-–—•·*]+|\(\d+\)\s*.*|（\d+）\s*.*|(?:定理|推论|证明|例|解|注|思考|回顾)\s*[:：].{20,})$"
)
_MEANINGFUL_CHAR_RE = re.compile(r"[A-Za-z0-9\u4e00-\u9fff]")
_MATH_ITALIC_RE = re.compile(r"[\U0001D400-\U0001D7FF]")


def _is_valid_heading_candidate(text: str) -> bool:
    cleaned = re.sub(r"\s+", " ", text).strip()
    if len(cleaned) < 2 or len(cleaned) > 60:
        return False
    if len(_MEANINGFUL_CHAR_RE.findall(cleaned)) < 2:
        return False
    if _MATH_ITALIC_RE.search(cleaned):
        return False
    if cleaned.startswith(("•", "·", "-", "—", "*", "设 ", "若 ", "由 ", "则 ", "因为", "所以", "即 ")):
        return False
    return not _HEADING_NOISE_RE.match(cleaned)


def _infer_pdf_heading_on_page(
    page: Any,
    default_title: str,
    ocr_text: str | None = None,
    *,
    text_dict: dict[str, Any] | None = None,
) -> str:
    try:
        page_h = max(1.0, float(page.rect.height))
        if text_dict is None:
            import pymupdf

            text_dict = page.get_text("dict", flags=_pdf_dict_flags(pymupdf))
        raw_lines: list[tuple[float, float, float, str]] = []
        sizes: list[float] = []
        for block in text_dict.get("blocks", []):
            if block.get("type") != 0:
                continue
            for line in block.get("lines", []):
                bbox = line.get("bbox") or (0.0, 0.0, 0.0, 0.0)
                y_mid = (float(bbox[1]) + float(bbox[3])) * 0.5
                x0 = float(bbox[0])
                line_parts: list[str] = []
                line_sizes: list[float] = []
                for span in line.get("spans", []):
                    t = str(span.get("text", "")).strip()
                    if t:
                        sz = float(span.get("size", 0.0))
                        line_parts.append(t)
                        line_sizes.append(sz)
                        sizes.append(sz)
                if line_parts and line_sizes:
                    raw_lines.append((y_mid, x0, max(line_sizes), " ".join(line_parts)))

        if raw_lines and sizes:
            raw_lines.sort(key=lambda item: (item[0], item[1]))
            rows: list[list[tuple[float, float, float, str]]] = []
            for item in raw_lines:
                y_mid, x0, sz, txt = item
                if rows:
                    prev_y = rows[-1][0][0]
                    prev_sz = max(r[2] for r in rows[-1])
                    if abs(y_mid - prev_y) <= max(sz, prev_sz) * 0.45:
                        rows[-1].append(item)
                        continue
                rows.append([item])

            merged_rows: list[tuple[float, float, str]] = []
            for row in rows:
                row.sort(key=lambda r: r[1])
                y_rel = row[0][0] / page_h
                max_sz = max(r[2] for r in row)
                text = re.sub(r"\s+", " ", " ".join(r[3] for r in row)).strip()
                merged_rows.append((y_rel, max_sz, text))

            sorted_sizes = sorted(sizes)
            median_size = sorted_sizes[len(sorted_sizes) // 2]

            top_large = [
                (idx, y_rel, sz, txt)
                for idx, (y_rel, sz, txt) in enumerate(merged_rows)
                if y_rel <= 0.55 and sz >= median_size * 1.18 and _is_valid_heading_candidate(txt)
            ]
            if top_large:
                first_idx, _, first_sz, first_txt = top_large[0]
                parts = [first_txt]
                for nxt_idx in range(first_idx + 1, min(len(merged_rows), first_idx + 4)):
                    ny_rel, nsz, ntxt = merged_rows[nxt_idx]
                    if (
                        ny_rel <= 0.55
                        and abs(nsz - first_sz) <= 1.5
                        and _is_valid_heading_candidate(ntxt)
                        and len(" ".join(parts) + " " + ntxt) <= 64
                    ):
                        parts.append(ntxt)
                    else:
                        break
                return " ".join(parts)

            for y_rel, _, txt in merged_rows:
                if y_rel > 0.32:
                    break
                if _is_valid_heading_candidate(txt) and len(txt) <= 45 and not txt.endswith(("。", ".", ",", "，")):
                    return txt

            for _, sz, txt in merged_rows:
                if sz >= median_size * 1.18 and _is_valid_heading_candidate(txt):
                    return txt
    except Exception:  # noqa: BLE001
        logger.debug("Native heading unavailable, checking other page text")

    if ocr_text:
        for raw_ln in ocr_text.splitlines():
            ln = re.sub(r"\s+", " ", raw_ln).strip()
            if _is_valid_heading_candidate(ln) and len(ln) <= 45:
                return ln

    return default_title


def _is_decorative_pdf_image(img_bytes: bytes, width: int, height: int) -> bool:
    """Skip tiny icons and low-variance solid-color decorative shapes in slide PDFs using PyMuPDF Pixmap."""
    if width < 100 or height < 100:
        return True
    if len(img_bytes) < 2048:
        try:
            import numpy as np
            import pymupdf

            pix = pymupdf.Pixmap(img_bytes)
            base_pix = pymupdf.Pixmap(pix, 0) if pix.alpha else pix
            gray_pix = (
                base_pix
                if base_pix.n == 1
                else pymupdf.Pixmap(pymupdf.csGRAY, base_pix)
            )
            arr = np.frombuffer(gray_pix.samples, dtype=np.uint8)
            if arr.size == 0 or float(np.std(arr)) < 10.0:
                return True
        except Exception:  # noqa: BLE001
            return True
    return False


def _has_safe_raster_magic(data: bytes) -> bool:
    if len(data) < 6:
        return False
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return True
    if data.startswith(b"\xff\xd8\xff"):
        return True
    if data.startswith((b"GIF87a", b"GIF89a")):
        return True
    if len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return True
    return data.startswith(b"BM")


def _pixmap_to_rgb_no_alpha(pymupdf_mod: Any, pix: Any) -> Any:
    if pix.n - pix.alpha != 3:
        pix = pymupdf_mod.Pixmap(pymupdf_mod.csRGB, pix)
    if not pix.alpha:
        return pix
    # PyMuPDF stores premultiplied colors. Dropping the alpha byte turns
    # the transparent background of a wiring diagram black.
    import numpy as np

    rgba = np.frombuffer(pix.samples_mv, dtype=np.uint8).reshape(-1, 4)
    rgb = rgba[:, :3] + (255 - rgba[:, 3:])
    return pymupdf_mod.Pixmap(pymupdf_mod.csRGB, pix.width, pix.height, rgb.tobytes(), False)


def _pdf_figure(doc: Any, raw: dict[str, Any], *, preview: bool = False) -> tuple[bytes, str]:
    """Reassemble a PDF image and its soft mask before preview filtering."""
    data, ext = raw["image"], str(raw["ext"]).lower()
    mask = raw.get("smask")
    if not mask:
        return data, ext
    import pymupdf

    # Some slide generators use a 2x2 color swatch with a 180 MP soft mask.
    # Check the *separate* plane before decoding it, not just the tiny swatch.
    mw, mh = (int(doc.xref_get_key(mask, key)[1]) for key in ("Width", "Height"))
    w, h = raw["width"], raw["height"]
    if min(mw, mh, w, h) < 1 or max(mw, mh, w, h) > 32768 or max(mw * mh, w * h) > 16_000_000:
        raise ValueError("Oversized PDF mask")
    color = pymupdf.Pixmap(data)
    if color.alpha:
        color = pymupdf.Pixmap(color, 0)
    if color.n not in (1, 3):
        color = pymupdf.Pixmap(pymupdf.csRGB, color)
    alpha = pymupdf.Pixmap(doc, mask)
    if alpha.n != 1 or alpha.alpha:
        raise ValueError("Invalid PDF mask")
    if (w, h) != (mw, mh):
        if mw * mh > w * h:
            color = pymupdf.Pixmap(color, mw, mh)
        else:
            alpha = pymupdf.Pixmap(alpha, w, h)
    merged = pymupdf.Pixmap(color, alpha)
    if preview:
        merged = _pixmap_to_rgb_no_alpha(pymupdf, merged)
    return merged.tobytes("png"), "png"


def _sanitize_extracted_image(
    img_bytes: bytes,
    raw_ext: str | None,
    max_dim: int = 1280,
) -> tuple[bytes, str] | None:
    """Enforce strict safe image extension whitelist and transcode/reject non-whitelisted formats via PyMuPDF."""
    if not img_bytes or len(img_bytes) > 32 * 1024 * 1024:
        return None
    head = img_bytes[:64].lstrip().lower()
    if head.startswith(_UNSAFE_PAYLOAD_PREFIXES):
        return None

    clean_ext = re.sub(r"[^a-z0-9]", "", (raw_ext or "").strip().lstrip(".").lower())
    if clean_ext in SAFE_IMAGE_EXTENSIONS and _has_safe_raster_magic(img_bytes):
        out_bytes, out_ext = _maybe_downscale_image_bytes(img_bytes, clean_ext, max_dim=max_dim)
        if out_ext in SAFE_IMAGE_EXTENSIONS:
            return out_bytes, out_ext

    try:
        import pymupdf

        pix = pymupdf.Pixmap(img_bytes)
        if pix.width <= 0 or pix.height <= 0 or (pix.width * pix.height) > 36_000_000:
            return None
        base_channels = pix.n - pix.alpha
        if base_channels not in (1, 3):
            pix = pymupdf.Pixmap(pymupdf.csRGB, pix)
        if max(pix.width, pix.height) > max_dim:
            scale = max_dim / float(max(pix.width, pix.height))
            nw = max(1, min(max_dim, round(pix.width * scale)))
            nh = max(1, min(max_dim, round(pix.height * scale)))
            no_alpha = _pixmap_to_rgb_no_alpha(pymupdf, pix)
            pix = pymupdf.Pixmap(no_alpha, nw, nh)
        return pix.tobytes("png"), "png"
    except Exception:  # noqa: BLE001
        return None


def _maybe_downscale_image_bytes(
    img_bytes: bytes, ext: str, max_dim: int = 1280
) -> tuple[bytes, str]:
    """Resize large extracted PDF figure images using native PyMuPDF Pixmap scaling."""
    if len(img_bytes) < 120_000:
        return img_bytes, ext
    try:
        import pymupdf

        pix = pymupdf.Pixmap(img_bytes)
        if pix.width <= 0 or pix.height <= 0:
            return img_bytes, ext
        if max(pix.width, pix.height) <= max_dim and len(img_bytes) < 250_000:
            return img_bytes, ext

        rgb_pix = _pixmap_to_rgb_no_alpha(pymupdf, pix)
        if max(rgb_pix.width, rgb_pix.height) > max_dim:
            scale = max_dim / float(max(rgb_pix.width, rgb_pix.height))
            nw = max(1, min(max_dim, round(rgb_pix.width * scale)))
            nh = max(1, min(max_dim, round(rgb_pix.height * scale)))
            rgb_pix = pymupdf.Pixmap(rgb_pix, nw, nh)

        resized = rgb_pix.tobytes("jpeg", jpg_quality=84)
        if len(resized) < len(img_bytes) or max(pix.width, pix.height) > max_dim:
            return resized, "jpg"
    except Exception:  # noqa: BLE001
        logger.debug("Preview resizing unavailable, retaining original bitmap")
    return img_bytes, ext


def _build_pdf_sections_from_toc(
    toc: list[list[Any]],
    page_blocks: dict[int, list[dict[str, Any]]],
    page_count: int,
    doc_title: str,
) -> list[dict[str, Any]]:
    normalized: list[tuple[int, str, int]] = []
    for entry in toc:
        if len(entry) < 3:
            continue
        lvl = max(1, int(entry[0]))
        title = str(entry[1]).strip() or "Untitled"
        pg = max(1, min(page_count, int(entry[2])))
        normalized.append((lvl, title, pg))

    if not normalized:
        return []

    flat_items: list[tuple[int, str, int, int, list[dict[str, Any]]]] = []
    first_page = normalized[0][2]
    if first_page > 1:
        pre_blocks: list[dict[str, Any]] = []
        for p in range(1, first_page):
            pre_blocks.extend(page_blocks.get(p, []))
        flat_items.append((1, doc_title, 1, first_page - 1, pre_blocks))

    for idx, (lvl, title, start_pg) in enumerate(normalized):
        if idx + 1 < len(normalized):
            next_pg = normalized[idx + 1][2]
            end_pg = max(start_pg, next_pg - 1 if next_pg > start_pg else start_pg)
        else:
            end_pg = page_count

        next_start = normalized[idx + 1][2] if idx + 1 < len(normalized) else page_count + 1
        blks: list[dict[str, Any]] = []
        if start_pg < next_start:
            for p in range(start_pg, next_start):
                blks.extend(page_blocks.get(p, []))
        flat_items.append((lvl, title, start_pg, end_pg, blks))

    return _build_nested_sections(flat_items, doc_title)


def _render_ocr_staging_pixmap(pymupdf_mod: Any, page: Any) -> Any:
    max_pt_dim = max(float(page.rect.width), float(page.rect.height))
    if max_pt_dim > 0:
        scale = min(150.0 / 72.0, float(MAX_STAGED_OCR_DIM) / max_pt_dim)
        pix = page.get_pixmap(
            matrix=pymupdf_mod.Matrix(scale, scale),
            colorspace=pymupdf_mod.csRGB,
            alpha=False,
        )
        if pix.width > MAX_STAGED_OCR_DIM or pix.height > MAX_STAGED_OCR_DIM:
            scale *= (
                min(
                    float(MAX_STAGED_OCR_DIM) / pix.width,
                    float(MAX_STAGED_OCR_DIM) / pix.height,
                )
                * 0.999
            )
            pix = page.get_pixmap(
                matrix=pymupdf_mod.Matrix(scale, scale),
                colorspace=pymupdf_mod.csRGB,
                alpha=False,
            )
        return pix
    return page.get_pixmap(dpi=150, colorspace=pymupdf_mod.csRGB, alpha=False)


def _review_detail_tiles(page: Any, budget: int) -> list[bytes]:
    """Re-render the visible page, including masks and annotations, at higher resolution."""
    import pymupdf

    rect = page.rect
    if rect.is_empty or rect.is_infinite:
        raise ValueError
    # 56.25% per axis leaves 12.5% in common across each seam. A terminal,
    # fraction or label near the middle is usually intact in at least one view.
    width, height = rect.width * 9 / 16, rect.height * 9 / 16
    for limit in (MAX_STAGED_OCR_DIM, 1400, 1100):
        scale = min(5.0, (limit - 2) / max(width, height))
        tiles: list[bytes] = []
        remaining = budget
        for i in range(4):
            x = rect.x1 - width if i % 2 else rect.x0
            y = rect.y1 - height if i >= 2 else rect.y0
            pix = page.get_pixmap(
                matrix=pymupdf.Matrix(scale, scale),
                clip=pymupdf.Rect(x, y, x + width, y + height),
                colorspace=pymupdf.csRGB,
                alpha=False,
            )
            if not 0 < min(pix.width, pix.height) <= max(pix.width, pix.height) <= limit:
                raise ValueError
            image = pix.tobytes("png")
            remaining -= len(image)
            if remaining < 0:
                break
            tiles.append(image)
        if len(tiles) == 4:
            return tiles
    raise ValueError


def handle_review_page(params: dict[str, Any]) -> dict[str, Any]:
    """Render one confirmed page. Only the detail renderer also returns its four regions."""
    import base64

    import pymupdf

    try:
        if params.get("renderer") not in ("pdf-page-v1", "pdf-detail-v1"):
            raise ValueError
        path = Path(params["path"])
        page, pages = params["page"], params["pages"]
        if type(page) is not int or type(pages) is not int or not 1 <= page <= pages:
            raise ValueError
        if not path.is_absolute() or path.suffix.lower() != ".pdf" or path.is_symlink():
            raise ValueError
        # Validate and parse the very same buffer, even if the file changes on disk.
        limit = 512 * 1024 * 1024
        size = path.stat().st_size
        if not path.is_file() or not 0 < size <= limit:
            raise ValueError
        # Do not allocate a 512 MiB buffer for each slide. Reading one extra
        # byte still rejects a file that grew between the stat and the read.
        with path.open("rb") as f:
            data = f.read(size + 1)
        digest = hashlib.sha256(data).hexdigest()
        if len(data) != size or digest != params["sha256"]:
            raise ValueError
        with pymupdf.open(stream=data, filetype="pdf") as doc:
            if doc.needs_pass or doc.page_count != pages:
                raise ValueError
            physical = doc[page - 1]
            pix = _render_ocr_staging_pixmap(pymupdf, physical)
            if not 0 < min(pix.width, pix.height) <= max(pix.width, pix.height) <= MAX_STAGED_OCR_DIM:
                raise ValueError
            image = pix.tobytes("png")
            result = {"page": page, "sha256": digest, "png": base64.b64encode(image).decode("ascii")}
            if params["renderer"] == "pdf-detail-v1":
                # Keep the combined base64 payload within the desktop's 16 MiB limit.
                tiles = _review_detail_tiles(physical, 12 * 1024 * 1024 - 16 - len(image))
                result["tiles"] = [base64.b64encode(tile).decode("ascii") for tile in tiles]
            return result
    except Exception as exc:
        retryable = isinstance(exc, (OSError, RuntimeError, MemoryError)) and not isinstance(
            exc, (FileNotFoundError, PermissionError, pymupdf.FileDataError)
        )
        code = "sidecar_unavailable" if retryable else "parse_failed"
        raise RpcException(
            -32002, "Cannot render the selected PDF page", {"error_code": code}
        ) from exc


def _bitmap_ext(data: bytes) -> str | None:
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return "png"
    if data.startswith(b"\xff\xd8\xff"):
        return "jpg"
    if data.startswith((b"GIF87a", b"GIF89a")):
        return "gif"
    if data[:4] == b"RIFF" and data[8:12] == b"WEBP":
        return "webp"
    if data.startswith(b"BM"):
        return "bmp"
    return None


def _running_band(rect: Any, bbox: Any) -> bool:
    """A narrow banner or rule along a page edge, outside the slide body."""
    if not bbox or rect.width <= 0 or rect.height <= 0:
        return False
    x0, y0, x1, y1 = bbox
    return (
        (y1 <= 0.08 * rect.height or y0 >= 0.92 * rect.height)
        and y1 - y0 <= 0.07 * rect.height
        and (x1 - x0 >= 0.55 * rect.width or y1 - y0 <= 0.005 * rect.height)
    )


def _has_body_drawing(page: Any) -> bool:
    rect = page.rect
    for op in page.get_cdrawings():
        bbox = op.get("rect")
        if _running_band(rect, bbox):
            continue
        items = op.get("items", [])
        if bbox and len(items) == 1 and items[0][0] == "re":
            # Single slide background or outer frame. Keep all component
            # shapes, lines and bars inside the body, including logic negation.
            x0, y0, x1, y1 = bbox
            if x1 - x0 > 0.85 * rect.width and y1 - y0 > 0.60 * rect.height:
                continue
        return True
    return False


def _inline_pdf_blocks(page: Any, occurrences: list[dict[str, Any]]) -> dict[int, dict[str, Any]]:
    """Extract a bounded image dictionary only for pages that need it."""
    if not any(not i.get("xref") and not _running_band(page.rect, i.get("bbox")) for i in occurrences):
        return {}
    import pymupdf

    try:
        # A dict includes all images on the page, not just the inline one.
        # An unrelated soft mask may be far larger than its color swatch.
        budget = 16_000_000
        for info in occurrences:
            w, h = info["width"], info["height"]
            if min(w, h) < 1 or max(w, h) > 32768:
                return {}
            budget -= w * h
        for info in page.get_images():
            mask = info[1]
            if mask:
                w, h = (int(page.parent.xref_get_key(mask, key)[1]) for key in ("Width", "Height"))
                if min(w, h) < 1 or max(w, h) > 32768:
                    return {}
                budget -= w * h
        if budget < 0:
            return {}
        blocks = page.get_text("dict", flags=pymupdf.TEXT_PRESERVE_IMAGES)["blocks"]
        return {b["number"]: b for b in blocks if b["type"] == 1}
    except Exception:  # noqa: BLE001
        return {}


def _inline_gradient(pix: Any) -> bool:
    """Only classify smooth horizontal fills with pixel-identical columns."""
    if not (12 <= pix.height <= 96 and pix.width >= 6 * pix.height):
        return False
    import numpy as np

    rows = np.frombuffer(pix.samples_mv, dtype=np.uint8).reshape(pix.height, pix.width, pix.n)
    if pix.alpha and np.any(rows[:, 0, -1] != 255):
        return False
    if not np.all(rows == rows[:, :1, :]):
        return False
    # An abrupt change can be an overbar, wire, or other meaningful line.
    steps = np.abs(np.diff(rows[:, 0, :].astype(np.int16), axis=0))
    return bool(steps.max() <= 20 and np.count_nonzero(steps.max(axis=1)) >= pix.height // 2)


def _header_shading(pix: Any, bbox: tuple[float, ...], rect: Any) -> bool:
    """Candidates only: require a repeated, same-position mark before ignoring its warning."""
    x0, y0, x1, y1 = bbox
    if not (0 <= y0 < y1 <= 0.22 * rect.height and 0 <= x0 < x1 <= rect.width):
        return False
    icon = x1 <= 0.18 * rect.width and x1 - x0 <= 0.08 * rect.width and y1 - y0 <= 0.08 * rect.height
    rule = x1 - x0 >= 0.55 * rect.width and y1 - y0 <= 0.01 * rect.height
    if not (icon or rule) or pix.width * pix.height > 16_384 or min(pix.width, pix.height) < 2:
        return False
    import numpy as np

    grid = np.frombuffer(pix.samples_mv, dtype=np.uint8).reshape(pix.height, pix.width, pix.n)
    if pix.alpha and np.any(grid[:, :, -1] != 255):
        return False
    # Even in the margin, keep marks with strokes and lettering.
    return all(np.abs(np.diff(grid.astype(np.int16), axis=axis)).max() <= 25 for axis in (0, 1))


def _inline_tile_key(info: dict[str, Any]) -> tuple[Any, ...] | None:
    """Same decoded pixels, placement and color interpretation within this PDF."""
    digest = info.get("digest")
    transform = info.get("transform")
    if (
        not isinstance(digest, bytes) or len(digest) != 16
        or not isinstance(transform, (tuple, list)) or len(transform) != 6
        or info.get("has-mask") is not False or info.get("bpc") != 8
        or info.get("cs-name") not in ("DeviceRGB", "DeviceGray")
        or info["width"] * info["height"] > 65_536
    ):
        return None
    return (digest, info["width"], info["height"], info["cs-name"], tuple(info["bbox"]), tuple(transform))


class _Originals:
    """Store actual occurrences in page order independently of preview filtering."""

    def __init__(self, root: Path) -> None:
        self.root = root.resolve()
        self.pages: list[dict[str, Any]] = []
        self.files: set[str] = set()
        # One _Originals per PDF. An xref names immutable image data within
        # that document. Keep only the manifest reference across pages.
        self._embedded: dict[int, tuple[dict[str, Any], bool]] = {}
        self._marks: dict[tuple[str, tuple[float, ...]], list[int]] = {}
        # At most 2 MiB of small, verified PNGs. Never read an oversized mask
        # just to recover an unrelated repeated tile on a later slide.
        self._inline_tiles: dict[tuple[Any, ...], dict[str, Any]] = {}
        self.total = 0

    def add(self, entry: dict[str, Any], data: bytes, ext: str, role: str) -> None:
        ext = "jpg" if ext == "jpeg" else ext
        if ext not in SAFE_IMAGE_EXTENSIONS or _bitmap_ext(data) != ext:
            entry["warnings"].append("unsupported_image")
            return
        sha = hashlib.sha256(data).hexdigest()
        name = f"figures/{sha}.{ext}"
        if name not in self.files:
            if len(data) > 32 * 1024 * 1024 or self.total + len(data) > 512 * 1024 * 1024:
                entry["warnings"].append("oversized_image")
                return
            path = self.root / name
            path.parent.mkdir(exist_ok=True)
            if path.resolve() != path:
                raise ValueError("Unexpected figure path")
            path.write_bytes(data)
            self.files.add(name)
            self.total += len(data)
        figures = entry["figures"]
        mime = "image/jpeg" if ext == "jpg" else f"image/{ext}"
        figures.append({"ord": len(figures), "file": name, "role": role, "mime": mime})

    def _inline(
        self, entry: dict[str, Any], info: dict[str, Any], blocks: dict[int, dict[str, Any]], rect: Any,
    ) -> None:
        import pymupdf

        try:
            # Numbers include intervening text blocks. Verify geometry as well
            # before associating a bitmap with a particular page occurrence.
            key = _inline_tile_key(info)
            if not blocks and key is not None:
                raw = self._inline_tiles[key]
            else:
                raw = blocks[info["number"]]
            if any(raw[k] != info[k] for k in ("bbox", "width", "height")) or raw.get("mask"):
                raise ValueError("Unmatched inline image")
            data, ext = raw["image"], str(raw["ext"]).lower()
            if ext == "jpeg":
                ext = "jpg"
            if len(data) > 32 * 1024 * 1024 or _bitmap_ext(data) != ext:
                raise ValueError("Unsupported inline image")
            pix = pymupdf.Pixmap(data)
            if (pix.width, pix.height) != (info["width"], info["height"]):
                raise ValueError("Inline image dimensions changed")
            if (
                blocks and key is not None and ext == "png" and len(data) <= 32 * 1024
                and len(self._inline_tiles) < 64 and pix.digest == info["digest"]
            ):
                self._inline_tiles[key] = {k: raw[k] for k in ("bbox", "width", "height", "ext", "image")}
            self.add(entry, data, ext, "embedded")
            if entry["text"].strip():
                if _inline_gradient(pix):
                    return
                if _header_shading(pix, info["bbox"], rect):
                    mark = hashlib.sha256(data).hexdigest(), tuple(info["bbox"])
                    self._marks.setdefault(mark, []).append(len(self.pages) - 1)
        except Exception:  # noqa: BLE001
            logger.debug("Inline bitmap unavailable, retaining page warning")
        # Extraction and reading are distinct. Unknown or meaningful content
        # still needs verification against the complete slide.
        entry["warnings"].append("inline_image")

    def collect(
        self, page: Any, number: int, blocks: list[dict[str, Any]],
        preview_data: dict[int, dict[str, Any]] | None = None,
    ) -> dict[str, Any]:
        warnings: list[str] = []
        entry = {
            "page": number, "readerPage": number, "hidden": False,
            "text": "\n\n".join(b["text"] for b in blocks if b.get("text")),
            "figures": [], "warnings": warnings,
        }
        self.pages.append(entry)
        try:
            if _has_body_drawing(page):
                warnings.append("vector_graphics")
        except Exception:  # noqa: BLE001 - a drawing error must not discard the text layer
            warnings.append("vector_check_failed")
        try:
            occurrences = page.get_image_info(xrefs=True)
        except Exception:  # noqa: BLE001 - preserve the text and whole-page alternative
            warnings.append("image_extraction_failed")
            return entry
        inline = _inline_pdf_blocks(page, occurrences)
        preview_budget = 8 * 1024 * 1024
        for info in occurrences:
            xref = info.get("xref")
            band = _running_band(page.rect, info.get("bbox"))
            if not xref:
                if not band:
                    self._inline(entry, info, inline, page.rect)
                continue
            if info.get("width", 0) * info.get("height", 0) > 36_000_000:
                warnings.append("oversized_image")
                continue
            cached = self._embedded.get(xref)
            if cached is None:
                try:
                    raw = page.parent.extract_image(xref)
                    masked = bool(raw.get("smask"))
                    if preview_data is not None and len(raw["image"]) <= preview_budget:
                        preview_data[xref] = raw
                        preview_budget -= len(raw["image"])
                except Exception:  # noqa: BLE001 - isolate failures to this occurrence
                    warnings.append("image_extraction_failed")
                    continue
            else:
                figure, masked = cached
            # Placement-specific warnings and figure ordering still belong
            # to each occurrence, including several copies on the same page.
            if not band and (masked or info.get("has-mask")):
                bbox = info.get("bbox")
                if not bbox or bbox[2] - bbox[0] > 0.025 * page.rect.width or bbox[3] - bbox[1] > 0.045 * page.rect.height:
                    warnings.append("image_mask")
            figures = entry["figures"]
            if cached is not None:
                figures.append({**figure, "ord": len(figures)})
                continue
            try:
                image, ext = _pdf_figure(page.parent, raw)
            except Exception:  # noqa: BLE001
                # Do not cache incomplete extractions. Later occurrences
                # must keep the same warning and full-page alternative.
                warnings.append("image_mask")
                try:
                    self.add(entry, raw["image"], str(raw["ext"]).lower(), "embedded")
                except Exception:  # noqa: BLE001
                    warnings.append("image_extraction_failed")
                continue
            before = len(figures)
            self.add(entry, image, ext, "embedded")
            if len(figures) > before:
                self._embedded[xref] = (figures[-1], masked)
        return entry

    def write(self) -> None:
        for positions in self._marks.values():
            if len(set(positions)) >= 4:
                for i in positions:
                    self.pages[i]["warnings"].remove("inline_image")
        self._marks.clear()
        path = self.root / "source-v1.json"
        if path.resolve() != path:
            raise ValueError("Unexpected source path")
        path.write_text(json.dumps({"version": 1, "pages": self.pages}, ensure_ascii=False), encoding="utf-8")


def _source_cache_valid(root: Path | None, cached: dict[str, Any]) -> bool:
    if root is None:
        return True
    try:
        root = root.resolve()
        path = root / "source-v1.json"
        if path.resolve() != path or _sha256_file(path) != cached.get("_manifest_sha"):
            return False
        manifest = json.loads(path.read_text(encoding="utf-8"))
        if manifest["version"] != 1:
            return False
        files = {fig["file"] for page in manifest["pages"] for fig in page["figures"]}
        for name in files:
            image = root / name
            if image.resolve() != image or image.parent != root / "figures" or _sha256_file(image) != image.stem:
                return False
        return True
    except (KeyError, TypeError, ValueError, OSError):
        return False


def _parse_pdf(
    path: Path,
    ocr_mode: str,
    images_out_dir: Path | None,
    emit_progress: ProgressFn | None,
    *,
    ocr_staging_dir: Path | None = None,
    title_hint: str | None = None,
) -> dict[str, Any]:
    import pymupdf

    warnings: list[str] = []
    pending_ocr_pages: list[dict[str, Any]] = []
    page_blocks: dict[int, list[dict[str, Any]]] = {}
    page_headings: dict[int, str] = {}
    fallback_stem = (title_hint or "").strip() or path.stem

    with pymupdf.open(str(path)) as doc:
        page_count = len(doc)
        meta_title = (doc.metadata or {}).get("title") or ""
        doc_title = meta_title.strip() or fallback_stem
        toc = doc.get_toc(simple=True) or []

        if emit_progress is not None:
            emit_progress("parse", 0, max(1, page_count))

        if images_out_dir is not None:
            images_out_dir.mkdir(parents=True, exist_ok=True)
        if ocr_staging_dir is not None:
            ocr_staging_dir.mkdir(parents=True, exist_ok=True)

        originals = _Originals(images_out_dir) if images_out_dir is not None else None
        xref_page_counts: dict[int, int] = {}
        cached_page_images: dict[int, list[int]] = {}
        if images_out_dir is not None and page_count >= 4:
            for p_idx in range(page_count):
                # Only the resource number and order are used by previews.
                page_xrefs = [int(im[0]) for im in doc[p_idx].get_images()]
                cached_page_images[p_idx] = page_xrefs
                for xr in set(page_xrefs):
                    xref_page_counts[xr] = xref_page_counts.get(xr, 0) + 1
        seen_doc_img_hashes: set[str] = set()
        previewed_xrefs: set[int] = set()

        dict_flags = _pdf_dict_flags(pymupdf)
        ocr_staging_warned = False
        garbled_warned = False

        for i in range(page_count):
            page_num = i + 1
            page = doc[i]
            blocks: list[dict[str, Any]] = []

            text_dict: dict[str, Any] | None = None
            raw_native_text = ""
            native_md = ""
            native_plain = ""
            recovered: list[ClockTable] = []
            try:
                text_dict = page.get_text("dict", flags=dict_flags)
                raw_parts: list[str] = []
                for blk in text_dict.get("blocks", ()):
                    if blk.get("type") != 0:
                        continue
                    for ln in blk.get("lines", ()):
                        for sp in ln.get("spans", ()):
                            st = sp.get("text")
                            if st:
                                raw_parts.append(str(st))
                raw_native_text = "".join(raw_parts)
                native_md, native_plain = _extract_pdf_page_markdown_from_dict(
                    text_dict, page, tables=recovered
                )
            except Exception as exc:  # noqa: BLE001
                recovered.clear()
                logger.debug("Single-pass PDF dict extraction failed on page %d: %s", page_num, exc)

            if not native_md and not recovered:
                raw_fallback = page.get_text("text")
                if not raw_native_text:
                    raw_native_text = raw_fallback
                native_plain = _clean_pdf_span_text(raw_fallback)
                native_md = native_plain

            if recovered:
                native_plain += "\n" + "\n".join(" ".join(row) for t in recovered for row in t.rows)
            native_garbled = _is_garbled_pdf_text(raw_native_text, native_plain)
            native_block_idx: int | None = None
            if native_md:
                native_block_idx = len(blocks)
                blocks.append(_make_block("text", page_num, text=native_md, source="native"))

            table_blocks = _extract_pdf_page_tables(page, page_num, recovered)
            blocks.extend(table_blocks)
            preview_data: dict[int, dict[str, Any]] = {}
            source = originals.collect(page, page_num, blocks, preview_data) if originals else None

            if images_out_dir is not None:
                seen_xrefs: set[int] = set()
                page_images = cached_page_images.pop(i, None)
                if page_images is None:
                    page_images = [int(im[0]) for im in page.get_images()]
                for img_idx, xref in enumerate(page_images, start=1):
                    if xref in seen_xrefs or xref in previewed_xrefs:
                        continue
                    seen_xrefs.add(xref)
                    if page_count >= 4 and xref_page_counts.get(xref, 0) >= 3:
                        continue
                    try:
                        extracted = preview_data.pop(xref, None) or doc.extract_image(xref)
                        w = int(extracted.get("width", 0))
                        h = int(extracted.get("height", 0))
                        img_bytes, ext = _pdf_figure(doc, extracted, preview=True)
                        if _is_decorative_pdf_image(img_bytes, w, h):
                            continue
                        img_hash = hashlib.sha256(img_bytes).hexdigest()
                        if img_hash in seen_doc_img_hashes:
                            continue
                        seen_doc_img_hashes.add(img_hash)
                        previewed_xrefs.add(xref)
                        sanitized = _sanitize_extracted_image(img_bytes, ext)
                        if sanitized is None:
                            continue
                        out_bytes, out_ext = sanitized
                        out_file = images_out_dir / f"page_{page_num}_img_{img_idx}.{out_ext}"
                        out_file.write_bytes(out_bytes)
                        rects = page.get_image_rects(xref)
                        bbox = [float(c) for c in rects[0]] if rects else None
                        blocks.append(
                            _make_block(
                                "image",
                                page_num,
                                bbox=bbox,
                                source="native",
                                image_path=str(out_file),
                            )
                        )
                    except Exception as exc:  # noqa: BLE001
                        logger.debug("Failed extracting PDF image xref=%d: %s", xref, exc)
                preview_data.clear()

            should_ocr = False
            if ocr_mode == "force":
                should_ocr = True
            elif ocr_mode == "auto":
                if native_garbled:
                    should_ocr = True
                    if not garbled_warned:
                        warnings.append("garbled_pdf_text_ocr_fallback")
                        garbled_warned = True
                elif len(native_plain) < 30:
                    should_ocr = True
                else:
                    meaningful_chars = len(re.sub(r"\s+", "", native_plain))
                    if meaningful_chars < 150:
                        try:
                            img_infos = page.get_image_info()
                        except Exception:  # noqa: BLE001
                            img_infos = []
                        if img_infos:
                            page_area = max(1.0, float(page.rect.width) * float(page.rect.height))
                            max_img_coverage = max(
                                (
                                    max(0.0, float(info["bbox"][2]) - float(info["bbox"][0]))
                                    * max(0.0, float(info["bbox"][3]) - float(info["bbox"][1]))
                                    / page_area
                                    for info in img_infos
                                    if info.get("bbox") and len(info["bbox"]) >= 4
                                ),
                                default=0.0,
                            )
                            if max_img_coverage >= 0.45 or meaningful_chars < 60:
                                should_ocr = True

            if should_ocr and ocr_mode != "off":
                if ocr_staging_dir is not None or originals:
                    pix = _render_ocr_staging_pixmap(pymupdf, page)
                    try:
                        png = pix.tobytes("png")
                        if originals and source:
                            originals.add(source, png, "png", "page_render")
                            source["warnings"].append("page_render")
                        if ocr_staging_dir is not None:
                            staged_png = ocr_staging_dir / f"ocr_page_{page_num}.png"
                            staged_png.write_bytes(png)
                            pending_ocr_pages.append(
                                {
                                    "page": page_num,
                                    "image_path": str(staged_png),
                                    "page_width_pt": round(float(page.rect.width), 2),
                                    "page_height_pt": round(float(page.rect.height), 2),
                                    "pix_width": int(pix.width),
                                    "pix_height": int(pix.height),
                                    "replace_native_garbled": bool(
                                        native_garbled
                                        or (native_block_idx is not None and len(native_plain) < 30)
                                    ),
                                }
                            )
                    finally:
                        del pix
                if ocr_staging_dir is None and not ocr_staging_warned:
                    warnings.append("scanned_page_needs_host_ocr")
                    ocr_staging_warned = True

            page_blocks[page_num] = blocks
            page_headings[page_num] = _infer_pdf_heading_on_page(
                page,
                f"Page {page_num}",
                ocr_text=None,
                text_dict=None if native_garbled else text_dict,
            )
            del text_dict
            if page_num % 25 == 0:
                gc.collect()
            if emit_progress is not None:
                emit_progress("parse", page_num, max(1, page_count))

        if originals:
            originals.write()
        if page_count == 0 and emit_progress is not None:
            emit_progress("parse", 1, 1)

        if toc:
            sections = _build_pdf_sections_from_toc(toc, page_blocks, max(1, page_count), doc_title)
        else:
            sections = []
            for p in range(1, page_count + 1):
                title = page_headings.get(p, f"Page {p}")
                p_blks = page_blocks.get(p, [])
                if (
                    sections
                    and title != f"Page {p}"
                    and sections[-1]["title"] == title
                ):
                    sections[-1]["page_end"] = p
                    sections[-1]["blocks"].extend(p_blks)
                else:
                    sections.append(_make_section(title, 1, p, p, blocks=list(p_blks)))
            if not sections:
                sections = [_make_section(doc_title, 1, 1, 1, blocks=[])]

    full_text = _gather_text_from_sections(sections)
    if page_count >= 20:
        trim_process_memory()
    return {
        "title": doc_title,
        "kind": "pdf",
        "lang": detect_lang(full_text),
        "page_count": max(1, page_count),
        "sections": sections,
        "warnings": warnings,
        "pending_ocr_pages": pending_ocr_pages,
    }


def parse_document(
    path: str | Path,
    *,
    kind: str | None = None,
    ocr: str = "auto",
    render_slides: bool = False,
    slides_out_dir: str | Path | None = None,
    images_out_dir: str | Path | None = None,
    ocr_staging_dir: str | Path | None = None,
    title_hint: str | None = None,
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    _ = (render_slides, slides_out_dir)
    file_path = Path(path).expanduser()
    if not file_path.is_file():
        raise RpcException(
            -32011,
            f"File not found: {file_path}",
            {"error_code": "file_not_found"},
        )

    resolved_kind = (kind or "").strip().lower()
    if not resolved_kind:
        resolved_kind = EXTENSION_TO_KIND.get(file_path.suffix.lower(), "")
    if resolved_kind not in SUPPORTED_KINDS:
        raise RpcException(
            -32014,
            f"Unsupported file format: {file_path.suffix or resolved_kind or 'unknown'}",
            {"error_code": "unsupported_format"},
        )

    if ocr not in ("auto", "force", "off"):
        raise RpcException(
            -32602,
            "Invalid params: 'ocr' must be 'auto', 'force', or 'off'",
            {"error_code": "invalid_input"},
        )

    images_dir = Path(images_out_dir).expanduser() if images_out_dir else None
    staging_dir = Path(ocr_staging_dir).expanduser() if ocr_staging_dir else None
    resolved_title_hint = (title_hint or "").strip() or None

    file_sha256 = _sha256_file(file_path)
    images_dir_key = str(images_dir.resolve()) if images_dir is not None else None
    staging_dir_key = str(staging_dir.resolve()) if staging_dir is not None else None
    cache_key: tuple[Any, ...] = (
        file_sha256,
        resolved_kind,
        ocr,
        resolved_title_hint,
        images_dir_key,
        staging_dir_key,
    )

    def _has_degraded_ocr_warning(doctree: dict[str, Any]) -> bool:
        for warning in doctree.get("warnings", ()):
            if isinstance(warning, str) and (
                warning == "scanned_page_needs_host_ocr"
                or warning.startswith("ocr_skipped")
                or "ocr_skipped" in warning
            ):
                return True
        return False

    cached_hit: dict[str, Any] | None = None
    with _parse_cache_lock:
        maybe_cached = _PARSE_CACHE.get(cache_key)
        if maybe_cached is not None:
            if not _has_degraded_ocr_warning(maybe_cached) and _cached_doctree_outputs_exist(
                maybe_cached
            ) and _source_cache_valid(images_dir, maybe_cached):
                _PARSE_CACHE.move_to_end(cache_key)
                cached_hit = copy.deepcopy(maybe_cached)
                cached_hit.pop("_manifest_sha", None)
            else:
                global _PARSE_CACHE_TOTAL_BYTES
                del _PARSE_CACHE[cache_key]
                _PARSE_CACHE_TOTAL_BYTES = max(
                    0, _PARSE_CACHE_TOTAL_BYTES - _PARSE_CACHE_SIZES.pop(cache_key, 0)
                )

    if cached_hit is not None:
        touch_activity("caches")
        if emit_progress is not None:
            page_total = max(1, int(cached_hit.get("page_count", 1)))
            emit_progress("parse", 0, page_total)
            emit_progress("parse", page_total, page_total)
        return cached_hit

    def _store_and_return(result_doctree: dict[str, Any]) -> dict[str, Any]:
        global _PARSE_CACHE_TOTAL_BYTES
        if _has_degraded_ocr_warning(result_doctree):
            return result_doctree
        entry_bytes = _estimate_doctree_bytes(result_doctree)
        if entry_bytes <= PARSE_CACHE_MAX_BYTES:
            with _parse_cache_lock:
                if cache_key in _PARSE_CACHE:
                    _PARSE_CACHE_TOTAL_BYTES = max(
                        0, _PARSE_CACHE_TOTAL_BYTES - _PARSE_CACHE_SIZES.pop(cache_key, 0)
                    )
                _PARSE_CACHE[cache_key] = copy.deepcopy(result_doctree)
                if images_dir is not None:
                    _PARSE_CACHE[cache_key]["_manifest_sha"] = _sha256_file(images_dir / "source-v1.json")
                _PARSE_CACHE_SIZES[cache_key] = entry_bytes
                _PARSE_CACHE_TOTAL_BYTES += entry_bytes
                _PARSE_CACHE.move_to_end(cache_key)
                while _PARSE_CACHE and (
                    len(_PARSE_CACHE) > PARSE_CACHE_MAX_ENTRIES
                    or _PARSE_CACHE_TOTAL_BYTES > PARSE_CACHE_MAX_BYTES
                ):
                    evicted_key, _ = _PARSE_CACHE.popitem(last=False)
                    _PARSE_CACHE_TOTAL_BYTES = max(
                        0, _PARSE_CACHE_TOTAL_BYTES - _PARSE_CACHE_SIZES.pop(evicted_key, 0)
                    )
            touch_activity("caches")
        return result_doctree

    try:
        return _store_and_return(
            _parse_pdf(
                file_path,
                ocr,
                images_dir,
                emit_progress,
                ocr_staging_dir=staging_dir,
                title_hint=resolved_title_hint,
            )
        )
    except RpcException:
        raise
    except Exception as exc:
        raise RpcException(
            -32015,
            f"Failed to parse pdf document '{file_path.name}': {exc}",
            {"error_code": "parse_failed"},
        ) from exc


def handle_parse(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    raw_path = params.get("path")
    if not isinstance(raw_path, str) or not raw_path.strip():
        raise RpcException(
            -32602,
            "Invalid params: 'path' must be a non-empty string",
            {"error_code": "invalid_input"},
        )

    kind = params.get("kind")
    if kind is not None and not isinstance(kind, str):
        raise RpcException(
            -32602,
            "Invalid params: 'kind' must be a string",
            {"error_code": "invalid_input"},
        )

    ocr = params.get("ocr", "auto")
    if not isinstance(ocr, str):
        raise RpcException(
            -32602,
            "Invalid params: 'ocr' must be a string",
            {"error_code": "invalid_input"},
        )

    render_slides = bool(params.get("render_slides", False))
    slides_out_dir = params.get("slides_out_dir")
    if slides_out_dir is not None and not isinstance(slides_out_dir, str):
        raise RpcException(
            -32602,
            "Invalid params: 'slides_out_dir' must be a string",
            {"error_code": "invalid_input"},
        )

    images_out_dir = params.get("images_out_dir")
    if images_out_dir is not None and not isinstance(images_out_dir, str):
        raise RpcException(
            -32602,
            "Invalid params: 'images_out_dir' must be a string",
            {"error_code": "invalid_input"},
        )

    ocr_staging_dir = params.get("ocr_staging_dir")
    if ocr_staging_dir is not None and not isinstance(ocr_staging_dir, str):
        raise RpcException(
            -32602,
            "Invalid params: 'ocr_staging_dir' must be a string",
            {"error_code": "invalid_input"},
        )

    title_hint = params.get("title_hint")
    if title_hint is not None and not isinstance(title_hint, str):
        raise RpcException(
            -32602,
            "Invalid params: 'title_hint' must be a string",
            {"error_code": "invalid_input"},
        )

    doctree = parse_document(
        raw_path,
        kind=kind,
        ocr=ocr,
        render_slides=render_slides,
        slides_out_dir=slides_out_dir,
        images_out_dir=images_out_dir,
        ocr_staging_dir=ocr_staging_dir,
        title_hint=title_hint,
        emit_progress=emit_progress,
    )
    return {
        "doctree": doctree,
        "pending_ocr_pages": list(doctree.get("pending_ocr_pages", ())),
    }
