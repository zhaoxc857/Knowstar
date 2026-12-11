from __future__ import annotations

import json
import sqlite3
import tempfile
import zipfile
from pathlib import Path
from typing import Any

import pytest

from ks_sidecar.rpc import handle_line


def test_export_anki_generates_valid_apkg(tmp_path: Path) -> None:
    out_apkg = tmp_path / "calculus_review.apkg"
    req = {
        "jsonrpc": "2.0",
        "id": 42,
        "method": "export_anki",
        "params": {
            "title": "Calculus Review",
            "output_path": str(out_apkg),
            "cards": [
                {
                    "front": "What is $\\frac{d}{dx} e^x$?",
                    "back": "$e^x$\n\n> Remember the exponential function is its own derivative.",
                    "tags": ["calculus", "chapter 1"],
                    "deck": "Calculus Review",
                },
                {
                    "front": "极限 $\\lim_{x\\to 0} \\frac{\\sin x}{x}$ 的值是多少？",
                    "back": "等于 $1$。",
                    "tags": ["limits"],
                },
            ],
        },
    }

    resp, should_exit = handle_line(json.dumps(req))
    assert should_exit is False
    assert resp is not None
    assert "result" in resp, f"Unexpected error response: {resp}"
    assert resp["result"]["card_count"] == 2
    assert Path(resp["result"]["path"]).is_file()

    with zipfile.ZipFile(out_apkg, "r") as zf:
        names = set(zf.namelist())
        assert "collection.anki2" in names or "collection.anki21" in names
        db_name = "collection.anki21" if "collection.anki21" in names else "collection.anki2"
        with tempfile.TemporaryDirectory() as td:
            db_path = Path(td) / db_name
            db_path.write_bytes(zf.read(db_name))
            conn = sqlite3.connect(db_path)
            try:
                note_count = conn.execute("SELECT COUNT(*) FROM notes").fetchone()[0]
                card_count = conn.execute("SELECT COUNT(*) FROM cards").fetchone()[0]
                assert note_count == 2
                assert card_count == 2
                rows = conn.execute("SELECT flds, tags FROM notes").fetchall()
                joined_flds = "\n".join(r[0] for r in rows)
                assert "e^x" in joined_flds
                assert "chapter_1" in " ".join(r[1] for r in rows)
            finally:
                conn.close()


def test_export_anki_rejects_empty_cards(tmp_path: Path) -> None:
    out_apkg = tmp_path / "empty.apkg"
    req = {
        "jsonrpc": "2.0",
        "id": 43,
        "method": "export_anki",
        "params": {
            "title": "Empty",
            "output_path": str(out_apkg),
            "cards": [],
        },
    }
    resp, _ = handle_line(json.dumps(req))
    assert resp is not None
    assert "error" in resp
    assert resp["error"]["code"] == -32602


def test_export_anki_rejects_directory_and_non_apkg_extension(tmp_path: Path) -> None:
    dir_req = {
        "jsonrpc": "2.0",
        "id": 44,
        "method": "export_anki",
        "params": {
            "title": "Dir Target",
            "output_path": str(tmp_path),
            "cards": [{"front": "Q", "back": "A", "tags": []}],
        },
    }
    dir_resp, _ = handle_line(json.dumps(dir_req))
    assert dir_resp is not None and "error" in dir_resp
    assert dir_resp["error"]["code"] == -32602
    assert dir_resp["error"]["data"]["error_code"] == "invalid_input"

    bad_ext = tmp_path / "wrong_ext.txt"
    ext_req = {
        "jsonrpc": "2.0",
        "id": 45,
        "method": "export_anki",
        "params": {
            "title": "Bad Ext",
            "output_path": str(bad_ext),
            "cards": [{"front": "Q", "back": "A", "tags": []}],
        },
    }
    ext_resp, _ = handle_line(json.dumps(ext_req))
    assert ext_resp is not None and "error" in ext_resp
    assert ext_resp["error"]["code"] == -32602
    assert ext_resp["error"]["data"]["error_code"] == "invalid_input"
    assert not bad_ext.exists()


def test_export_anki_duplicate_cards_get_distinct_guids_and_preserve_latex_subscripts(tmp_path: Path) -> None:
    out_apkg = tmp_path / "duplicates.apkg"
    req = {
        "jsonrpc": "2.0",
        "id": 46,
        "method": "export_anki",
        "params": {
            "title": "Duplicates & LaTeX",
            "output_path": str(out_apkg),
            "cards": [
                {
                    "id": "d1",
                    "front": "Same Q $a_1 + b_2$",
                    "back": "Same A",
                    "tags": ["数学 重点", "线性代数"],
                },
                {
                    "id": "d2",
                    "front": "Same Q $a_1 + b_2$",
                    "back": "Same A",
                    "tags": ["数学 重点", "线性代数"],
                },
                {
                    "front": "Identical No-ID",
                    "back": "Same Back",
                    "tags": [],
                },
                {
                    "front": "Identical No-ID",
                    "back": "Same Back",
                    "tags": [],
                },
            ],
        },
    }
    resp, _ = handle_line(json.dumps(req))
    assert resp is not None and "result" in resp, f"Unexpected error: {resp}"
    assert resp["result"]["card_count"] == 4

    with zipfile.ZipFile(out_apkg, "r") as zf:
        names = set(zf.namelist())
        db_name = "collection.anki21" if "collection.anki21" in names else "collection.anki2"
        with tempfile.TemporaryDirectory() as td:
            db_path = Path(td) / db_name
            db_path.write_bytes(zf.read(db_name))
            conn = sqlite3.connect(db_path)
            try:
                rows = conn.execute("SELECT guid, flds, tags FROM notes").fetchall()
                assert len(rows) == 4
                guids = {r[0] for r in rows}
                assert len(guids) == 4, f"Expected 4 distinct GUIDs, got {guids}"
                joined_flds = "\n".join(r[1] for r in rows)
                assert "$a_1 + b_2$" in joined_flds
                assert "数学_重点" in rows[0][2]
            finally:
                conn.close()


def test_export_anki_strips_raw_cite_tokens_and_renders_tables(tmp_path: Path) -> None:
    out_apkg = tmp_path / "citations_sanitized.apkg"
    req = {
        "jsonrpc": "2.0",
        "id": 47,
        "method": "export_anki",
        "params": {
            "title": "Citations",
            "output_path": str(out_apkg),
            "cards": [
                {
                    "front": "What is SVD? [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]",
                    "back": (
                        "Singular Value Decomposition.\n\n"
                        "Sources: [[cite:0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee|p.4]]\n\n"
                        "## References\n\n"
                        "| # | Material | Section | Pages | Excerpt |\n"
                        "| --- | --- | --- | --- | --- |\n"
                        "| [1] | LA Book | SVD | p.4 | A = U Sigma V^T |\n"
                    ),
                    "tags": ["svd"],
                },
                {
                    "front": "Empty label citation",
                    "back": "Keep body.\n\nSources: [[cite:0193dead-beef-0000-0000-000000000000]]",
                    "tags": [],
                },
            ],
        },
    }

    resp, _ = handle_line(json.dumps(req))
    assert resp is not None and "result" in resp, f"Unexpected error: {resp}"
    assert resp["result"]["card_count"] == 2

    with zipfile.ZipFile(out_apkg, "r") as zf:
        names = set(zf.namelist())
        db_name = "collection.anki21" if "collection.anki21" in names else "collection.anki2"
        with tempfile.TemporaryDirectory() as td:
            db_path = Path(td) / db_name
            db_path.write_bytes(zf.read(db_name))
            conn = sqlite3.connect(db_path)
            try:
                rows = conn.execute("SELECT flds FROM notes").fetchall()
                assert len(rows) == 2
                joined = "\n".join(r[0] for r in rows)
                assert "[[cite:" not in joined
                assert "0193aaaa-bbbb-cccc-dddd-eeeeeeeeeeee" not in joined
                assert "0193dead-beef-0000-0000-000000000000" not in joined
                assert "[p.4]" in rows[0][0]
                assert "<table>" in rows[0][0]
                assert "LA Book" in rows[0][0]
                assert "Keep body." in rows[1][0]
                assert "Sources:" not in rows[1][0]
            finally:
                conn.close()


def test_render_card_html_preserves_fenced_and_inline_code_while_stripping_prose_citations() -> None:
    from ks_sidecar.anki import _render_card_html, _strip_raw_cite_tokens

    raw = (
        "Prose explanation [[cite:ck_1|p.2]] .\n\n"
        "Inline example `def f(x) : [[cite:ck_2|p.5]]` and ``nested `a : b` [[cite:ck_3]]`` here [[cite:ck_4]].\n\n"
        "```python\n"
        "def f(x) :\n"
        "    return \"[[cite:ck_1|p.2]]\"\n"
        "\n\n\n"
        "Sources:\n"
        "```\n\n"
        "~~~rust\n"
        "fn g(y : i32) { /* [[cite:ck_5|p.9]] */ }\n"
        "~~~\n\n"
        "Sources: [[cite:ck_6]]\n"
    )

    cleaned = _strip_raw_cite_tokens(raw)
    assert "Prose explanation [p.2]." in cleaned
    assert "`def f(x) : [[cite:ck_2|p.5]]`" in cleaned
    assert "``nested `a : b` [[cite:ck_3]]``" in cleaned
    assert "here." in cleaned
    assert 'def f(x) :\n    return "[[cite:ck_1|p.2]]"\n\n\n\nSources:\n' in cleaned
    assert "fn g(y : i32) { /* [[cite:ck_5|p.9]] */ }" in cleaned
    assert not cleaned.endswith("Sources:")

    rendered = _render_card_html(raw)
    assert "def f(x) :" in rendered
    assert 'return &quot;[[cite:ck_1|p.2]]&quot;' in rendered
    assert "<code>def f(x) : [[cite:ck_2|p.5]]</code>" in rendered
    assert "Prose explanation [p.2]." in rendered
    assert "Sources: [[cite:ck_6]]" not in rendered


def test_render_card_html_preserves_4space_indented_code_blocks_and_fences() -> None:
    from ks_sidecar.anki import _render_card_html, _strip_raw_cite_tokens

    indented_code = (
        "Text [[cite:ck_0|p.1]] .\n\n"
        "    def f(x) :\n"
        "        return '[[cite:ck_1|p.2]]'\n\n"
        "        # after blank line\n\n"
        "Closing prose [[cite:ck_2|p.3]] and a : b\n"
    )
    cleaned_indented = _strip_raw_cite_tokens(indented_code)
    assert "Text [p.1]." in cleaned_indented
    assert "    def f(x) :\n        return '[[cite:ck_1|p.2]]'" in cleaned_indented
    assert "        # after blank line" in cleaned_indented
    assert "Closing prose [p.3] and a: b" in cleaned_indented

    rendered_indented = _render_card_html(indented_code)
    assert "<pre><code>def f(x) :" in rendered_indented
    assert "[[cite:ck_1|p.2]]" in rendered_indented
    assert "Closing prose [p.3] and a: b" in rendered_indented

    # A 4-space indented ``` is an indented code block per CommonMark, NOT a fence,
    # so subsequent unindented prose must still have [[cite:...]] stripped.
    four_space_backticks = (
        "    ```\n"
        "    def f(): pass\n\n"
        "Later prose [[cite:ck_1|p.2]] and foo : bar\n"
    )
    rendered_4sp = _render_card_html(four_space_backticks)
    assert "<pre><code>```\ndef f(): pass" in rendered_4sp
    assert "Later prose [p.2] and foo: bar" in rendered_4sp
    assert "[[cite:ck_1|p.2]]" not in rendered_4sp

    # A 3-space indented fence IS a valid CommonMark fenced code block.
    three_space_fence = (
        "   ```python\n"
        "   x = '[[cite:ck_9|p.4]]'\n"
        "   ```\n\n"
        "After fence [[cite:ck_10|p.5]]\n"
    )
    rendered_3sp = _render_card_html(three_space_fence)
    assert "[[cite:ck_9|p.4]]" in rendered_3sp
    assert "After fence [p.5]" in rendered_3sp
    assert "[[cite:ck_10|p.5]]" not in rendered_3sp


def test_render_card_html_strips_list_continuation_citations_and_preserves_nested_code() -> None:
    from ks_sidecar.anki import _render_card_html, _strip_raw_cite_tokens

    md = (
        "- First item [[cite:ck_1|p.1]]\n\n"
        "    Continuation paragraph with [[cite:abc|p.2]] and **bold**\n\n"
        "      indented_in_bullet(\"[[cite:keep_bullet|p.9]]\")\n\n"
        "1. Ordered item\n\n"
        "    Ordered continuation [[cite:ck_2|p.3]]\n\n"
        "       indented_in_ordered(\"[[cite:keep_ord|p.8]]\")\n\n"
        "- Outer item\n"
        "  - Inner item\n\n"
        "      Nested continuation [[cite:ck_3|p.4]]\n\n"
        "        nested_code(\"[[cite:keep_nested|p.7]]\")\n\n"
        "Top-level prose [[cite:ck_4|p.5]]\n\n"
        "    top_level_code(\"[[cite:keep_top|p.6]]\")\n"
    )

    cleaned = _strip_raw_cite_tokens(md)
    assert "First item [p.1]" in cleaned
    assert "Continuation paragraph with [p.2] and **bold**" in cleaned
    assert "[[cite:abc|p.2]]" not in cleaned
    assert '      indented_in_bullet("[[cite:keep_bullet|p.9]]")' in cleaned
    assert "Ordered continuation [p.3]" in cleaned
    assert "[[cite:ck_2|p.3]]" not in cleaned
    assert '       indented_in_ordered("[[cite:keep_ord|p.8]]")' in cleaned
    assert "Nested continuation [p.4]" in cleaned
    assert "[[cite:ck_3|p.4]]" not in cleaned
    assert '        nested_code("[[cite:keep_nested|p.7]]")' in cleaned
    assert "Top-level prose [p.5]" in cleaned
    assert '    top_level_code("[[cite:keep_top|p.6]]")' in cleaned

    rendered = _render_card_html(md)
    assert "Continuation paragraph with [p.2] and <strong>bold</strong>" in rendered
    assert "[[cite:abc|p.2]]" not in rendered
    assert "[[cite:ck_2|p.3]]" not in rendered
    assert "[[cite:ck_3|p.4]]" not in rendered
    assert "[[cite:keep_bullet|p.9]]" in rendered
    assert "[[cite:keep_ord|p.8]]" in rendered
    assert "[[cite:keep_nested|p.7]]" in rendered
    assert "[[cite:keep_top|p.6]]" in rendered


def test_export_anki_atomic_write_preserves_existing_file_and_cleans_tmp_on_error(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import genanki  # noqa: PLC0415
    import pytest  # noqa: PLC0415
    from ks_sidecar.anki import handle_export_anki  # noqa: PLC0415

    target_apkg = tmp_path / "atomic_deck.apkg"
    target_apkg.write_bytes(b"ORIGINAL_INTACT_APKG")

    def failing_write_to_file(self: Any, file_path: str) -> None:
        _ = self
        Path(file_path).write_bytes(b"PARTIAL_CORRUPT_WRITE")
        raise OSError("simulated disk write interruption")

    monkeypatch.setattr(genanki.Package, "write_to_file", failing_write_to_file)

    with pytest.raises(OSError, match="simulated disk write interruption"):
        handle_export_anki(
            {
                "title": "Atomic Test",
                "output_path": str(target_apkg),
                "cards": [{"front": "Q1", "back": "A1"}],
            }
        )

    assert target_apkg.read_bytes() == b"ORIGINAL_INTACT_APKG"
    assert list(tmp_path.glob("*.tmp")) == []



