from __future__ import annotations

from collections import OrderedDict
import copy
import functools
import hashlib
import io
import logging
import os
import re
import shutil
import signal
import subprocess
import tempfile
import threading
from pathlib import Path
from typing import Any

from ks_sidecar.rpc import ProgressFn, RpcException

logger = logging.getLogger(__name__)

PARSE_CACHE_MAX_ENTRIES = 64
VISION_CACHE_MAX_ENTRIES = 128

_parse_cache_lock = threading.Lock()
_PARSE_CACHE: OrderedDict[tuple[Any, ...], dict[str, Any]] = OrderedDict()

_vision_cache_lock = threading.Lock()
_VISION_IMAGE_CACHE: OrderedDict[tuple[str, int], dict[str, Any]] = OrderedDict()


def clear_parse_cache() -> None:
    """Clear the LRU SHA-256 content-hash document parse cache."""
    with _parse_cache_lock:
        _PARSE_CACHE.clear()


def clear_vision_cache() -> None:
    """Clear the LRU SHA-256 content-hash vision image preparation cache."""
    with _vision_cache_lock:
        _VISION_IMAGE_CACHE.clear()


def _sha256_file(path: Path) -> str:
    with path.open("rb") as fh:
        if hasattr(hashlib, "file_digest"):
            return hashlib.file_digest(fh, "sha256").hexdigest()
        hasher = hashlib.sha256()
        while chunk := fh.read(1024 * 1024):
            hasher.update(chunk)
        return hasher.hexdigest()


def _cached_doctree_outputs_exist(doctree: dict[str, Any]) -> bool:
    """Verify all slide_image_path / image_path artifacts referenced by a cached doctree exist."""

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

    return _sections_ok(doctree.get("sections", ()))

SUPPORTED_KINDS = {"pdf", "pptx", "docx", "epub", "md", "txt", "ppt", "doc"}
EXTENSION_TO_KIND = {
    ".pdf": "pdf",
    ".pptx": "pptx",
    ".docx": "docx",
    ".epub": "epub",
    ".md": "md",
    ".markdown": "md",
    ".txt": "txt",
    ".ppt": "ppt",
    ".doc": "doc",
}


def find_soffice() -> str | None:
    if os.environ.get("KS_DISABLE_SOFFICE", "").strip().lower() in ("1", "true", "yes"):
        return None
    for name in ("soffice", "libreoffice"):
        found = shutil.which(name)
        if found:
            return found

    candidates: list[Path] = []
    if os.name == "nt":
        for env_key in ("ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"):
            base = os.environ.get(env_key)
            if base:
                candidates.append(Path(base) / "LibreOffice" / "program" / "soffice.exe")
                candidates.append(Path(base) / "Programs" / "LibreOffice" / "program" / "soffice.exe")
    else:
        candidates.extend(
            [
                Path("/Applications/LibreOffice.app/Contents/MacOS/soffice"),
                Path.home() / "Applications" / "LibreOffice.app" / "Contents" / "MacOS" / "soffice",
                Path("/usr/bin/soffice"),
                Path("/usr/local/bin/soffice"),
                Path("/snap/bin/libreoffice"),
            ]
        )

    for candidate in candidates:
        if candidate.is_file():
            return str(candidate)
    return None


def _kill_process_tree(proc: subprocess.Popen[str]) -> None:
    if os.name == "nt":
        subprocess.run(
            ["taskkill", "/F", "/T", "/PID", str(proc.pid)],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            creationflags=subprocess.CREATE_NO_WINDOW,
            check=False,
        )
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except OSError:
            pass
    try:
        if proc.poll() is None:
            proc.kill()
    except OSError:
        pass
    try:
        proc.communicate(timeout=5)
    except (subprocess.TimeoutExpired, OSError, ValueError):
        for pipe in (proc.stdout, proc.stderr):
            if pipe is not None:
                try:
                    pipe.close()
                except OSError:
                    pass
        try:
            proc.wait(timeout=5)
        except (subprocess.TimeoutExpired, OSError):
            pass


def _run_soffice_subprocess(
    cmd: list[str],
    *,
    timeout: float = 120.0,
) -> subprocess.CompletedProcess[str]:
    popen_kwargs: dict[str, Any] = {}
    if os.name == "nt":
        popen_kwargs["creationflags"] = (
            subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP
        )
    else:
        popen_kwargs["start_new_session"] = True

    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        errors="replace",
        **popen_kwargs,
    )
    try:
        stdout, stderr = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        _kill_process_tree(proc)
        raise RpcException(
            -32015,
            f"LibreOffice subprocess timed out after {timeout:g}s",
            {"error_code": "parse_failed"},
        ) from exc
    except BaseException:
        if proc.poll() is None:
            _kill_process_tree(proc)
        raise

    return subprocess.CompletedProcess(
        args=cmd,
        returncode=proc.returncode if proc.returncode is not None else -1,
        stdout=stdout or "",
        stderr=stderr or "",
    )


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
# PDF Parser (PyMuPDF + pymupdf4llm + RapidOCR)
# ---------------------------------------------------------------------------

_PDF_PUA_BULLETS = str.maketrans({
    "\uf070": "•",
    "\uf06c": "•",
    "\uf0a7": "•",
    "\uf0b7": "•",
    "\uf0d8": "•",
    "\uf0fc": "•",
})
_PDF_PUA_STRIP_RE = re.compile(r"[\ue000-\uf8ff\x00]")


def _clean_pdf_span_text(raw: str) -> str:
    if not raw:
        return ""
    cleaned = raw.translate(_PDF_PUA_BULLETS)
    cleaned = _PDF_PUA_STRIP_RE.sub("", cleaned)
    return cleaned.strip()


def _pdf_dict_flags(pymupdf_mod: Any) -> int:
    base = int(getattr(pymupdf_mod, "TEXTFLAGS_DICT", 0))
    preserve_images = int(getattr(pymupdf_mod, "TEXT_PRESERVE_IMAGES", 0))
    return base & ~preserve_images


def _extract_pdf_page_markdown_from_dict(text_dict: dict[str, Any]) -> tuple[str, str]:
    raw_blocks: list[tuple[float, float, list[tuple[float, str]]]] = []
    all_sizes: list[float] = []
    for block in text_dict.get("blocks", []):
        if block.get("type") != 0:
            continue
        bx0, by0 = float(block["bbox"][0]), float(block["bbox"][1])
        lines_out: list[tuple[float, str]] = []
        for line in block.get("lines", []):
            parts: list[str] = []
            sizes: list[float] = []
            for span in line.get("spans", []):
                t = _clean_pdf_span_text(str(span.get("text", "")))
                if t:
                    sz = float(span.get("size", 0.0))
                    parts.append(t)
                    sizes.append(sz)
                    all_sizes.append(sz)
            if parts and sizes:
                lines_out.append((max(sizes), " ".join(parts)))
        if lines_out:
            raw_blocks.append((by0, bx0, lines_out))

    if raw_blocks and all_sizes:
        sorted_sizes = sorted(all_sizes)
        median_size = sorted_sizes[len(sorted_sizes) // 2]
        raw_blocks.sort(key=lambda item: (round(item[0] / 8.0), item[1]))
        md_parts: list[str] = []
        plain_parts: list[str] = []
        for _, _, lines_out in raw_blocks:
            block_lines: list[str] = []
            plain_lines: list[str] = []
            for sz, txt in lines_out:
                plain_lines.append(txt)
                if (
                    median_size > 0
                    and sz >= median_size * 1.25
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
    import pymupdf  # noqa: PLC0415

    page = doc[page_idx]
    try:
        text_dict = page.get_text("dict", flags=_pdf_dict_flags(pymupdf))
        joined_md, _ = _extract_pdf_page_markdown_from_dict(text_dict)
        if joined_md:
            return joined_md
    except Exception as exc:  # noqa: BLE001
        logger.debug("Fast PDF dict extraction fallback on page %d: %s", page_idx + 1, exc)

    return page.get_text("text").strip()


def _page_may_have_table(page: Any) -> bool:
    """Fast heuristic to skip expensive page.find_tables() on pages without grid lines."""
    try:
        pw = max(1.0, float(page.rect.width))
        drawings = page.get_drawings()
        if not drawings or len(drawings) > 500:
            return False
        h_ys: set[int] = set()
        v_xs: set[int] = set()
        rects: list[tuple[int, int]] = []
        for d in drawings:
            is_stroked = d.get("color") is not None
            if not is_stroked:
                continue
            for item in d.get("items", ()):
                op = item[0]
                if op == "l":
                    p1, p2 = item[1], item[2]
                    dx = abs(float(p2.x) - float(p1.x))
                    dy = abs(float(p2.y) - float(p1.y))
                    if dy <= 1.5 and dx >= 40.0:
                        h_ys.add(round(float(p1.y) / 4.0))
                    elif dx <= 1.5 and dy >= 20.0:
                        v_xs.add(round(float(p1.x) / 4.0))
                elif op == "re":
                    r = item[1]
                    if 25.0 <= float(r.width) <= pw * 0.85 and 10.0 <= float(r.height) <= 180.0:
                        rects.append((round(float(r.x0) / 4.0), round(float(r.y0) / 4.0)))
        if len(h_ys) >= 3 and len(v_xs) >= 2:
            return True
        if len(rects) >= 4:
            by_y: dict[int, int] = {}
            by_x: dict[int, int] = {}
            for x, y in rects:
                by_y[y] = by_y.get(y, 0) + 1
                by_x[x] = by_x.get(x, 0) + 1
            if sum(1 for c in by_y.values() if c >= 2) >= 2 and sum(1 for c in by_x.values() if c >= 2) >= 2:
                return True
        return False
    except Exception:  # noqa: BLE001
        return True


def _extract_pdf_page_tables(page: Any, page_num: int) -> list[dict[str, Any]]:
    if not _page_may_have_table(page):
        return []
    blocks: list[dict[str, Any]] = []
    try:
        finder = page.find_tables(strategy="lines_strict")
        tables = getattr(finder, "tables", None) or []
        for tbl in tables:
            raw_rows = tbl.extract() or []
            clean_rows = [[str(cell or "").strip() for cell in row] for row in raw_rows if row]
            md_tbl = _rows_to_markdown_table(clean_rows)
            if md_tbl:
                bbox = [float(x) for x in tbl.bbox] if getattr(tbl, "bbox", None) else None
                blocks.append(_make_block("table", page_num, text=md_tbl, bbox=bbox, source="native"))
    except Exception as exc:  # noqa: BLE001
        logger.debug("PDF table extraction skipped on page %d: %s", page_num, exc)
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
    if _HEADING_NOISE_RE.match(cleaned):
        return False
    return True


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
            import pymupdf  # noqa: PLC0415

            text_dict = page.get_text("dict", flags=_pdf_dict_flags(pymupdf))
        # Collect (y_center, x0, font_size, text) for each span-group line, then merge same visual row.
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
            # Group segments sharing the same horizontal row (e.g. "1.1" + "大数定律的产生").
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

            # 1. Prefer distinctly larger heading text in top 55% of the page (merge consecutive same-size cover lines).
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

            # 2. Slide-style uniform font: pick topmost short clean heading in top 32% of page.
            for y_rel, _, txt in merged_rows:
                if y_rel > 0.32:
                    break
                if _is_valid_heading_candidate(txt) and len(txt) <= 45 and not txt.endswith(("。", ".", ",", "，")):
                    return txt

            # 3. Fallback: any larger heading anywhere on the page.
            for _, sz, txt in merged_rows:
                if sz >= median_size * 1.18 and _is_valid_heading_candidate(txt):
                    return txt
    except Exception:  # noqa: BLE001
        pass

    # 4. OCR fallback for scanned pages without native text.
    if ocr_text:
        for raw_ln in ocr_text.splitlines():
            ln = re.sub(r"\s+", " ", raw_ln).strip()
            if _is_valid_heading_candidate(ln) and len(ln) <= 45:
                return ln

    return default_title


def _is_decorative_pdf_image(img_bytes: bytes, width: int, height: int) -> bool:
    """Skip tiny icons and low-variance solid-color decorative shapes in slide PDFs."""
    if width < 100 or height < 100:
        return True
    if len(img_bytes) < 2048:
        try:
            from PIL import Image, ImageStat  # noqa: PLC0415

            with Image.open(io.BytesIO(img_bytes)) as img:
                gray = img.convert("L")
                stat = ImageStat.Stat(gray)
                if stat.stddev and stat.stddev[0] < 10.0:
                    return True
        except Exception:  # noqa: BLE001
            return True
    return False


def _maybe_downscale_image_bytes(
    img_bytes: bytes, ext: str, max_dim: int = 1280
) -> tuple[bytes, str]:
    """Resize large images before sending to Vision models to cut upload latency and tokens."""
    if len(img_bytes) < 120_000:
        return img_bytes, ext
    try:
        from PIL import Image  # noqa: PLC0415

        with Image.open(io.BytesIO(img_bytes)) as img:
            if max(img.width, img.height) <= max_dim and len(img_bytes) < 250_000:
                return img_bytes, ext
            img.thumbnail((max_dim, max_dim))
            rgb = img.convert("RGB")
            buf = io.BytesIO()
            rgb.save(buf, format="JPEG", quality=84, optimize=True)
            resized = buf.getvalue()
            if len(resized) < len(img_bytes):
                return resized, "jpg"
    except Exception:  # noqa: BLE001
        pass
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

        # Collect pages belonging exclusively to this TOC entry before the next entry starts.
        next_start = normalized[idx + 1][2] if idx + 1 < len(normalized) else page_count + 1
        blks: list[dict[str, Any]] = []
        if start_pg < next_start:
            for p in range(start_pg, next_start):
                blks.extend(page_blocks.get(p, []))
        flat_items.append((lvl, title, start_pg, end_pg, blks))

    return _build_nested_sections(flat_items, doc_title)


def _parse_pdf(
    path: Path,
    ocr_mode: str,
    images_out_dir: Path | None,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    import pymupdf  # noqa: PLC0415

    warnings: list[str] = []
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

        # Count xref frequency across the document to skip repeated slide master/template graphics.
        xref_page_counts: dict[int, int] = {}
        cached_page_images: dict[int, list[Any]] = {}
        if images_out_dir is not None and page_count >= 4:
            for p_idx in range(page_count):
                p_imgs = list(doc[p_idx].get_images(full=True))
                cached_page_images[p_idx] = p_imgs
                page_xrefs = {int(im[0]) for im in p_imgs}
                for xr in page_xrefs:
                    xref_page_counts[xr] = xref_page_counts.get(xr, 0) + 1
        seen_doc_img_hashes: set[str] = set()

        dict_flags = _pdf_dict_flags(pymupdf)
        ocr_warned_missing = False
        for i in range(page_count):
            page_num = i + 1
            page = doc[i]
            blocks: list[dict[str, Any]] = []

            text_dict: dict[str, Any] | None = None
            native_md = ""
            native_plain = ""
            try:
                text_dict = page.get_text("dict", flags=dict_flags)
                native_md, native_plain = _extract_pdf_page_markdown_from_dict(text_dict)
            except Exception as exc:  # noqa: BLE001
                logger.debug("Single-pass PDF dict extraction failed on page %d: %s", page_num, exc)

            if not native_md:
                native_plain = page.get_text("text").strip()
                native_md = native_plain

            if native_md:
                blocks.append(_make_block("text", page_num, text=native_md, source="native"))

            table_blocks = _extract_pdf_page_tables(page, page_num)
            blocks.extend(table_blocks)

            if images_out_dir is not None:
                seen_xrefs: set[int] = set()
                page_images = cached_page_images.get(i)
                if page_images is None:
                    page_images = list(page.get_images(full=True))
                for img_idx, img_info in enumerate(page_images, start=1):
                    xref = int(img_info[0])
                    if xref in seen_xrefs:
                        continue
                    seen_xrefs.add(xref)
                    if page_count >= 4 and xref_page_counts.get(xref, 0) >= 3:
                        continue
                    try:
                        extracted = doc.extract_image(xref)
                        w = int(extracted.get("width", 0))
                        h = int(extracted.get("height", 0))
                        img_bytes = extracted["image"]
                        if _is_decorative_pdf_image(img_bytes, w, h):
                            continue
                        img_hash = hashlib.sha256(img_bytes).hexdigest()
                        if img_hash in seen_doc_img_hashes:
                            continue
                        seen_doc_img_hashes.add(img_hash)
                        ext = str(extracted.get("ext", "png")).lower()
                        out_bytes, out_ext = _maybe_downscale_image_bytes(img_bytes, ext)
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

            page_ocr_text: str | None = None
            should_ocr = False
            if ocr_mode == "force":
                should_ocr = True
            elif ocr_mode == "auto":
                if len(native_plain) < 30:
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

            if should_ocr:
                import numpy as np  # noqa: PLC0415
                from ks_sidecar.ocr import ocr_image  # noqa: PLC0415

                max_pt_dim = max(float(page.rect.width), float(page.rect.height))
                if max_pt_dim > 0:
                    scale = min(150.0 / 72.0, 1800.0 / max_pt_dim)
                    pix = page.get_pixmap(
                        matrix=pymupdf.Matrix(scale, scale),
                        colorspace=pymupdf.csRGB,
                        alpha=False,
                    )
                    if pix.width > 1800 or pix.height > 1800:
                        scale *= min(1800.0 / pix.width, 1800.0 / pix.height) * 0.999
                        pix = page.get_pixmap(
                            matrix=pymupdf.Matrix(scale, scale),
                            colorspace=pymupdf.csRGB,
                            alpha=False,
                        )
                else:
                    pix = page.get_pixmap(dpi=150, colorspace=pymupdf.csRGB, alpha=False)

                arr = np.frombuffer(pix.samples, dtype=np.uint8).reshape(pix.height, pix.width, pix.n)
                if pix.n == 4:
                    rgb = np.ascontiguousarray(arr[:, :, :3])
                elif pix.n == 1:
                    rgb = np.repeat(arr, 3, axis=2)
                else:
                    rgb = arr

                try:
                    ocr_res = ocr_image(rgb)
                    page_ocr_text = ocr_res.get("text") or None
                    scale_x = float(page.rect.width) / max(1, pix.width)
                    scale_y = float(page.rect.height) / max(1, pix.height)
                    ocr_blocks = ocr_res.get("blocks", [])
                    if ocr_blocks:
                        for ob in ocr_blocks:
                            bx = ob.get("bbox")
                            scaled_bbox = (
                                [
                                    round(bx[0] * scale_x, 2),
                                    round(bx[1] * scale_y, 2),
                                    round(bx[2] * scale_x, 2),
                                    round(bx[3] * scale_y, 2),
                                ]
                                if bx and len(bx) == 4
                                else None
                            )
                            blocks.append(
                                _make_block(
                                    "text",
                                    page_num,
                                    text=ob.get("text", ""),
                                    bbox=scaled_bbox,
                                    source="ocr",
                                )
                            )
                    elif ocr_res.get("text"):
                        blocks.append(
                            _make_block(
                                "text",
                                page_num,
                                text=ocr_res["text"],
                                source="ocr",
                            )
                        )
                    if emit_progress is not None:
                        emit_progress("ocr", page_num, max(1, page_count))
                except RpcException as exc:
                    if ocr_mode == "force":
                        raise
                    if not ocr_warned_missing:
                        warnings.append(f"ocr_skipped: {exc.message}")
                        ocr_warned_missing = True

            page_blocks[page_num] = blocks
            page_headings[page_num] = _infer_pdf_heading_on_page(
                page, f"Page {page_num}", ocr_text=page_ocr_text, text_dict=text_dict
            )
            if emit_progress is not None:
                emit_progress("parse", page_num, max(1, page_count))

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
    return {
        "title": doc_title,
        "kind": "pdf",
        "lang": detect_lang(full_text),
        "page_count": max(1, page_count),
        "sections": sections,
        "warnings": warnings,
    }


# ---------------------------------------------------------------------------
# PPTX Parser (python-pptx + soffice or Pillow slide preview fallback)
# ---------------------------------------------------------------------------

@functools.lru_cache(maxsize=1)
def _find_cjk_font_path() -> str | None:
    candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\arial.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/Library/Fonts/Arial Unicode.ttf",
    ]
    for path_str in candidates:
        if Path(path_str).is_file():
            return path_str
    return None


@functools.lru_cache(maxsize=32)
def _load_cjk_font(size: int) -> Any:
    from PIL import ImageFont  # noqa: PLC0415

    font_path = _find_cjk_font_path()
    if font_path is not None:
        try:
            return ImageFont.truetype(font_path, size=size)
        except Exception:  # noqa: BLE001
            pass
    return ImageFont.load_default()


def _wrap_text(draw: Any, text: str, font: Any, max_width: int) -> list[str]:
    lines: list[str] = []
    for raw_line in text.splitlines():
        if not raw_line.strip():
            lines.append("")
            continue
        current = ""
        for ch in raw_line:
            candidate = current + ch
            bbox = draw.textbbox((0, 0), candidate, font=font)
            if bbox[2] - bbox[0] > max_width and current:
                lines.append(current)
                current = ch
            else:
                current = candidate
        if current:
            lines.append(current)
    return lines


def _render_slide_pillow(
    out_path: Path,
    slide_idx: int,
    total_slides: int,
    title: str,
    body_lines: list[str],
    image_paths: list[Path],
) -> None:
    from PIL import Image, ImageDraw  # noqa: PLC0415

    width, height = 1280, 720
    img = Image.new("RGB", (width, height), color=(248, 250, 252))
    draw = ImageDraw.Draw(img)

    # Header bar
    draw.rectangle([0, 0, width, 96], fill=(30, 58, 138))
    badge_font = _load_cjk_font(22)
    title_font = _load_cjk_font(34)
    body_font = _load_cjk_font(24)

    draw.text((48, 30), f"Slide {slide_idx} / {total_slides}", fill=(191, 219, 254), font=badge_font)
    title_wrapped = _wrap_text(draw, title, title_font, width - 300)
    draw.text((220, 24), title_wrapped[0] if title_wrapped else title, fill=(255, 255, 255), font=title_font)

    text_max_w = width - 110 if not image_paths else int(width * 0.56)
    y = 130
    for item in body_lines:
        for wrapped in _wrap_text(draw, item, body_font, text_max_w):
            if y > height - 60:
                break
            draw.text((52, y), wrapped, fill=(30, 41, 59), font=body_font)
            y += 34
        if y > height - 60:
            break

    if image_paths:
        try:
            with Image.open(image_paths[0]) as embedded:
                embedded_rgb = embedded.convert("RGB")
                embedded_rgb.thumbnail((460, 480))
                paste_x = width - embedded_rgb.width - 52
                paste_y = 140
                img.paste(embedded_rgb, (paste_x, paste_y))
        except Exception as exc:  # noqa: BLE001
            logger.debug("Pillow thumbnail paste skipped: %s", exc)

    out_path.parent.mkdir(parents=True, exist_ok=True)
    img.save(out_path, format="PNG")


def _render_pptx_via_soffice(
    pptx_path: Path,
    slides_dir: Path,
    expected_slides: int,
    soffice: str,
) -> list[Path] | None:
    import pymupdf  # noqa: PLC0415

    with tempfile.TemporaryDirectory(prefix="ks_soffice_pdf_") as tmp:
        tmp_dir = Path(tmp)
        proc = _run_soffice_subprocess(
            [soffice, "--headless", "--convert-to", "pdf", "--outdir", str(tmp_dir), str(pptx_path)],
            timeout=120.0,
        )
        if proc.returncode != 0:
            return None
        pdf_candidates = list(tmp_dir.glob("*.pdf"))
        if not pdf_candidates:
            return None
        slides_dir.mkdir(parents=True, exist_ok=True)
        rendered: list[Path] = []
        with pymupdf.open(str(pdf_candidates[0])) as pdf_doc:
            if len(pdf_doc) != expected_slides:
                return None
            for idx, page in enumerate(pdf_doc, start=1):
                out_png = slides_dir / f"slide_{idx}.png"
                page.get_pixmap(dpi=150).save(str(out_png))
                rendered.append(out_png)
        return rendered


def _iter_pptx_shapes(shapes: Any) -> Any:
    for shape in shapes:
        yield shape
        nested = getattr(shape, "shapes", None)
        if nested is not None:
            yield from _iter_pptx_shapes(nested)


def _parse_pptx(
    path: Path,
    render_slides: bool,
    slides_out_dir: Path | None,
    images_out_dir: Path | None,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    from pptx import Presentation  # noqa: PLC0415

    fallback_stem = (title_hint or "").strip() or path.stem
    prs = Presentation(str(path))
    total_slides = len(prs.slides)
    warnings: list[str] = []

    if emit_progress is not None:
        emit_progress("parse", 0, max(1, total_slides))

    slides_dir: Path | None = None
    soffice_rendered: list[Path] | None = None
    if render_slides:
        slides_dir = slides_out_dir or Path(tempfile.mkdtemp(prefix="ks_slides_"))
        slides_dir.mkdir(parents=True, exist_ok=True)
        soffice = find_soffice()
        if soffice is not None and total_slides > 0:
            try:
                soffice_rendered = _render_pptx_via_soffice(path, slides_dir, total_slides, soffice)
            except Exception as exc:  # noqa: BLE001
                logger.debug("soffice PPTX render failed, falling back to Pillow: %s", exc)
                soffice_rendered = None

    if images_out_dir is not None:
        images_out_dir.mkdir(parents=True, exist_ok=True)

    used_pillow_fallback = False
    sections: list[dict[str, Any]] = []

    for idx, slide in enumerate(prs.slides, start=1):
        title = ""
        if slide.shapes.title is not None and slide.shapes.title.has_text_frame:
            title = slide.shapes.title.text_frame.text.strip()

        blocks: list[dict[str, Any]] = []
        preview_lines: list[str] = []
        slide_img_files: list[Path] = []
        text_parts: list[str] = []

        img_counter = 0
        for shape in _iter_pptx_shapes(slide.shapes):
            if getattr(shape, "has_text_frame", False):
                txt = shape.text_frame.text.strip()
                if txt:
                    if not title:
                        title = txt.splitlines()[0].strip()
                    text_parts.append(txt)
                    if txt != title:
                        preview_lines.append(txt)

            if getattr(shape, "has_table", False):
                rows = [
                    [cell.text.strip() for cell in row.cells]
                    for row in shape.table.rows
                ]
                md_tbl = _rows_to_markdown_table(rows)
                if md_tbl:
                    blocks.append(_make_block("table", idx, text=md_tbl, source="native"))
                    preview_lines.append(md_tbl)

            if hasattr(shape, "image") and getattr(shape, "shape_type", None) == 13:
                try:
                    image = shape.image
                    ext = image.ext or "png"
                    img_counter += 1
                    target_dir = images_out_dir or (slides_dir / "_embedded" if slides_dir else None)
                    if target_dir is not None:
                        target_dir.mkdir(parents=True, exist_ok=True)
                        out_bytes, out_ext = _maybe_downscale_image_bytes(image.blob, ext)
                        img_out = target_dir / f"slide_{idx}_img_{img_counter}.{out_ext}"
                        img_out.write_bytes(out_bytes)
                        slide_img_files.append(img_out)
                        if images_out_dir is not None:
                            blocks.append(
                                _make_block(
                                    "image",
                                    idx,
                                    source="native",
                                    image_path=str(img_out),
                                )
                            )
                except Exception as exc:  # noqa: BLE001
                    logger.debug("Skipping PPTX shape image on slide %d: %s", idx, exc)

        if not title:
            title = f"Slide {idx}"

        combined_text = "\n\n".join(text_parts).strip()
        if combined_text:
            blocks.insert(0, _make_block("text", idx, text=combined_text, source="native"))

        if slide.has_notes_slide and slide.notes_slide.notes_text_frame is not None:
            notes_txt = slide.notes_slide.notes_text_frame.text.strip()
            if notes_txt:
                blocks.append(_make_block("notes", idx, text=notes_txt, source="native"))

        if render_slides and slides_dir is not None:
            if soffice_rendered is not None and idx - 1 < len(soffice_rendered):
                slide_png = soffice_rendered[idx - 1]
            else:
                slide_png = slides_dir / f"slide_{idx}.png"
                _render_slide_pillow(
                    slide_png,
                    idx,
                    total_slides,
                    title,
                    preview_lines or ([combined_text] if combined_text else []),
                    slide_img_files,
                )
                used_pillow_fallback = True

            if blocks:
                blocks[0]["slide_image_path"] = str(slide_png)
            else:
                blocks.append(
                    _make_block(
                        "image",
                        idx,
                        source="native",
                        slide_image_path=str(slide_png),
                    )
                )

        sections.append(_make_section(title, 1, idx, idx, blocks=blocks))
        if emit_progress is not None:
            emit_progress("parse", idx, max(1, total_slides))

    if total_slides == 0 and emit_progress is not None:
        emit_progress("parse", 1, 1)

    if used_pillow_fallback:
        warnings.append("ppt_rendered_via_python_fallback")

    if not sections:
        sections = [_make_section(fallback_stem, 1, 1, 1, blocks=[])]

    doc_title = prs.core_properties.title.strip() if prs.core_properties.title else ""
    if not doc_title:
        doc_title = sections[0]["title"] if sections else fallback_stem

    full_text = _gather_text_from_sections(sections)
    return {
        "title": doc_title,
        "kind": "pptx",
        "lang": detect_lang(full_text),
        "page_count": max(1, total_slides),
        "sections": sections,
        "warnings": warnings,
    }


# ---------------------------------------------------------------------------
# DOCX Parser (python-docx)
# ---------------------------------------------------------------------------

def _docx_heading_level(paragraph: Any) -> int | None:
    style_name = (paragraph.style.name if paragraph.style else "") or ""
    m = re.match(r"heading\s+(\d+)", style_name.strip(), re.IGNORECASE)
    if m:
        return max(1, min(6, int(m.group(1))))
    if style_name.strip().lower() == "title":
        return 1
    p_pr = getattr(paragraph._p, "pPr", None)
    if p_pr is not None:
        outline = p_pr.find("{http://schemas.openxmlformats.org/wordprocessingml/2006/main}outlineLvl")
        if outline is not None:
            val = outline.get("{http://schemas.openxmlformats.org/wordprocessingml/2006/main}val")
            if val is not None and val.isdigit():
                lvl = int(val) + 1
                if 1 <= lvl <= 6:
                    return lvl
    return None


def _docx_has_page_break(paragraph: Any) -> bool:
    xml_ns = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
    for br in paragraph._p.iter(f"{xml_ns}br"):
        if br.get(f"{xml_ns}type") == "page":
            return True
    if paragraph._p.find(f".//{xml_ns}lastRenderedPageBreak") is not None:
        return True
    p_pr = getattr(paragraph._p, "pPr", None)
    if p_pr is not None and p_pr.find(f"{xml_ns}pageBreakBefore") is not None:
        return True
    return False


def _parse_docx(
    path: Path,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    from docx import Document  # noqa: PLC0415
    from docx.oxml.table import CT_Tbl  # noqa: PLC0415
    from docx.oxml.text.paragraph import CT_P  # noqa: PLC0415
    from docx.table import Table  # noqa: PLC0415
    from docx.text.paragraph import Paragraph  # noqa: PLC0415

    fallback_stem = (title_hint or "").strip() or path.stem
    doc = Document(str(path))
    body_children = list(doc.element.body.iterchildren())
    total_elems = max(1, len(body_children))
    if emit_progress is not None:
        emit_progress("parse", 0, total_elems)

    doc_title = (doc.core_properties.title or "").strip() or fallback_stem
    flat_items: list[tuple[int, str, int, int, list[dict[str, Any]]]] = []
    cur_level = 1
    cur_title = doc_title
    cur_page_start = 1
    cur_blocks: list[dict[str, Any]] = []
    has_active_section = False
    current_page = 1
    chars_on_page = 0

    def flush_current() -> None:
        if has_active_section or cur_blocks:
            flat_items.append((cur_level, cur_title, cur_page_start, current_page, list(cur_blocks)))
            cur_blocks.clear()

    for idx, child in enumerate(body_children, start=1):
        if isinstance(child, CT_P):
            para = Paragraph(child, doc)
            if _docx_has_page_break(para) and chars_on_page > 0:
                current_page += 1
                chars_on_page = 0
            text = para.text.strip()
            if text:
                lvl = _docx_heading_level(para)
                if lvl is not None:
                    flush_current()
                    cur_level = lvl
                    cur_title = text
                    cur_page_start = current_page
                    has_active_section = True
                else:
                    cur_blocks.append(_make_block("text", current_page, text=text, source="native"))
                    has_active_section = True
                chars_on_page += len(text)
                if chars_on_page >= 1800:
                    current_page += 1
                    chars_on_page = 0
        elif isinstance(child, CT_Tbl):
            tbl = Table(child, doc)
            rows = [[cell.text.strip() for cell in row.cells] for row in tbl.rows]
            md_tbl = _rows_to_markdown_table(rows)
            if md_tbl:
                cur_blocks.append(_make_block("table", current_page, text=md_tbl, source="native"))
                has_active_section = True
                chars_on_page += len(md_tbl)

        if emit_progress is not None and (idx % 20 == 0 or idx == total_elems):
            emit_progress("parse", idx, total_elems)

    if not body_children and emit_progress is not None:
        emit_progress("parse", 1, 1)

    flush_current()
    sections = _build_nested_sections(flat_items, doc_title)
    full_text = _gather_text_from_sections(sections)
    return {
        "title": doc_title,
        "kind": "docx",
        "lang": detect_lang(full_text),
        "page_count": max(1, current_page),
        "sections": sections,
        "warnings": [],
    }


# ---------------------------------------------------------------------------
# EPUB Parser (ebooklib + BeautifulSoup)
# ---------------------------------------------------------------------------

def _parse_epub(
    path: Path,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    import ebooklib  # noqa: PLC0415
    from bs4 import BeautifulSoup  # noqa: PLC0415
    from ebooklib import epub  # noqa: PLC0415

    fallback_stem = (title_hint or "").strip() or path.stem
    book = epub.read_epub(str(path), options={"ignore_ncx": False})
    title_meta = book.get_metadata("DC", "title")
    doc_title = title_meta[0][0].strip() if title_meta and title_meta[0][0] else fallback_stem

    items_by_id = {item.get_id(): item for item in book.get_items_of_type(ebooklib.ITEM_DOCUMENT)}
    spine_items: list[Any] = []
    for spine_entry in book.spine:
        item_id = spine_entry[0] if isinstance(spine_entry, tuple) else spine_entry
        item = items_by_id.get(item_id)
        if item is not None:
            spine_items.append(item)
    if not spine_items:
        spine_items = list(items_by_id.values())

    total = max(1, len(spine_items))
    if emit_progress is not None:
        emit_progress("parse", 0, total)

    sections: list[dict[str, Any]] = []
    for page_idx, item in enumerate(spine_items, start=1):
        raw_html = item.get_content().decode("utf-8", errors="replace")
        soup = BeautifulSoup(raw_html, "html.parser")

        for tag in soup(["script", "style"]):
            tag.decompose()

        heading_tag = soup.find(["h1", "h2", "h3"])
        sec_title = heading_tag.get_text(" ", strip=True) if heading_tag else f"Chapter {page_idx}"
        if not sec_title:
            sec_title = f"Chapter {page_idx}"

        blocks: list[dict[str, Any]] = []
        body = soup.body or soup
        text_chunks: list[str] = []
        for elem in body.find_all(["h1", "h2", "h3", "h4", "p", "li", "blockquote", "pre", "table"]):
            if elem.name == "table":
                if text_chunks:
                    blocks.append(
                        _make_block("text", page_idx, text="\n\n".join(text_chunks), source="native")
                    )
                    text_chunks.clear()
                rows = [
                    [td.get_text(" ", strip=True) for td in tr.find_all(["th", "td"])]
                    for tr in elem.find_all("tr")
                ]
                rows = [r for r in rows if r]
                md_tbl = _rows_to_markdown_table(rows)
                if md_tbl:
                    blocks.append(_make_block("table", page_idx, text=md_tbl, source="native"))
            elif elem.find_parent(["table", "li", "blockquote", "pre", "h1", "h2", "h3", "h4"]) is None:
                txt = elem.get_text(" ", strip=True)
                if txt:
                    text_chunks.append(txt)

        if text_chunks:
            blocks.append(_make_block("text", page_idx, text="\n\n".join(text_chunks), source="native"))

        if not blocks:
            fallback_txt = body.get_text("\n", strip=True)
            if fallback_txt:
                blocks.append(_make_block("text", page_idx, text=fallback_txt, source="native"))

        if blocks:
            sections.append(_make_section(sec_title, 1, page_idx, page_idx, blocks=blocks))

        if emit_progress is not None:
            emit_progress("parse", page_idx, total)

    if not spine_items and emit_progress is not None:
        emit_progress("parse", 1, 1)

    if not sections:
        sections = [_make_section(doc_title, 1, 1, 1, blocks=[])]

    full_text = _gather_text_from_sections(sections)
    return {
        "title": doc_title,
        "kind": "epub",
        "lang": detect_lang(full_text),
        "page_count": max(1, len(sections)),
        "sections": sections,
        "warnings": [],
    }


# ---------------------------------------------------------------------------
# Markdown Parser (markdown-it-py)
# ---------------------------------------------------------------------------

def _read_text_with_fallback(path: Path) -> str:
    raw = path.read_bytes()
    for enc in ("utf-8-sig", "utf-8", "gb18030", "latin-1"):
        try:
            return raw.decode(enc)
        except UnicodeDecodeError:
            continue
    return raw.decode("utf-8", errors="replace")


@functools.lru_cache(maxsize=1)
def _get_markdown_parser() -> Any:
    from markdown_it import MarkdownIt  # noqa: PLC0415

    return MarkdownIt("commonmark").enable("table")


def _parse_md(
    path: Path,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    fallback_stem = (title_hint or "").strip() or path.stem
    content = _read_text_with_fallback(path)
    lines = content.splitlines()
    if emit_progress is not None:
        emit_progress("parse", 0, 1)

    md = _get_markdown_parser()
    tokens = md.parse(content)

    flat_items: list[tuple[int, str, int, int, list[dict[str, Any]]]] = []
    cur_level = 1
    cur_title = fallback_stem
    cur_page_start = 1
    cur_blocks: list[dict[str, Any]] = []
    has_active_section = False
    chars_seen = 0

    def page_for_offset(char_count: int) -> int:
        return max(1, (char_count // 2000) + 1)

    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if tok.type == "heading_open":
            lvl = int(tok.tag[1]) if len(tok.tag) == 2 and tok.tag[1].isdigit() else 1
            heading_txt = ""
            if i + 1 < len(tokens) and tokens[i + 1].type == "inline":
                heading_txt = tokens[i + 1].content.strip()
            if cur_blocks or has_active_section:
                end_pg = page_for_offset(chars_seen)
                flat_items.append((cur_level, cur_title, cur_page_start, end_pg, list(cur_blocks)))
                cur_blocks.clear()
            cur_level = lvl
            cur_title = heading_txt or fallback_stem
            cur_page_start = page_for_offset(chars_seen)
            has_active_section = True
            chars_seen += len(heading_txt)
            i += 3
            continue

        if tok.type == "table_open":
            table_rows: list[list[str]] = []
            current_row: list[str] = []
            j = i + 1
            while j < len(tokens) and tokens[j].type != "table_close":
                sub = tokens[j]
                if sub.type == "tr_open":
                    current_row = []
                elif sub.type == "tr_close":
                    table_rows.append(current_row)
                elif sub.type == "inline":
                    current_row.append(sub.content.strip())
                j += 1
            md_tbl = _rows_to_markdown_table(table_rows)
            if md_tbl:
                pg = page_for_offset(chars_seen)
                cur_blocks.append(_make_block("table", pg, text=md_tbl, source="native"))
                has_active_section = True
                chars_seen += len(md_tbl)
            i = j + 1
            continue

        if tok.type in ("fence", "code_block"):
            code_txt = tok.content.rstrip()
            if code_txt:
                pg = page_for_offset(chars_seen)
                cur_blocks.append(_make_block("text", pg, text=code_txt, source="native"))
                has_active_section = True
                chars_seen += len(code_txt)
            i += 1
            continue

        if tok.type in ("paragraph_open", "blockquote_open", "bullet_list_open", "ordered_list_open"):
            open_type = tok.type
            close_type = open_type.replace("_open", "_close")
            start_line, end_line = tok.map if tok.map else (None, None)
            depth = 1
            j = i + 1
            inline_texts: list[str] = []
            while j < len(tokens) and depth > 0:
                sub_type = tokens[j].type
                if sub_type == open_type:
                    depth += 1
                elif sub_type == close_type:
                    depth -= 1
                    if depth == 0:
                        break
                elif sub_type == "inline" and tokens[j].content.strip():
                    inline_texts.append(tokens[j].content.strip())
                j += 1
            if start_line is not None and end_line is not None and end_line <= len(lines):
                chunk_txt = "\n".join(lines[start_line:end_line]).strip()
            else:
                chunk_txt = "\n".join(inline_texts).strip()
            if chunk_txt:
                pg = page_for_offset(chars_seen)
                cur_blocks.append(_make_block("text", pg, text=chunk_txt, source="native"))
                has_active_section = True
                chars_seen += len(chunk_txt)
            i = j + 1
            continue

        i += 1

    end_pg = page_for_offset(chars_seen)
    if cur_blocks or has_active_section or not flat_items:
        flat_items.append((cur_level, cur_title, cur_page_start, end_pg, list(cur_blocks)))

    sections = _build_nested_sections(flat_items, fallback_stem)
    doc_title = sections[0]["title"] if sections else fallback_stem
    if emit_progress is not None:
        emit_progress("parse", 1, 1)

    full_text = _gather_text_from_sections(sections)
    return {
        "title": doc_title,
        "kind": "md",
        "lang": detect_lang(full_text),
        "page_count": max(1, end_pg),
        "sections": sections,
        "warnings": [],
    }


# ---------------------------------------------------------------------------
# TXT Parser (heading & blank-line heuristics)
# ---------------------------------------------------------------------------

_TXT_HEADING_RE = re.compile(
    r"^(#{1,6}\s+.+|第[一二三四五六七八九十百千0-9]+[章节回部篇]\s*.*|Chapter\s+\d+.*|\d+(?:\.\d+)*\.?\s+\S.*)$",
    re.IGNORECASE,
)


def _parse_txt(
    path: Path,
    emit_progress: ProgressFn | None,
    *,
    title_hint: str | None = None,
) -> dict[str, Any]:
    fallback_stem = (title_hint or "").strip() or path.stem
    content = _read_text_with_fallback(path)
    if emit_progress is not None:
        emit_progress("parse", 0, 1)

    paragraphs = [p.strip() for p in re.split(r"\r?\n\s*\r?\n", content) if p.strip()]
    flat_items: list[tuple[int, str, int, int, list[dict[str, Any]]]] = []
    cur_title = fallback_stem
    cur_page_start = 1
    cur_blocks: list[dict[str, Any]] = []
    has_active_section = False
    chars_seen = 0

    def page_for_offset(char_count: int) -> int:
        return max(1, (char_count // 2000) + 1)

    for para in paragraphs:
        first_line = para.splitlines()[0].strip()
        rest_lines = "\n".join(para.splitlines()[1:]).strip()
        is_heading = (
            len(para.splitlines()) == 1
            and len(first_line) <= 100
            and bool(_TXT_HEADING_RE.match(first_line))
        ) or (
            len(first_line) <= 80
            and bool(_TXT_HEADING_RE.match(first_line))
            and not first_line.endswith((".", "。", "!", "！", "?", "？", ";", "；"))
        )

        if is_heading:
            if cur_blocks or has_active_section:
                flat_items.append(
                    (1, cur_title, cur_page_start, page_for_offset(chars_seen), list(cur_blocks))
                )
                cur_blocks.clear()
            cur_title = first_line.lstrip("#").strip() or fallback_stem
            cur_page_start = page_for_offset(chars_seen)
            has_active_section = True
            chars_seen += len(first_line)
            if rest_lines:
                pg = page_for_offset(chars_seen)
                cur_blocks.append(_make_block("text", pg, text=rest_lines, source="native"))
                chars_seen += len(rest_lines)
        else:
            pg = page_for_offset(chars_seen)
            cur_blocks.append(_make_block("text", pg, text=para, source="native"))
            has_active_section = True
            chars_seen += len(para)

    end_pg = page_for_offset(chars_seen)
    if cur_blocks or has_active_section or not flat_items:
        flat_items.append((1, cur_title, cur_page_start, end_pg, list(cur_blocks)))

    sections = _build_nested_sections(flat_items, fallback_stem)
    doc_title = sections[0]["title"] if sections else fallback_stem
    if emit_progress is not None:
        emit_progress("parse", 1, 1)

    full_text = _gather_text_from_sections(sections)
    return {
        "title": doc_title,
        "kind": "txt",
        "lang": detect_lang(full_text),
        "page_count": max(1, end_pg),
        "sections": sections,
        "warnings": [],
    }


# ---------------------------------------------------------------------------
# Legacy .ppt / .doc conversion + Unified Dispatcher
# ---------------------------------------------------------------------------

def _convert_legacy_with_soffice(path: Path, target_ext: str, tmp_dir: Path) -> Path:
    soffice = find_soffice()
    if soffice is None:
        raise RpcException(
            -32010,
            f"LibreOffice (soffice) is required to parse legacy .{path.suffix.lstrip('.')} files.",
            {"error_code": "legacy_format_needs_libreoffice"},
        )

    try:
        proc = _run_soffice_subprocess(
            [
                soffice,
                "--headless",
                "--convert-to",
                target_ext,
                "--outdir",
                str(tmp_dir),
                str(path),
            ],
            timeout=120.0,
        )
    except RpcException:
        raise
    except Exception as exc:  # noqa: BLE001
        raise RpcException(
            -32015,
            f"LibreOffice conversion failed: {exc}",
            {"error_code": "parse_failed"},
        ) from exc

    if proc.returncode != 0:
        raise RpcException(
            -32015,
            f"LibreOffice exited with code {proc.returncode}: {proc.stderr.strip()}",
            {"error_code": "parse_failed"},
        )

    converted = list(tmp_dir.glob(f"*.{target_ext}"))
    if not converted:
        raise RpcException(
            -32015,
            f"LibreOffice did not produce a .{target_ext} output file",
            {"error_code": "parse_failed"},
        )
    return converted[0]


def parse_document(
    path: str | Path,
    *,
    kind: str | None = None,
    ocr: str = "auto",
    render_slides: bool = False,
    slides_out_dir: str | Path | None = None,
    images_out_dir: str | Path | None = None,
    title_hint: str | None = None,
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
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
        raise RpcException(-32602, "Invalid params: 'ocr' must be 'auto', 'force', or 'off'")

    slides_dir = Path(slides_out_dir).expanduser() if slides_out_dir else None
    images_dir = Path(images_out_dir).expanduser() if images_out_dir else None
    resolved_title_hint = (title_hint or "").strip() or None

    file_sha256 = _sha256_file(file_path)
    slides_dir_key = (
        str(slides_dir.resolve())
        if (slides_dir is not None and render_slides and resolved_kind in ("pptx", "ppt"))
        else None
    )
    images_dir_key = (
        str(images_dir.resolve())
        if (images_dir is not None and resolved_kind in ("pdf", "pptx", "ppt"))
        else None
    )
    cache_key: tuple[Any, ...] = (
        file_sha256,
        resolved_kind,
        ocr,
        bool(render_slides),
        resolved_title_hint,
        slides_dir_key,
        images_dir_key,
    )

    cached_hit: dict[str, Any] | None = None
    with _parse_cache_lock:
        maybe_cached = _PARSE_CACHE.get(cache_key)
        if maybe_cached is not None:
            if _cached_doctree_outputs_exist(maybe_cached):
                _PARSE_CACHE.move_to_end(cache_key)
                cached_hit = copy.deepcopy(maybe_cached)
            else:
                del _PARSE_CACHE[cache_key]

    if cached_hit is not None:
        if emit_progress is not None:
            page_total = max(1, int(cached_hit.get("page_count", 1)))
            emit_progress("parse", 0, page_total)
            emit_progress("parse", page_total, page_total)
        return cached_hit

    def _store_and_return(result_doctree: dict[str, Any]) -> dict[str, Any]:
        with _parse_cache_lock:
            _PARSE_CACHE[cache_key] = copy.deepcopy(result_doctree)
            _PARSE_CACHE.move_to_end(cache_key)
            while len(_PARSE_CACHE) > PARSE_CACHE_MAX_ENTRIES:
                _PARSE_CACHE.popitem(last=False)
        return result_doctree

    if resolved_kind in ("ppt", "doc"):
        target_ext = "pptx" if resolved_kind == "ppt" else "docx"
        with tempfile.TemporaryDirectory(prefix="ks_legacy_conv_") as tmp:
            converted_path = _convert_legacy_with_soffice(file_path, target_ext, Path(tmp))
            doctree = parse_document(
                converted_path,
                kind=target_ext,
                ocr=ocr,
                render_slides=render_slides,
                slides_out_dir=slides_dir,
                images_out_dir=images_dir,
                title_hint=resolved_title_hint or file_path.stem,
                emit_progress=emit_progress,
            )
            doctree["warnings"] = list(doctree.get("warnings", [])) + [
                f"converted_from_legacy_{resolved_kind}"
            ]
            return _store_and_return(doctree)

    try:
        if resolved_kind == "pdf":
            return _store_and_return(
                _parse_pdf(
                    file_path,
                    ocr,
                    images_dir,
                    emit_progress,
                    title_hint=resolved_title_hint,
                )
            )
        if resolved_kind == "pptx":
            return _store_and_return(
                _parse_pptx(
                    file_path,
                    render_slides,
                    slides_dir,
                    images_dir,
                    emit_progress,
                    title_hint=resolved_title_hint,
                )
            )
        if resolved_kind == "docx":
            return _store_and_return(
                _parse_docx(file_path, emit_progress, title_hint=resolved_title_hint)
            )
        if resolved_kind == "epub":
            return _store_and_return(
                _parse_epub(file_path, emit_progress, title_hint=resolved_title_hint)
            )
        if resolved_kind == "md":
            return _store_and_return(
                _parse_md(file_path, emit_progress, title_hint=resolved_title_hint)
            )
        if resolved_kind == "txt":
            return _store_and_return(
                _parse_txt(file_path, emit_progress, title_hint=resolved_title_hint)
            )
    except RpcException:
        raise
    except Exception as exc:  # noqa: BLE001
        raise RpcException(
            -32015,
            f"Failed to parse {resolved_kind} document '{file_path.name}': {exc}",
            {"error_code": "parse_failed"},
        ) from exc

    raise RpcException(
        -32014,
        f"Unsupported file format: {resolved_kind}",
        {"error_code": "unsupported_format"},
    )


def handle_parse(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    raw_path = params.get("path")
    if not isinstance(raw_path, str) or not raw_path.strip():
        raise RpcException(-32602, "Invalid params: 'path' must be a non-empty string")

    kind = params.get("kind")
    if kind is not None and not isinstance(kind, str):
        raise RpcException(-32602, "Invalid params: 'kind' must be a string")

    ocr = params.get("ocr", "auto")
    if not isinstance(ocr, str):
        raise RpcException(-32602, "Invalid params: 'ocr' must be a string")

    render_slides = bool(params.get("render_slides", False))
    slides_out_dir = params.get("slides_out_dir")
    if slides_out_dir is not None and not isinstance(slides_out_dir, str):
        raise RpcException(-32602, "Invalid params: 'slides_out_dir' must be a string")

    images_out_dir = params.get("images_out_dir")
    if images_out_dir is not None and not isinstance(images_out_dir, str):
        raise RpcException(-32602, "Invalid params: 'images_out_dir' must be a string")

    title_hint = params.get("title_hint")
    if title_hint is not None and not isinstance(title_hint, str):
        raise RpcException(-32602, "Invalid params: 'title_hint' must be a string")

    doctree = parse_document(
        raw_path,
        kind=kind,
        ocr=ocr,
        render_slides=render_slides,
        slides_out_dir=slides_out_dir,
        images_out_dir=images_out_dir,
        title_hint=title_hint,
        emit_progress=emit_progress,
    )
    return {"doctree": doctree}


def prepare_vision_image(path: str | Path, max_dim: int = 1280) -> dict[str, Any]:
    import base64  # noqa: PLC0415
    from PIL import Image, ImageOps  # noqa: PLC0415

    img_path = Path(path).expanduser()
    if not img_path.is_file():
        raise RpcException(
            -32011,
            f"Image file not found: {img_path}",
            {"error_code": "file_not_found"},
        )

    raw_bytes = img_path.read_bytes()
    content_sha256 = hashlib.sha256(raw_bytes).hexdigest()
    vision_key = (content_sha256, int(max_dim))
    with _vision_cache_lock:
        cached_vision = _VISION_IMAGE_CACHE.get(vision_key)
        if cached_vision is not None:
            _VISION_IMAGE_CACHE.move_to_end(vision_key)
            return copy.deepcopy(cached_vision)

    def _cache_vision(payload: dict[str, Any]) -> dict[str, Any]:
        with _vision_cache_lock:
            _VISION_IMAGE_CACHE[vision_key] = copy.deepcopy(payload)
            _VISION_IMAGE_CACHE.move_to_end(vision_key)
            while len(_VISION_IMAGE_CACHE) > VISION_CACHE_MAX_ENTRIES:
                _VISION_IMAGE_CACHE.popitem(last=False)
        return payload

    ext = img_path.suffix.lstrip(".").lower() or "png"
    mime_map = {
        "jpg": "image/jpeg",
        "jpeg": "image/jpeg",
        "webp": "image/webp",
        "gif": "image/gif",
        "png": "image/png",
    }
    orig_mime = mime_map.get(ext, "image/png")

    try:
        with Image.open(io.BytesIO(raw_bytes)) as opened:
            img = ImageOps.exif_transpose(opened)
            w, h = img.size
            if max(w, h) <= max_dim and len(raw_bytes) <= 250_000:
                return _cache_vision(
                    {
                        "data_base64": base64.b64encode(raw_bytes).decode("ascii"),
                        "mime": orig_mime,
                        "width": w,
                        "height": h,
                        "downscaled": False,
                    }
                )
            img.thumbnail((max_dim, max_dim))
            new_w, new_h = img.size
            rgb = img.convert("RGB")
            buf = io.BytesIO()
            rgb.save(buf, format="JPEG", quality=84, optimize=True)
            resized = buf.getvalue()
            if len(resized) < len(raw_bytes) or max(w, h) > max_dim:
                return _cache_vision(
                    {
                        "data_base64": base64.b64encode(resized).decode("ascii"),
                        "mime": "image/jpeg",
                        "width": new_w,
                        "height": new_h,
                        "downscaled": True,
                    }
                )
            return _cache_vision(
                {
                    "data_base64": base64.b64encode(raw_bytes).decode("ascii"),
                    "mime": orig_mime,
                    "width": w,
                    "height": h,
                    "downscaled": False,
                }
            )
    except Exception:  # noqa: BLE001
        return _cache_vision(
            {
                "data_base64": base64.b64encode(raw_bytes).decode("ascii"),
                "mime": orig_mime,
                "width": 0,
                "height": 0,
                "downscaled": False,
            }
        )


def handle_prepare_image(params: dict[str, Any]) -> dict[str, Any]:
    raw_path = params.get("path")
    if not isinstance(raw_path, str) or not raw_path.strip():
        raise RpcException(-32602, "Invalid params: 'path' must be a non-empty string")

    max_dim_raw = params.get("max_dim", 1280)
    if (
        max_dim_raw is None
        or isinstance(max_dim_raw, bool)
        or not isinstance(max_dim_raw, int)
        or max_dim_raw < 64
    ):
        raise RpcException(-32602, "Invalid params: 'max_dim' must be an integer >= 64")

    return prepare_vision_image(raw_path, max_dim=max_dim_raw)
