from __future__ import annotations

from collections import OrderedDict
import copy
import functools
import gc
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

from ks_sidecar.memory import touch_activity, trim_process_memory
from ks_sidecar.rpc import ProgressFn, RpcException

logger = logging.getLogger(__name__)

PARSE_CACHE_MAX_ENTRIES = 64
PARSE_CACHE_MAX_BYTES = 16 * 1024 * 1024
VISION_CACHE_MAX_ENTRIES = 128
VISION_CACHE_MAX_BYTES = 16 * 1024 * 1024

_parse_cache_lock = threading.Lock()
_PARSE_CACHE: OrderedDict[tuple[Any, ...], dict[str, Any]] = OrderedDict()
_PARSE_CACHE_SIZES: dict[tuple[Any, ...], int] = {}
_PARSE_CACHE_TOTAL_BYTES = 0

_vision_cache_lock = threading.Lock()
_VISION_IMAGE_CACHE: OrderedDict[tuple[str, int], dict[str, Any]] = OrderedDict()
_VISION_CACHE_SIZES: dict[tuple[str, int], int] = {}
_VISION_CACHE_TOTAL_BYTES = 0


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
    """Clear the LRU SHA-256 content-hash document parse cache."""
    global _PARSE_CACHE_TOTAL_BYTES
    with _parse_cache_lock:
        _PARSE_CACHE.clear()
        _PARSE_CACHE_SIZES.clear()
        _PARSE_CACHE_TOTAL_BYTES = 0


def clear_vision_cache() -> None:
    """Clear the LRU SHA-256 content-hash vision image preparation cache."""
    global _VISION_CACHE_TOTAL_BYTES
    with _vision_cache_lock:
        _VISION_IMAGE_CACHE.clear()
        _VISION_CACHE_SIZES.clear()
        _VISION_CACHE_TOTAL_BYTES = 0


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

SAFE_IMAGE_EXTENSIONS: frozenset[str] = frozenset(
    {"png", "jpg", "jpeg", "webp", "gif", "bmp"}
)
_PIL_FORMAT_TO_SAFE_EXT: dict[str, str] = {
    "PNG": "png",
    "JPEG": "jpg",
    "WEBP": "webp",
    "GIF": "gif",
    "BMP": "bmp",
}
_MIME_TO_SAFE_EXT: dict[str, str] = {
    "image/png": "png",
    "image/jpeg": "jpg",
    "image/jpg": "jpg",
    "image/webp": "webp",
    "image/gif": "gif",
    "image/bmp": "bmp",
    "image/x-ms-bmp": "bmp",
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
    isolate_profile: bool = False,
) -> subprocess.CompletedProcess[str]:
    use_profile = isolate_profile or (
        bool(cmd)
        and any(k in Path(cmd[0]).name.lower() for k in ("soffice", "libreoffice"))
        and not any(arg.startswith("-env:UserInstallation=") for arg in cmd[1:])
    )
    profile_dir: Path | None = None
    effective_cmd = list(cmd)
    if use_profile and effective_cmd:
        profile_dir = Path(tempfile.mkdtemp(prefix="ks_lo_profile_"))
        profile_uri = profile_dir.resolve().as_uri()
        effective_cmd = [
            effective_cmd[0],
            f"-env:UserInstallation={profile_uri}",
            *effective_cmd[1:],
        ]

    popen_kwargs: dict[str, Any] = {}
    if os.name == "nt":
        popen_kwargs["creationflags"] = (
            subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP
        )
    else:
        popen_kwargs["start_new_session"] = True

    try:
        proc = subprocess.Popen(
            effective_cmd,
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
            args=effective_cmd,
            returncode=proc.returncode if proc.returncode is not None else -1,
            stdout=stdout or "",
            stderr=stderr or "",
        )
    finally:
        if profile_dir is not None:
            shutil.rmtree(profile_dir, ignore_errors=True)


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
# PDF Parser (PyMuPDF + two-column layout + booktabs tables + RapidOCR)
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
_TEXT_CONTROL_STRIP_RE = re.compile(
    r"[\ufffd\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f\u200b-\u200f\u202a-\u202e\u2060-\u206f]"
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
    # Real European languages have single accented letters surrounded by ASCII, not multi-char Latin-1 runs.
    ext_latin = sum(1 for ch in cleaned_non_ws if 0x00A1 <= ord(ch) <= 0x00FF)
    ext_clusters = _EXT_LATIN_MOJIBAKE_CLUSTER_RE.findall(cleaned_non_ws)
    cjk_count = sum(1 for ch in cleaned_non_ws if "\u4e00" <= ch <= "\u9fff")
    if ext_latin >= 8 and (ext_latin / len(cleaned_non_ws)) >= 0.15:
        if len(ext_clusters) >= 3 or (cjk_count == 0 and sum(len(c) for c in ext_clusters) >= 6):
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

    # Promote isolated centered single-line header/page-number blocks strictly above/below columns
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


def _extract_pdf_page_markdown_from_dict(text_dict: dict[str, Any]) -> tuple[str, str]:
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
                t = _clean_pdf_span_text(str(span.get("text", "")))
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

        # Merge nearly co-linear horizontal rule segments and cluster >= 3 aligned rules (booktabs)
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
                    # Duplicate double-rule (e.g. \hline\hline) at same y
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
    if avg_len > 80.0:
        return False
    return True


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


def _extract_pdf_page_tables(page: Any, page_num: int) -> list[dict[str, Any]]:
    import pymupdf  # noqa: PLC0415

    has_grid, booktabs_rects = _inspect_pdf_table_candidates(page)
    if not has_grid and not booktabs_rects:
        return []

    blocks: list[dict[str, Any]] = []
    seen_bboxes: list[list[float]] = []

    if has_grid:
        try:
            finder = page.find_tables(strategy="lines_strict")
            tables = getattr(finder, "tables", None) or []
            for tbl in tables:
                raw_rows = tbl.extract() or []
                clean_rows = [
                    [str(cell or "").strip() for cell in row] for row in raw_rows if row
                ]
                clean_rows = [r for r in clean_rows if any(r)]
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
                raw_rows = tbl.extract() or []
                clean_rows = [
                    [str(cell or "").strip() for cell in row] for row in raw_rows if row
                ]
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
    if data.startswith(b"BM"):
        return True
    return False


def _sanitize_extracted_image(
    img_bytes: bytes,
    raw_ext: str | None,
    max_dim: int = 1280,
) -> tuple[bytes, str] | None:
    """Enforce strict safe image extension whitelist and transcode/reject non-whitelisted formats."""
    if not img_bytes:
        return None
    clean_ext = re.sub(r"[^a-z0-9]", "", (raw_ext or "").strip().lstrip(".").lower())
    if clean_ext in SAFE_IMAGE_EXTENSIONS and _has_safe_raster_magic(img_bytes):
        out_bytes, out_ext = _maybe_downscale_image_bytes(img_bytes, clean_ext, max_dim=max_dim)
        if out_ext in SAFE_IMAGE_EXTENSIONS:
            return out_bytes, out_ext

    try:
        from PIL import Image  # noqa: PLC0415

        with Image.open(io.BytesIO(img_bytes)) as img:
            fmt = str(img.format or "").upper()
            mapped = _PIL_FORMAT_TO_SAFE_EXT.get(fmt)
            if mapped is not None:
                out_bytes, out_ext = _maybe_downscale_image_bytes(
                    img_bytes, mapped, max_dim=max_dim
                )
                return out_bytes, (out_ext if out_ext in SAFE_IMAGE_EXTENSIONS else mapped)
            img.thumbnail((max_dim, max_dim))
            out_img = img if img.mode in ("RGB", "RGBA", "L") else img.convert("RGBA")
            buf = io.BytesIO()
            out_img.save(buf, format="PNG")
            return buf.getvalue(), "png"
    except Exception:  # noqa: BLE001
        return None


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
        garbled_warned = False
        for i in range(page_count):
            page_num = i + 1
            page = doc[i]
            blocks: list[dict[str, Any]] = []

            text_dict: dict[str, Any] | None = None
            raw_native_text = ""
            native_md = ""
            native_plain = ""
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
                native_md, native_plain = _extract_pdf_page_markdown_from_dict(text_dict)
            except Exception as exc:  # noqa: BLE001
                logger.debug("Single-pass PDF dict extraction failed on page %d: %s", page_num, exc)

            if not native_md:
                raw_fallback = page.get_text("text")
                if not raw_native_text:
                    raw_native_text = raw_fallback
                native_plain = _clean_pdf_span_text(raw_fallback)
                native_md = native_plain

            native_garbled = _is_garbled_pdf_text(raw_native_text, native_plain)
            native_block_idx: int | None = None
            if native_md:
                native_block_idx = len(blocks)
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

            page_ocr_text: str | None = None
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
                    has_ocr_content = bool(ocr_blocks) or bool(ocr_res.get("text"))
                    # When native text layer was garbled (broken PDF CMap) or near-empty,
                    # replace it with clean OCR text instead of keeping garbage alongside OCR.
                    if has_ocr_content and native_block_idx is not None and (
                        native_garbled or len(native_plain) < 30
                    ):
                        blocks.pop(native_block_idx)
                        native_block_idx = None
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
                finally:
                    del rgb, arr, pix

            page_blocks[page_num] = blocks
            page_headings[page_num] = _infer_pdf_heading_on_page(
                page,
                f"Page {page_num}",
                ocr_text=page_ocr_text,
                text_dict=None if native_garbled else text_dict,
            )
            del text_dict
            if page_num % 25 == 0:
                gc.collect()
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
    if page_count >= 20:
        trim_process_memory()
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
    *,
    visible_slide_indices: list[int] | None = None,
) -> dict[int, Path] | None:
    import pymupdf  # noqa: PLC0415

    with tempfile.TemporaryDirectory(prefix="ks_soffice_pdf_") as tmp:
        tmp_dir = Path(tmp)
        proc = _run_soffice_subprocess(
            [soffice, "--headless", "--convert-to", "pdf", "--outdir", str(tmp_dir), str(pptx_path)],
            timeout=120.0,
            isolate_profile=True,
        )
        if proc.returncode != 0:
            return None
        pdf_candidates = list(tmp_dir.glob("*.pdf"))
        if not pdf_candidates:
            return None
        slides_dir.mkdir(parents=True, exist_ok=True)
        rendered: dict[int, Path] = {}
        with pymupdf.open(str(pdf_candidates[0])) as pdf_doc:
            pdf_pages = len(pdf_doc)
            if pdf_pages == 0:
                return None
            if pdf_pages == expected_slides:
                target_indices = list(range(1, expected_slides + 1))
            elif visible_slide_indices and pdf_pages == len(visible_slide_indices):
                target_indices = list(visible_slide_indices)
            elif pdf_pages <= expected_slides:
                target_indices = list(range(1, pdf_pages + 1))
            elif pdf_pages <= expected_slides + max(2, expected_slides // 2):
                target_indices = list(range(1, expected_slides + 1))
            else:
                return None

            for page_zero_idx, slide_num in enumerate(target_indices):
                out_png = slides_dir / f"slide_{slide_num}.png"
                pdf_doc[page_zero_idx].get_pixmap(dpi=150).save(str(out_png))
                rendered[slide_num] = out_png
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
    owned_temp_slides_dir: Path | None = None
    soffice_rendered: dict[int, Path] | None = None
    sections: list[dict[str, Any]] = []

    visible_slide_indices = [
        idx
        for idx, sld in enumerate(prs.slides, start=1)
        if str(sld._element.get("show", "1")).strip().lower() not in ("0", "false")
    ]

    try:
        if render_slides:
            if slides_out_dir is not None:
                slides_dir = slides_out_dir
            else:
                owned_temp_slides_dir = Path(tempfile.mkdtemp(prefix="ks_slides_"))
                slides_dir = owned_temp_slides_dir
            slides_dir.mkdir(parents=True, exist_ok=True)
            soffice = find_soffice()
            if soffice is not None and total_slides > 0:
                try:
                    soffice_rendered = _render_pptx_via_soffice(
                        path,
                        slides_dir,
                        total_slides,
                        soffice,
                        visible_slide_indices=visible_slide_indices,
                    )
                except Exception as exc:  # noqa: BLE001
                    logger.debug("soffice PPTX render failed, falling back to Pillow: %s", exc)
                    soffice_rendered = None

        if images_out_dir is not None:
            images_out_dir.mkdir(parents=True, exist_ok=True)

        used_pillow_fallback = False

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
                        target_dir = images_out_dir or (slides_dir / "_embedded" if slides_dir else None)
                        if target_dir is not None:
                            sanitized = _sanitize_extracted_image(image.blob, ext)
                            if sanitized is None:
                                continue
                            out_bytes, out_ext = sanitized
                            img_counter += 1
                            target_dir.mkdir(parents=True, exist_ok=True)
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
                if soffice_rendered is not None and idx in soffice_rendered:
                    slide_png = soffice_rendered[idx]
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

                if owned_temp_slides_dir is None:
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
    finally:
        if owned_temp_slides_dir is not None:
            shutil.rmtree(owned_temp_slides_dir, ignore_errors=True)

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


def _extract_docx_element_rids(xml_elem: Any) -> list[str]:
    rel_ns = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
    blip_tag = "{http://schemas.openxmlformats.org/drawingml/2006/main}blip"
    rids: list[str] = []
    for node in xml_elem.iter():
        if node.tag == blip_tag:
            rid = node.get(f"{rel_ns}embed") or node.get(f"{rel_ns}link")
            if rid:
                rids.append(str(rid))
        elif str(node.tag).endswith("imagedata"):
            rid = node.get(f"{rel_ns}id")
            if rid:
                rids.append(str(rid))
    return rids


def _parse_docx(
    path: Path,
    emit_progress: ProgressFn | None,
    *,
    images_out_dir: Path | None = None,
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

    if images_out_dir is not None:
        images_out_dir.mkdir(parents=True, exist_ok=True)

    related_parts = getattr(doc.part, "related_parts", {}) or {}
    img_counter = 0
    seen_img_hashes: set[str] = set()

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

    def extract_element_images(xml_elem: Any) -> None:
        nonlocal img_counter, has_active_section
        if images_out_dir is None:
            return
        for rid in _extract_docx_element_rids(xml_elem):
            part = related_parts.get(rid)
            if part is None:
                continue
            content_type = str(getattr(part, "content_type", "") or "").lower()
            blob = getattr(part, "blob", None)
            if not isinstance(blob, (bytes, bytearray)) or not blob:
                continue
            if content_type and not content_type.startswith("image/"):
                continue
            digest = hashlib.sha256(blob).hexdigest()
            if digest in seen_img_hashes:
                continue
            partname = str(getattr(part, "partname", "") or "")
            raw_ext = Path(partname).suffix.lstrip(".") or _MIME_TO_SAFE_EXT.get(content_type, "png")
            sanitized = _sanitize_extracted_image(bytes(blob), raw_ext)
            if sanitized is None:
                continue
            seen_img_hashes.add(digest)
            out_bytes, out_ext = sanitized
            img_counter += 1
            out_file = images_out_dir / f"docx_p{current_page}_img_{img_counter}.{out_ext}"
            out_file.write_bytes(out_bytes)
            cur_blocks.append(
                _make_block(
                    "image",
                    current_page,
                    source="native",
                    image_path=str(out_file),
                )
            )
            has_active_section = True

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
            extract_element_images(child)
        elif isinstance(child, CT_Tbl):
            tbl = Table(child, doc)
            rows = [[cell.text.strip() for cell in row.cells] for row in tbl.rows]
            md_tbl = _rows_to_markdown_table(rows)
            if md_tbl:
                cur_blocks.append(_make_block("table", current_page, text=md_tbl, source="native"))
                has_active_section = True
                chars_on_page += len(md_tbl)
            extract_element_images(child)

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
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")):
        try:
            return _TEXT_CONTROL_STRIP_RE.sub("", raw.decode("utf-16"))
        except UnicodeDecodeError:
            pass
    for enc in ("utf-8-sig", "utf-8", "gb18030", "latin-1"):
        try:
            return _TEXT_CONTROL_STRIP_RE.sub("", raw.decode(enc))
        except UnicodeDecodeError:
            continue
    return _TEXT_CONTROL_STRIP_RE.sub("", raw.decode("utf-8", errors="replace"))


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
            isolate_profile=True,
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
        raise RpcException(
            -32602,
            "Invalid params: 'ocr' must be 'auto', 'force', or 'off'",
            {"error_code": "invalid_input"},
        )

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
        if (images_dir is not None and resolved_kind in ("pdf", "pptx", "ppt", "docx", "doc"))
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

    def _has_degraded_ocr_warning(doctree: dict[str, Any]) -> bool:
        for warning in doctree.get("warnings", ()):
            if isinstance(warning, str) and (
                warning.startswith("ocr_skipped")
                or "ocr_skipped" in warning
                or "models not found" in warning.lower()
            ):
                return True
        return False

    cached_hit: dict[str, Any] | None = None
    with _parse_cache_lock:
        maybe_cached = _PARSE_CACHE.get(cache_key)
        if maybe_cached is not None:
            if not _has_degraded_ocr_warning(maybe_cached) and _cached_doctree_outputs_exist(
                maybe_cached
            ):
                _PARSE_CACHE.move_to_end(cache_key)
                cached_hit = copy.deepcopy(maybe_cached)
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
                _parse_docx(
                    file_path,
                    emit_progress,
                    images_out_dir=images_dir,
                    title_hint=resolved_title_hint,
                )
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
            touch_activity("caches")
            return copy.deepcopy(cached_vision)

    def _cache_vision(payload: dict[str, Any]) -> dict[str, Any]:
        global _VISION_CACHE_TOTAL_BYTES
        entry_bytes = len(str(payload.get("data_base64") or "")) + 256
        if entry_bytes <= VISION_CACHE_MAX_BYTES:
            with _vision_cache_lock:
                if vision_key in _VISION_IMAGE_CACHE:
                    _VISION_CACHE_TOTAL_BYTES = max(
                        0, _VISION_CACHE_TOTAL_BYTES - _VISION_CACHE_SIZES.pop(vision_key, 0)
                    )
                _VISION_IMAGE_CACHE[vision_key] = copy.deepcopy(payload)
                _VISION_CACHE_SIZES[vision_key] = entry_bytes
                _VISION_CACHE_TOTAL_BYTES += entry_bytes
                _VISION_IMAGE_CACHE.move_to_end(vision_key)
                while _VISION_IMAGE_CACHE and (
                    len(_VISION_IMAGE_CACHE) > VISION_CACHE_MAX_ENTRIES
                    or _VISION_CACHE_TOTAL_BYTES > VISION_CACHE_MAX_BYTES
                ):
                    evicted_key, _ = _VISION_IMAGE_CACHE.popitem(last=False)
                    _VISION_CACHE_TOTAL_BYTES = max(
                        0, _VISION_CACHE_TOTAL_BYTES - _VISION_CACHE_SIZES.pop(evicted_key, 0)
                    )
            touch_activity("caches")
        return payload

    ext = img_path.suffix.lstrip(".").lower() or "png"
    mime_map = {
        "jpg": "image/jpeg",
        "jpeg": "image/jpeg",
        "webp": "image/webp",
        "gif": "image/gif",
        "bmp": "image/bmp",
        "png": "image/png",
    }
    orig_mime = mime_map.get(ext, "image/png")

    def _encode_pil_image(pil_img: Any, target_ext: str) -> tuple[bytes, str]:
        if target_ext in ("jpg", "jpeg"):
            rgb_img = pil_img.convert("RGB")
            out_buf = io.BytesIO()
            rgb_img.save(out_buf, format="JPEG", quality=88, optimize=True)
            return out_buf.getvalue(), "image/jpeg"
        if target_ext == "webp":
            out_buf = io.BytesIO()
            pil_img.save(out_buf, format="WEBP", quality=88)
            return out_buf.getvalue(), "image/webp"
        if target_ext == "bmp":
            rgb_img = pil_img.convert("RGB")
            out_buf = io.BytesIO()
            rgb_img.save(out_buf, format="BMP")
            return out_buf.getvalue(), "image/bmp"
        out_img = pil_img if pil_img.mode in ("RGB", "RGBA", "L") else pil_img.convert("RGBA")
        out_buf = io.BytesIO()
        out_img.save(out_buf, format="PNG")
        return out_buf.getvalue(), "image/png"

    def _persist_transposed_to_disk(transposed_bytes: bytes) -> None:
        fd: int | None = None
        tmp_p: Path | None = None
        try:
            fd, raw_tmp = tempfile.mkstemp(
                prefix=f".{img_path.name}.",
                suffix=".exif.tmp",
                dir=str(img_path.parent),
            )
            os.close(fd)
            fd = None
            tmp_p = Path(raw_tmp)
            tmp_p.write_bytes(transposed_bytes)
            os.replace(tmp_p, img_path)
        except OSError:
            if fd is not None:
                try:
                    os.close(fd)
                except OSError:
                    pass
            if tmp_p is not None:
                tmp_p.unlink(missing_ok=True)

    try:
        with Image.open(io.BytesIO(raw_bytes)) as opened:
            exif_orientation = opened.getexif().get(0x0112, 1)
            has_exif_rotation = exif_orientation not in (None, 1)
            img = ImageOps.exif_transpose(opened)
            w, h = img.size

            if has_exif_rotation:
                full_transposed_bytes, full_mime = _encode_pil_image(
                    img, ext if ext in ("jpg", "jpeg", "webp", "bmp", "png") else "jpg"
                )
                _persist_transposed_to_disk(full_transposed_bytes)
                new_sha = hashlib.sha256(full_transposed_bytes).hexdigest()
                if max(w, h) <= max_dim and len(full_transposed_bytes) <= 250_000:
                    payload = {
                        "data_base64": base64.b64encode(full_transposed_bytes).decode("ascii"),
                        "mime": full_mime,
                        "width": w,
                        "height": h,
                        "downscaled": False,
                    }
                    with _vision_cache_lock:
                        _VISION_IMAGE_CACHE[(new_sha, int(max_dim))] = copy.deepcopy(payload)
                    return _cache_vision(payload)

            if not has_exif_rotation and max(w, h) <= max_dim and len(raw_bytes) <= 250_000:
                return _cache_vision(
                    {
                        "data_base64": base64.b64encode(raw_bytes).decode("ascii"),
                        "mime": orig_mime,
                        "width": w,
                        "height": h,
                        "downscaled": False,
                    }
                )

            was_resized = max(w, h) > max_dim
            img.thumbnail((max_dim, max_dim))
            new_w, new_h = img.size
            rgb = img.convert("RGB")
            buf = io.BytesIO()
            rgb.save(buf, format="JPEG", quality=84, optimize=True)
            resized = buf.getvalue()
            if has_exif_rotation or len(resized) < len(raw_bytes) or was_resized:
                return _cache_vision(
                    {
                        "data_base64": base64.b64encode(resized).decode("ascii"),
                        "mime": "image/jpeg",
                        "width": new_w,
                        "height": new_h,
                        "downscaled": was_resized or len(resized) < len(raw_bytes),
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
        raise RpcException(
            -32602,
            "Invalid params: 'path' must be a non-empty string",
            {"error_code": "invalid_input"},
        )

    max_dim_raw = params.get("max_dim", 1280)
    if (
        max_dim_raw is None
        or isinstance(max_dim_raw, bool)
        or not isinstance(max_dim_raw, int)
        or max_dim_raw < 64
    ):
        raise RpcException(
            -32602,
            "Invalid params: 'max_dim' must be an integer >= 64",
            {"error_code": "invalid_input"},
        )

    return prepare_vision_image(raw_path, max_dim=max_dim_raw)
