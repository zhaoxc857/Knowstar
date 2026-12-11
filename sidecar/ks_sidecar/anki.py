from __future__ import annotations

import hashlib
import html
import os
import re
import tempfile
from pathlib import Path
from typing import Any

import genanki
from markdown_it import MarkdownIt

from ks_sidecar.rpc import ProgressFn, RpcException

_MD = MarkdownIt("commonmark", {"breaks": True, "html": False}).enable("table")

_CARD_CSS = """
.card {
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "Noto Sans SC", "Microsoft YaHei", sans-serif;
  font-size: 16px;
  line-height: 1.6;
  text-align: left;
  color: #1e293b;
  background-color: #ffffff;
  padding: 16px;
}
.nightMode .card {
  color: #e2e8f0;
  background-color: #0f172a;
}
pre, code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  background: rgba(148, 163, 184, 0.15);
  border-radius: 4px;
  padding: 2px 4px;
}
blockquote {
  border-left: 3px solid #6366f1;
  margin: 8px 0;
  padding-left: 12px;
  color: #475569;
}
table {
  border-collapse: collapse;
  width: 100%;
  margin-top: 8px;
  font-size: 13px;
}
th, td {
  border: 1px solid rgba(148, 163, 184, 0.35);
  padding: 4px 8px;
  text-align: left;
}
"""


def _stable_id(seed: str) -> int:
    digest = hashlib.sha256(seed.encode("utf-8")).digest()
    raw = int.from_bytes(digest[:4], "big")
    # Keep within positive signed 31-bit Anki ID range
    return (raw & 0x3FFF_FFFF) | 0x4000_0000


def _sanitize_tag(raw: str) -> str:
    cleaned = re.sub(r"\s+", "_", raw.strip())
    return cleaned or "knowstar"


_CITE_TOKEN_RE = re.compile(r"\[\[cite:[^\]\n|]+(?:\|([^\]\n]*))?\]\]")
_EMPTY_SOURCES_LINE_RE = re.compile(r"(?m)^[ \t]*(?:Sources|依据)\s*[:：]\s*$")
_SPACE_BEFORE_PUNCT_RE = re.compile(r"[ \t]+([.,;:!?])")


def _replace_cite_match(match: re.Match[str]) -> str:
    label = (match.group(1) or "").strip()
    return f"[{label}]" if label else ""


def _clean_prose_segment(segment: str) -> str:
    cleaned = _CITE_TOKEN_RE.sub(_replace_cite_match, segment)
    cleaned = _EMPTY_SOURCES_LINE_RE.sub("", cleaned)
    cleaned = _SPACE_BEFORE_PUNCT_RE.sub(r"\1", cleaned)
    return re.sub(r"\n{3,}", "\n\n", cleaned)


def _find_closing_backtick_run(text: str, start: int, tick_count: int) -> int | None:
    n = len(text)
    i = start
    while i < n:
        if text[i] == "`":
            run = 0
            while i + run < n and text[i + run] == "`":
                run += 1
            if run == tick_count:
                return i + run
            i += run
        else:
            i += 1
    return None


def _leading_indent_cols(line: str) -> tuple[int, str]:
    cols = 0
    for idx, ch in enumerate(line):
        if ch == " ":
            cols += 1
        elif ch == "\t":
            cols += 4 - (cols % 4)
        else:
            return cols, line[idx:]
    return cols, ""


def _is_atx_heading_or_thematic_break(cols: int, rest: str) -> bool:
    if cols > 3:
        return False
    stripped = rest.rstrip("\r\n")
    if not stripped:
        return False
    if stripped.startswith("#"):
        hashes = 0
        while hashes < len(stripped) and stripped[hashes] == "#":
            hashes += 1
        if 1 <= hashes <= 6 and (hashes == len(stripped) or stripped[hashes] in (" ", "\t")):
            return True
    non_ws = stripped.replace(" ", "").replace("\t", "")
    if len(non_ws) >= 3 and len(set(non_ws)) == 1 and non_ws[0] in ("-", "_", "*"):
        return True
    return False


def _parse_list_marker(cols: int, rest: str) -> tuple[int, bool] | None:
    stripped = rest.rstrip("\r\n")
    if not stripped:
        return None
    marker_len = 0
    if stripped[0] in ("-", "+", "*"):
        if len(stripped) == 1 or stripped[1] in (" ", "\t"):
            marker_len = 1
    elif stripped[0].isdigit():
        digits = 0
        while digits < len(stripped) and digits < 9 and stripped[digits].isdigit():
            digits += 1
        if (
            digits >= 1
            and digits < len(stripped)
            and stripped[digits] in (".", ")")
            and (digits + 1 == len(stripped) or stripped[digits + 1] in (" ", "\t"))
        ):
            marker_len = digits + 1
    if marker_len == 0:
        return None

    pos = marker_len
    ws_cols = 0
    col = cols + marker_len
    while pos < len(stripped) and stripped[pos] in (" ", "\t"):
        if stripped[pos] == " ":
            ws_cols += 1
            col += 1
        else:
            step = 4 - (col % 4)
            ws_cols += step
            col += step
        pos += 1

    if pos == len(stripped):
        return cols + marker_len + 1, False
    if ws_cols >= 5:
        return cols + marker_len + 1, True
    return cols + marker_len + ws_cols, False


def _strip_raw_cite_tokens(raw: str) -> str:
    lines = raw.splitlines(keepends=True)
    segments: list[tuple[bool, str]] = []
    prose_buf: list[str] = []
    fence_buf: list[str] = []
    indented_buf: list[str] = []
    indented_blank_buf: list[str] = []
    list_stack: list[int] = []
    in_fence: tuple[str, int] | None = None
    in_indented = False
    can_start_indented = True

    for line in lines:
        cols, after_ws = _leading_indent_cols(line)
        is_blank = after_ws.strip("\r\n") == ""
        active_indent = list_stack[-1] if list_stack else 0

        if in_fence is not None:
            fence_buf.append(line)
            fc, flen = in_fence
            if cols <= active_indent + 3:
                content = after_ws.rstrip("\r\n")
                run = 0
                while run < len(content) and content[run] == fc:
                    run += 1
                if run >= flen and content[run:].strip(" \t") == "":
                    segments.append((True, "".join(fence_buf)))
                    fence_buf.clear()
                    in_fence = None
                    can_start_indented = True
            continue

        if in_indented:
            if is_blank:
                indented_blank_buf.append(line)
                continue
            if cols >= active_indent + 4:
                if indented_blank_buf:
                    indented_buf.extend(indented_blank_buf)
                    indented_blank_buf.clear()
                indented_buf.append(line)
                continue
            segments.append((True, "".join(indented_buf)))
            indented_buf.clear()
            in_indented = False
            if indented_blank_buf:
                prose_buf.extend(indented_blank_buf)
                indented_blank_buf.clear()
                can_start_indented = True

        if not is_blank and can_start_indented:
            while list_stack and cols < list_stack[-1]:
                list_stack.pop()
            active_indent = list_stack[-1] if list_stack else 0

        if not is_blank and cols >= active_indent + 4 and can_start_indented:
            if prose_buf:
                segments.append((False, "".join(prose_buf)))
                prose_buf.clear()
            in_indented = True
            indented_buf.append(line)
            continue

        if not is_blank and cols <= active_indent + 3:
            first = after_ws[:1]
            if first in ("`", "~"):
                content = after_ws.rstrip("\r\n")
                run = 0
                while run < len(content) and content[run] == first:
                    run += 1
                info = content[run:]
                if run >= 3 and (first == "~" or "`" not in info):
                    if prose_buf:
                        segments.append((False, "".join(prose_buf)))
                        prose_buf.clear()
                    in_fence = (first, run)
                    fence_buf.append(line)
                    can_start_indented = False
                    continue

            rel_cols = cols - active_indent if cols >= active_indent else cols
            if _is_atx_heading_or_thematic_break(rel_cols, after_ws):
                while list_stack and cols < list_stack[-1]:
                    list_stack.pop()
                prose_buf.append(line)
                can_start_indented = True
                continue

            marker_res = _parse_list_marker(cols, after_ws)
            if marker_res is not None:
                content_indent, starts_code = marker_res
                while list_stack and cols < list_stack[-1]:
                    list_stack.pop()
                list_stack.append(content_indent)
                if starts_code:
                    if prose_buf:
                        segments.append((False, "".join(prose_buf)))
                        prose_buf.clear()
                    segments.append((True, line))
                    can_start_indented = True
                else:
                    prose_buf.append(line)
                    can_start_indented = False
                continue

        prose_buf.append(line)
        if is_blank:
            can_start_indented = True
        else:
            can_start_indented = False

    if fence_buf:
        segments.append((True, "".join(fence_buf)))
    if indented_buf:
        segments.append((True, "".join(indented_buf)))
    if indented_blank_buf:
        prose_buf.extend(indented_blank_buf)
    if prose_buf:
        segments.append((False, "".join(prose_buf)))

    rendered_parts: list[str] = []
    for is_code, seg in segments:
        if is_code:
            rendered_parts.append(seg)
        else:
            rendered_parts.append(_clean_prose_or_multiline_inline(seg))

    return "".join(rendered_parts).lstrip("\r\n").rstrip()


def _clean_prose_or_multiline_inline(segment: str) -> str:
    parts: list[tuple[bool, str]] = []
    prose_start = 0
    i = 0
    n = len(segment)
    while i < n:
        if segment[i] == "`":
            run = 0
            while i + run < n and segment[i + run] == "`":
                run += 1
            close_end = _find_closing_backtick_run(segment, i + run, run)
            if close_end is not None and "\n\n" not in segment[i:close_end] and "\r\n\r\n" not in segment[i:close_end]:
                if i > prose_start:
                    parts.append((False, segment[prose_start:i]))
                parts.append((True, segment[i:close_end]))
                i = close_end
                prose_start = i
                continue
            i += run
        else:
            i += 1
    if prose_start < n:
        parts.append((False, segment[prose_start:n]))

    out: list[str] = []
    for is_code, text in parts:
        if is_code:
            out.append(text)
        else:
            out.append(_clean_prose_segment(text))
    combined = "".join(out)
    # Collapse any triple+ newlines formed when an empty Sources: line was removed adjacent to code.
    # Only touch runs outside inline code spans (already joined; inline code spans had no \n\n).
    return combined


def _render_card_html(raw: str) -> str:
    text = _strip_raw_cite_tokens(raw)
    if not text:
        return ""
    try:
        return _MD.render(text)
    except Exception:  # noqa: BLE001
        return f"<p>{html.escape(text)}</p>"


_KNOWSTAR_MODEL = genanki.Model(
    _stable_id("knowstar.anki.model.v1"),
    "KnowStar Basic",
    fields=[
        {"name": "Front"},
        {"name": "Back"},
    ],
    templates=[
        {
            "name": "Card 1",
            "qfmt": '<div class="ks-front">{{Front}}</div>',
            "afmt": '{{FrontSide}}<hr id="answer"><div class="ks-back">{{Back}}</div>',
        }
    ],
    css=_CARD_CSS,
)


def handle_export_anki(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    raw_title = params.get("title")
    title = raw_title.strip() if isinstance(raw_title, str) and raw_title.strip() else "KnowStar Deck"

    output_raw = params.get("output_path")
    if not isinstance(output_raw, str) or not output_raw.strip():
        raise RpcException(-32602, "output_path must be a non-empty string", {"error_code": "invalid_input"})

    cards_raw = params.get("cards")
    if not isinstance(cards_raw, list) or len(cards_raw) == 0:
        raise RpcException(-32602, "cards must be a non-empty array", {"error_code": "invalid_input"})

    out_path = Path(output_raw.strip())
    if out_path.exists() and out_path.is_dir():
        raise RpcException(
            -32602,
            "output_path must be a .apkg file path, not a directory",
            {"error_code": "invalid_input"},
        )
    if out_path.suffix.lower() != ".apkg":
        raise RpcException(
            -32602,
            "output_path must have a .apkg extension",
            {"error_code": "invalid_input"},
        )
    out_path.parent.mkdir(parents=True, exist_ok=True)

    decks_by_name: dict[str, genanki.Deck] = {}
    seen_guids: set[str] = set()
    dup_counters: dict[tuple[str, str], int] = {}
    total = len(cards_raw)
    exported = 0

    for idx, item in enumerate(cards_raw):
        if not isinstance(item, dict):
            raise RpcException(-32602, f"cards[{idx}] must be an object", {"error_code": "invalid_input"})

        front_raw = item.get("front")
        back_raw = item.get("back")
        if not isinstance(front_raw, str) or not front_raw.strip():
            raise RpcException(-32602, f"cards[{idx}].front must be a non-empty string", {"error_code": "invalid_input"})
        if not isinstance(back_raw, str) or not back_raw.strip():
            raise RpcException(-32602, f"cards[{idx}].back must be a non-empty string", {"error_code": "invalid_input"})

        deck_raw = item.get("deck")
        deck_name = deck_raw.strip() if isinstance(deck_raw, str) and deck_raw.strip() else title
        deck = decks_by_name.get(deck_name)
        if deck is None:
            deck = genanki.Deck(_stable_id(f"knowstar.deck.{deck_name}"), deck_name)
            decks_by_name[deck_name] = deck

        tags_raw = item.get("tags")
        tags: list[str] = []
        if isinstance(tags_raw, list):
            for tag in tags_raw:
                if isinstance(tag, str) and tag.strip():
                    tags.append(_sanitize_tag(tag))

        front_html = _render_card_html(front_raw)
        back_html = _render_card_html(back_raw)

        card_id_raw = item.get("id")
        card_id = card_id_raw.strip() if isinstance(card_id_raw, str) and card_id_raw.strip() else None
        if card_id is not None:
            guid = genanki.guid_for(front_html, back_html, card_id)
        else:
            guid = genanki.guid_for(front_html, back_html)

        pair_key = (front_html, back_html)
        while guid in seen_guids:
            occ = dup_counters.get(pair_key, 0) + 1
            dup_counters[pair_key] = occ
            guid = genanki.guid_for(front_html, back_html, f"dup#{occ}")
        seen_guids.add(guid)

        note = genanki.Note(
            model=_KNOWSTAR_MODEL,
            fields=[front_html, back_html],
            tags=tags,
            guid=guid,
        )
        deck.add_note(note)
        exported += 1
        if emit_progress is not None:
            emit_progress("export_anki", exported, total)

    fd, raw_tmp = tempfile.mkstemp(
        prefix=f".{out_path.stem}.",
        suffix=".apkg.tmp",
        dir=str(out_path.parent),
    )
    os.close(fd)
    tmp_path = Path(raw_tmp)
    try:
        package = genanki.Package(list(decks_by_name.values()))
        package.write_to_file(str(tmp_path))
        if not tmp_path.is_file() or tmp_path.stat().st_size == 0:
            raise RpcException(
                -32016,
                "Failed to write Anki .apkg archive",
                {"error_code": "export_failed"},
            )
        os.replace(tmp_path, out_path)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise

    return {
        "path": str(out_path),
        "card_count": exported,
    }
