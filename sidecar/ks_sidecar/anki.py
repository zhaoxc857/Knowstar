from __future__ import annotations

import hashlib
import html
import re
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


def _strip_raw_cite_tokens(raw: str) -> str:
    def _replace_cite(match: re.Match[str]) -> str:
        label = (match.group(1) or "").strip()
        return f"[{label}]" if label else ""

    cleaned = _CITE_TOKEN_RE.sub(_replace_cite, raw)
    cleaned = _EMPTY_SOURCES_LINE_RE.sub("", cleaned)
    cleaned = re.sub(r"[ \t]+([.,;:!?])", r"\1", cleaned)
    cleaned = re.sub(r"\n{3,}", "\n\n", cleaned)
    return cleaned.strip()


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

    package = genanki.Package(list(decks_by_name.values()))
    package.write_to_file(str(out_path))

    return {
        "path": str(out_path),
        "card_count": exported,
    }
