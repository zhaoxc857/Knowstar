"""Regression cases for native PDF math split across runs and drawing paths."""

from __future__ import annotations

from typing import Any

import pymupdf

from ks_sidecar.parsers import (
    _extract_pdf_page_markdown,
    _extract_pdf_page_markdown_from_dict,
)


def run(
    text: str, x: float, y: float, size: float, width: float, font: str = "CambriaMath"
) -> dict[str, Any]:
    return {
        "text": text,
        "font": font,
        "size": size,
        "flags": 4,
        "origin": (x, y),
        "bbox": (x, y - size, x + width, y + size * 0.2),
    }


def test_stack_drawn_before_multiple_bases_is_reassembled_in_reading_order() -> None:
    from ks_sidecar.pdf_math import math_layout

    def layout(offset: int, include_plus: bool = False) -> list[str]:
        tokens = []
        for x, sub in [(115, "2"), (100, "3")]:
            if include_plus:
                tokens += [run("1", x + 17, 94, 7, 3.5), run("+", x + 13, 94, 7, 4)]
            tokens += [run("n", x + 9, 94, 7, 3.5), run(sub, x + 9, 103, 7, 3.5)]
        bases = [run("Q", 115, 100, 12, 9), run("Q", 100 + offset, 100, 12, 9)]
        tokens += bases
        result = math_layout([{"type": 0, "lines": [{"spans": [t]} for t in tokens]}])
        return [result[id(t)] for t in tokens if result[id(t)]]

    assert " ".join(layout(0)) == "Q_{3}^{n} Q_{2}^{n}"
    # If the last part of a script reaches over the next base, don't infer a sum.
    assert "Q_{3}^{n+1}" not in " ".join(layout(0, True))
    assert layout(-5) == ["n", "2", "n", "3", "Q", "Q"]


def test_script_pieces_can_be_drawn_after_base_on_a_separate_line() -> None:
    from ks_sidecar.pdf_math import math_layout

    tokens = [
        run("1", 117, 94, 7, 3.5), run("n", 109, 94, 7, 3.5),
        run("0", 109, 103, 7, 3.5), run("Q", 100, 100, 12, 9),
        run(" ", 109, 100, 7, 2), run("+", 113, 94, 7, 4, "SymbolMT"),
    ]
    result = math_layout([{"type": 0, "lines": [{"spans": [t]} for t in tokens]}])
    assert "".join(result[id(t)] for t in tokens).strip() == "Q_{0}^{n+1}"
    # A non-adjacent plus can be an unrelated mark. Keep it intact.
    tokens[-1] = run("+", 140, 94, 7, 4, "SymbolMT")
    result = math_layout([{"type": 0, "lines": [{"spans": [t]} for t in tokens]}])
    assert result[id(tokens[-1])] == "+" and result[id(tokens[3])] == "Q"


def test_clock_table_uses_visible_edges_and_polarity_not_pin_names(tmp_path) -> None:
    import json

    from ks_sidecar.parsers import parse_document

    with pymupdf.open() as doc:
        for inverted, heading in [(False, "CLK"), (True, "CLK"), (False, "DATA"), (False, "CK")]:
            page = doc.new_page(width=516, height=350)
            page.insert_text((90, 40), "Outside the table")
            for y in (80, 112, 240):
                page.draw_line((51, y), (460, y))
            for x in (150, 247, 344):
                page.draw_line((x, 80), (x, 240))
            for x, value in [(101, heading), (198, "CLR"), (295, "LOAD"), (400, "MODE")]:
                width = pymupdf.get_text_length(value, fontsize=16)
                page.insert_text((x - width / 2, 102), value, fontsize=16)
                if value == "CLR" and not inverted:
                    page.draw_line((x - width / 2, 87), (x + width / 2, 87))
            page.insert_text((275, 87), "________", fontsize=9)
            for j, row in enumerate([("x", "0", "x", "reset"), ("", "1", "0", "load"),
                                      ("x", "1", "x", "keep"), ("", "1", "1", "count")]):
                y = 134 + 32 * j
                for x, value in zip((101, 198, 295, 400), row):
                    if value:
                        width = pymupdf.get_text_length(value, fontsize=16)
                        page.insert_text((x - width / 2, y), value, fontsize=16)
                    else:
                        edge = -1 if inverted else 1
                        tip = y - 6 - edge * 10
                        page.draw_line((x, tip + 7 * edge), (x, tip + 19 * edge))
                        if heading == "CK" and j == 1:
                            continue  # One of the two stems has no arrowhead.
                        page.draw_polyline(
                            [(x, tip), (x - 4, tip + 9 * edge), (x + 4, tip + 9 * edge), (x, tip)],
                            fill=(0, 0, 0), color=None,
                        )
            page.insert_text((76, 280), "Do not lose this note.")
        doc.save(tmp_path / "edges.pdf")
    parse_document(str(tmp_path / "edges.pdf"), ocr="off", images_out_dir=tmp_path / "images")
    pages = json.loads((tmp_path / "images/source-v1.json").read_bytes())["pages"]
    for page in pages:
        assert "Outside the table" in page["text"] and "Do not lose this note." in page["text"]
    up, down, other, incomplete = [p["text"] for p in pages]
    assert r"| CLK | \overline{CLR} | \overline{LOAD} | MODE |" in up
    assert "| ↑ | 1 | 0 | load |" in up and "| ↑ | 1 | 1 | count |" in up
    assert r"| CLK | CLR | \overline{LOAD} | MODE |" in down
    assert "| ↓ | 1 | 0 | load |" in down and "| ↓ | 1 | 1 | count |" in down
    assert all(s.count("count") == 1 and "____" not in s for s in (up, down))
    assert "↑" not in other and "DATA" in other
    assert "↑" not in incomplete and "CK" in incomplete and "load" in incomplete


def test_karnaugh_axes_must_be_present_in_full_and_in_their_printed_order() -> None:
    from ks_sidecar.parsers import _extract_pdf_page_tables

    for omit in [None, 2]:
        with pymupdf.open() as doc:
            page = doc.new_page(width=420, height=350)
            for i in range(5):
                page.draw_line((95 + 36 * i, 100), (95 + 36 * i, 244))
                page.draw_line((95, 100 + 36 * i), (239, 100 + 36 * i))
            for i, label in enumerate(["11", "10", "00", "01"]):
                if i != omit:
                    page.insert_text((106 + 36 * i, 93), label, fontsize=13)
                page.insert_text((73, 123 + 36 * i), label[::-1], fontsize=13)
                for j in range(4):
                    page.insert_text((110 + j * 36, 123 + 36 * i), str(int(i == j)), fontsize=13)
            page.insert_text((128, 268), "not an output name", fontsize=11)
            (grid,) = _extract_pdf_page_tables(page, 1)
            rows = grid["text"].splitlines()
            if omit is None:
                assert rows[0] == "|  | 11 | 10 | 00 | 01 |"
                assert rows[2:] == [
                    "| 11 | 1 | 0 | 0 | 0 |", "| 01 | 0 | 1 | 0 | 0 |",
                    "| 00 | 0 | 0 | 1 | 0 |", "| 10 | 0 | 0 | 0 | 1 |",
                ]
            else:
                assert rows[0] == "| 1 | 0 | 0 | 0 |"


def test_identical_stacked_layers_deduplicate_but_conflicting_labels_do_not() -> None:
    from ks_sidecar.pdf_math import math_layout

    def caption(other: str) -> str:
        tokens = []
        for x, digit in [(100, "3"), (100.1, other)]:
            tokens += [
                run("n", x + 9, 94, 7, 3.5), run(digit, x + 9, 103, 7, 3.5),
                run("Q", x, 100, 12, 9),
            ]
        result = math_layout([{"type": 0, "lines": [{"spans": [t]} for t in tokens]}])
        return "".join(result[id(t)] for t in tokens)

    assert caption("3") == "Q_{3}^{n}"
    assert caption("4") == "n3Qn4Q"


def test_lower_index_painted_before_italic_base_in_pin_header() -> None:
    from ks_sidecar.pdf_math import math_layout

    def label(dx: float, dy: float, font: str) -> tuple[str, str]:
        sub = run("E", 109 + dx, 100 + dy, 7.6, 4.5, font)
        base = run("Q", 100, 100, 13.2, 9, font)
        spans = [{"spans": [sub]}, {"spans": [base]}]
        layout = math_layout([{"type": 0, "lines": spans}])
        return layout[id(sub)], layout[id(base)]

    assert label(0, 3.5, "Cambria-BoldItalic") == ("", "Q_{E}")
    assert label(4, 3.5, "Cambria-BoldItalic") == ("E", "Q")
    assert label(0, 0, "Cambria-BoldItalic") == ("E", "Q")
    assert label(0, 3.5, "Cambria-Bold") == ("E", "Q")


def test_single_bit_table_respects_opaque_corrections_but_keeps_adjacent_digits() -> None:
    from ks_sidecar.parsers import _extract_pdf_page_tables

    with pymupdf.open() as doc:
        page = doc.new_page(width=430, height=290)
        for i in range(5):
            page.draw_line((90 + 50 * i, 60), (90 + 50 * i, 200))
            page.draw_line((90, 60 + 35 * i), (290, 60 + 35 * i))
        for row in range(4):
            for col in range(4):
                text = "01" if row == 2 and col == 2 else "0"
                page.insert_text((110 + 50 * col, 83 + 35 * row), text, fontsize=12)
        for row, opacity in [(0, 1), (1, 0.5)]:
            page.draw_rect(
                pymupdf.Rect(96, 62 + row * 35, 186, 91 + row * 35),
                fill=(1, 1, 1), color=None, fill_opacity=opacity,
            )
            page.insert_text((111, 83 + row * 35), "1", fontsize=12)
            page.insert_text((161, 83 + row * 35), "x", fontsize=12)
        page.insert_text((111, 153), "1", fontsize=12)
        page.insert_text((112, 188), "0", fontsize=12)
        (block,) = _extract_pdf_page_tables(page, 1)
        assert block["text"].splitlines() == [
            "| 1 | x | 0 | 0 |",
            "| --- | --- | --- | --- |",
            "| 01 | 0x | 0 | 0 |",
            "| 01 | 0 | 01 | 0 |",
            "| 0 | 0 | 0 | 0 |",
        ]


def test_rounded_correction_does_not_hide_text_at_the_edge() -> None:
    from ks_sidecar.pdf_overprint import _covers

    with pymupdf.open() as doc:
        page = doc.new_page(width=360, height=230)
        page.draw_rect(
            pymupdf.Rect(96, 62, 186, 91), radius=0.3, fill=(1, 1, 1), color=(0.6, 0.6, 0.6)
        )
        (path,) = page.get_drawings()
        assert _covers(path, pymupdf.Rect(110, 71, 118, 85))
        assert not _covers(path, pymupdf.Rect(96.1, 62.1, 98, 64))


def read_spans(*lines: list[dict[str, Any]]) -> tuple[str, str]:
    return _extract_pdf_page_markdown_from_dict(
        {
            "width": 960,
            "blocks": [
                {
                    "type": 0,
                    "bbox": (80, 90, 390, 130),
                    "lines": [{"bbox": (80, 90, 390, 130), "spans": spans}],
                }
                for spans in lines
            ],
        }
    )


def test_vector_bar_inside_a_math_run_includes_the_prime_but_not_the_equals() -> None:
    from ks_sidecar.pdf_math import math_layout

    text = "𝑸= 𝑸′ = 𝑫"
    span = run(text, 10, 60, 20, 99)
    widths = [15, 15, 5, 15, 5, 5, 15, 5, 15]
    left = span["origin"][0]
    chars = []
    for code, width in zip(text, widths):
        chars.append(
            {"c": code, "origin": (left, 60), "bbox": (left, 44, left + width, 64)}
        )
        left += width
    data = [{"type": 0, "lines": [{"spans": [span]}]}]

    class Page:
        box = (45.0, 41.5, 65.0, 42.5)

        def get_cdrawings(self):
            return [{"type": "f", "rect": self.box, "items": [("re", self.box)]}]

        def get_text(self, mode, *, flags):
            return {
                "blocks": [
                    {"type": 0, "lines": [{"spans": [{**span, "chars": chars}]}]}
                ]
            }

    p = Page()
    assert math_layout(data, p)[id(span)] == r"Q= \overline{Q′} = D"
    # Underlines, table rules and bars not covering the full variable are ambiguous.
    for box in [(45, 62, 65, 63), (45, 41, 65, 41), (45, 41, 60, 42), (45, 41, 86, 42)]:
        p.box = box
        assert math_layout(data, p)[id(span)] == "Q= Q′ = D"
    span["font"] = "Arial"
    assert math_layout(data, Page())[id(span)] == "Q= Q′ = D"


def test_nested_inline_sum_and_lowercase_indexed_negation_keep_exact_scopes() -> None:
    from ks_sidecar.pdf_math import math_layout

    text = "F′=A+B+CP"
    span = run(text, 10, 60, 20, 90)
    chars = [
        {
            "c": c,
            "origin": (10 + 10 * i, 60),
            "bbox": (10 + 10 * i, 44, 20 + 10 * i, 64),
        }
        for i, c in enumerate(text)
    ]
    other = [run("= m", 24, 105, 20, 39), run("3", 63, 109, 14.6, 8.8)]
    data = [{"type": 0, "lines": [{"spans": [span]}, {"spans": other}]}]

    class Page:
        def get_cdrawings(self):
            return [
                {"type": "f", "rect": box, "items": [("re", box)]}
                for box in [
                    (40, 39, 100, 40),
                    (40, 42, 70, 43),
                    (80, 42, 100, 43),
                    (45, 92, 72, 93),
                ]
            ]

        def get_text(self, mode, *, flags):
            return {
                "blocks": [
                    {"type": 0, "lines": [{"spans": [{**span, "chars": chars}]}]}
                ]
            }

    out = math_layout(data, Page())
    assert out[id(span)] == r"F′=\overline{\overline{A+B}+\overline{CP}}"
    assert out[id(other[0])] == r"= \overline{m_{3}}"
    assert out[id(other[1])] == ""


def test_numbered_labels_ignore_connected_wires_and_keep_displaced_subscripts() -> None:
    from ks_sidecar.pdf_math import math_layout

    roman, italic = "TimesNewRoman", "TimesNewRoman-Italic"
    one = [run("4", 664, 197, 24, 12, roman), run("R", 676, 197, 24, 16, italic)]
    sub = [run("0", 664.9, 239.6, 6.9, 3.5, roman)]
    two = [
        run("1", 653.4, 236.5, 12, 6, roman),
        run("F", 659.1, 236.5, 12, 7.4, italic),
    ]
    data = [{"type": 0, "lines": [{"spans": s} for s in [one, sub, two]]}]

    class Page:
        def get_cdrawings(self):
            return [
                {
                    "type": "s",
                    "rect": (664.5, 174, 693.2, 174),
                    "items": [("l", (664.5, 174), (693.2, 174))],
                },
                {
                    "type": "s",
                    "rect": (664.5, 145, 693, 231),
                    "items": [
                        ("l", (693, 145), (693, 231)),
                        ("l", (693, 231), (664.5, 231)),
                    ],
                },
                {
                    "type": "s",
                    "rect": (654.7, 225.5, 669.5, 225.5),
                    "items": [("l", (654.7, 225.5), (669.5, 225.5))],
                },
            ]

    layout = math_layout(data, Page())
    assert layout[id(one[0])] == "4" and layout[id(one[1])] == "R"
    assert layout[id(two[0])] == r"\overline{1F_{0}}"
    assert not layout[id(two[1])] and not layout[id(sub[0])]


def test_table_keeps_pin_overbars_and_shallow_indices_in_the_right_cell() -> None:
    from types import SimpleNamespace

    from ks_sidecar.parsers import _native_table_rows
    from ks_sidecar.pdf_math import math_layout

    roman, italic = "Cambria-Bold", "Cambria-BoldItalic"
    lines = [
        [run("2", 100, 101, 22, 13, roman), run("ST", 113, 101, 22, 24, italic)],
        [run("A", 161, 101, 22, 13, italic), run("1", 174, 102.7, 15, 9, roman)],
        [
            run("2", 202, 101, 22, 13, roman),
            run("f", 215, 101, 22, 7, italic),
            run("0", 222, 102.7, 15, 9, roman),
        ],
        [run("2", 250, 101, 22, 13, roman), run("ST", 263, 101, 22, 24, italic)],
        [run("2", 100, 132, 22, 13, roman), run("D", 113, 132, 22, 14, italic)],
    ]
    blocks = [{"type": 0, "lines": [{"spans": ls} for ls in lines]}]

    class Page:
        def get_text(self, kind: str, **_kwargs):
            return {"blocks": [] if kind == "rawdict" else blocks}

        def get_cdrawings(self):
            return [
                {"type": "s", "rect": (a, y, b, y), "items": [("l",)]}
                for a, b, y in [
                    (101, 138, 80),
                    (196, 229, 80),
                    (101, 126, 112),
                    (147, 194, 79),
                    (244, 294, 79),
                    (250, 286, 106),
                ]
            ]

    page = Page()
    table = SimpleNamespace(
        extract=lambda: [["2ST", "A\n1", "2f\n0", "2ST"], ["2D", "A 1", "1", "1"]],
        rows=[
            SimpleNamespace(cells=[(x, y, x + 47, y + 31) for x in (97, 147, 196, 244)])
            for y in (79, 110)
        ],
    )
    output = math_layout(blocks, page)
    assert output[id(lines[0][0])] == r"\overline{2ST}"
    assert output[id(lines[2][0])] == r"\overline{2f_{0}}"
    assert _native_table_rows(page, table) == [
        [r"\overline{2ST}", "A_{1}", r"\overline{2f_{0}}", "2ST"],
        [r"\overline{2D}", "A 1", "1", "1"],
    ]


def test_native_table_private_glyphs_are_bound_to_the_actual_pdf_font() -> None:
    from types import SimpleNamespace

    from ks_sidecar.parsers import _native_table_rows

    class Page:
        def get_text(self, *_args, **_kwargs):
            spans = [
                {
                    "font": "ABCDEF+SymbolMT",
                    "text": "\uf0b3\uf0c5\uf057\uf06d\uf03c\uf0e5",
                },
                {"font": "Wingdings2", "text": "\uf0cf"},
                {"font": "Wingdings3", "text": "\uf0d2"},
                {"font": "Wingdings-Regular", "text": "\uf070"},
                {"font": "Unknown", "text": "\uf070\uf0ef"},
            ]
            return {"blocks": [{"lines": [{"spans": spans}]}]}

    cells = [
        ["\uf0b3 1", "𝑨 \uf0c5 𝑩", "4k\uf057"],
        ["20\uf06dA", "\uf0cf", "00\uf0d201"],
        ["\uf0e5", "\uf070", "\uf0ef"],
    ]
    assert _native_table_rows(Page(), SimpleNamespace(extract=lambda: cells)) == [
        ["≥ 1", "A ⊕ B", "4kΩ"],
        ["20μA", "×", "00→01"],
        ["∑", "\uf070", "\uf0ef"],
    ]


def test_cambria_alternate_overbar_and_right_parenthesis_are_not_literal_letters() -> (
    None
):
    from ks_sidecar.pdf_math import _barred_row, _Run

    _, plain = read_spans(
        [
            run("ത", 100, 98, 20, 9),
            run("𝐒", 99, 101, 20, 11),
            run("𝑭(𝑨, 𝑩ሻ", 180, 101, 20, 40),
        ]
    )
    assert r"\overline{S}" in plain and "F(A, B)" in plain
    _, literal = read_spans(
        [
            run("ത", 100, 98, 20, 9, "Body"),
            run("S", 99, 101, 20, 11, "Body"),
            run("Bሻ", 180, 101, 20, 40, "Body"),
        ]
    )
    assert "ത" in literal and "ሻ" in literal
    tokens = [
        _Run({}, c, 10 * i, 100, 10 * (i + 1), 20, 1) for i, c in enumerate("Y=ST(A+B)")
    ]
    assert _barred_row(tokens, [(20, 90, 0.9)], 100, 20) == r"Y=\overline{ST(A+B)}"


def test_equation_over_a_table_keeps_wide_group_negation_and_detached_right_bracket() -> (
    None
):
    from ks_sidecar.pdf_math import math_layout

    # The underlying cell has the same x-coordinate as the I but lies on
    # another baseline. Office paints the right bracket before the operands.
    tokens = [
        run("Y", 80, 120, 20, 11),
        run("=", 96, 120, 20, 12),
        run("ሻ", 281, 119, 20, 8),
        run("0", 149, 130.3, 18, 10, "Cambria-Bold"),
    ]
    tokens += [
        run(c, 113 + 12 * i, 120, 20, 11) for i, c in enumerate("ST(I+A+B+C+D+E")
    ]
    # 14 glyphs occupy 167 points before the closing parenthesis.
    block = {"type": 0, "lines": [{"spans": [s]} for s in tokens]}

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [{"type": "f", "rect": (113, 102, 289, 103), "items": [("re",)]}]

        def get_text(self, mode: str, flags: int) -> dict[str, Any]:
            spans = [
                dict(
                    s,
                    chars=[{"c": s["text"], "origin": s["origin"], "bbox": s["bbox"]}],
                )
                for s in tokens
            ]
            return {"blocks": [{"type": 0, "lines": [{"spans": spans}]}]}

    result = math_layout([block], Page())
    assert result[id(tokens[0])] == r"Y=\overline{ST(I+A+B+C+D+E)}"
    assert result[id(tokens[2])] == ""
    assert result[id(tokens[3])] == "0"


def test_reassemble_adjacent_terms_with_displaced_double_scripts() -> None:
    from ks_sidecar.pdf_math import math_layout

    def attach(gap: float = 0, dy: float = 0, op: str = "⨁") -> list[str]:
        a = [
            run("X", 80, 120, 20, 14),
            run("0", 94, 124, 14, 8),
            run("= Y", 105, 120, 20, 35),
            run("0", 140, 124, 14, 9),
        ]
        b = [
            run("n", 140, 112, 14, 10),
            run(op + "Y", 151 + gap, 120 + dy, 20, 31),
            run("2", 182 + gap, 124 + dy, 14, 9),
        ]
        c = [run("n", 182 + gap, 112 + dy, 14, 10)]
        blocks = [{"type": 0, "lines": [{"spans": line}]} for line in [a, b, c]]
        layout = math_layout(blocks)
        return [layout[id(s)] for s in [a[2], b[1]]]

    assert attach() == ["= Y_{0}^{n}⨁Y_{2}^{n}", ""]
    assert attach(op="+") == ["= Y_{0}^{n}+Y_{2}^{n}", ""]
    for separated in [attach(gap=9), attach(dy=25), attach(op="")]:
        assert separated[0] == "= Y_{0}^{n}" and separated[1].endswith("Y_{2}^{n}")


def test_recover_table_math_inside_its_own_cell_only() -> None:
    from types import SimpleNamespace

    from ks_sidecar.parsers import _native_table_rows

    calls = []

    class Page:
        def get_text(self, kind, *, flags, clip):
            assert kind == "dict"
            calls.append(clip)
            accent = [run("ഥ", 102, 116, 20, 11), run("𝑿", 100, 120, 20, 14)]
            spans = {
                1: accent,
                2: [run("Τ", 120, 120, 20, 11), run("Ρ", 134, 120, 20, 12)],
                3: accent + [run("8", 125, 120, 20, 12)],
                4: [
                    run("Τ", 114, 119, 20, 11),
                    run("𝑷", 100, 120, 20, 14),
                    run("𝑸", 125, 120, 20, 14),
                ],
                5: [run("ഥ", 102, 116, 20, 11, "Arial")],
            }[clip[0]]
            bbox = (80, 90, 390, 130)
            return {
                "width": 960,
                "blocks": [
                    {"type": 0, "bbox": bbox, "lines": [{"bbox": bbox, "spans": spans}]}
                ],
            }

    cell = lambda n: (n, 90, 390, 130)
    table = SimpleNamespace(
        rows=[
            SimpleNamespace(
                cells=[cell(1), cell(2), cell(3), cell(4), cell(5), None, cell(8)]
            )
        ],
        extract=lambda: [["ഥ 𝑿", "ΤΡ", "ഥ 𝑿", "𝑷 Τ𝑸", "ഥ", "Τ", "OK"]],
    )
    assert _native_table_rows(Page(), table) == [
        [r"\overline{X}", "ΤΡ", "ഥ 𝑿", "P/Q", "ഥ", "Τ", "OK"]
    ]
    assert len(calls) == 5
    assert _native_table_rows(
        None, SimpleNamespace(extract=lambda: [["", " 4 "], [None, "Τ"]])
    ) == [
        ["", "4"],
        ["", "Τ"],
    ]


def test_table_math_handles_adjacent_headers_and_rejects_split_diagram_fragments() -> (
    None
):
    from types import SimpleNamespace

    from ks_sidecar.parsers import _native_table_rows

    class Page:
        def get_text(self, kind, *, flags, clip):
            line = {
                1: [run("ഥ", 102, 116, 20, 11), run("𝑹", 100, 120, 20, 14)],
                2: [run("𝑸", 100, 120, 20, 14), run("𝒏", 114, 112, 12, 6)],
                3: [
                    run("ഥ", 102, 116, 20, 11),
                    run("𝑿", 100, 120, 20, 14),
                    run("2", 140, 120, 20, 10),
                ],
                4: [run("ഥ", 102, 116, 20, 11)],
            }[clip[0]]
            bbox = (80, 90, 200, 130)
            return {
                "blocks": [
                    {"type": 0, "bbox": bbox, "lines": [{"spans": line, "bbox": bbox}]}
                ]
            }

    def table(first, second, a, b, nextrow):
        return SimpleNamespace(
            rows=[
                SimpleNamespace(cells=[(a, 0, 1, 2), (b, 0, 1, 2)]),
                SimpleNamespace(cells=[None, None]),
            ],
            extract=lambda: [[first, second], nextrow],
        )

    assert _native_table_rows(Page(), table("ഥ 𝑹", "𝑸𝒏", 1, 2, ["0", "1"])) == [
        [r"\overline{R}", r"Q^{n}"],
        ["0", "1"],
    ]
    # A drawing recognized as a table cut the accent off its base, or
    # included part of another cell. Keep the original page, not a second,
    # contradictory grid. Dense data without geometry is left alone.
    assert not _native_table_rows(Page(), table("ഥ", "", 4, 2, ["a", "b"]))
    assert not _native_table_rows(Page(), table("ഥ 𝑿", "", 3, 2, ["", "2"]))
    assert (
        _native_table_rows(Page(), table("ഥ 𝑿", "k", 3, 2, ["1", "2"]))[0][0] == "ഥ 𝑿"
    )


def test_layered_overlines_keep_the_whole_product_and_its_scripts() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def __init__(self, spans, bars):
            self.spans, self.bars = spans, bars

        def get_cdrawings(self):
            return [
                {"rect": (left, y, right, y), "items": [("l",)]}
                for left, y, right in self.bars
            ]

        def get_text(self, mode, *, flags):
            assert mode == "rawdict"
            data = []
            for s in self.spans:
                x, y = s["origin"]
                width = (s["bbox"][2] - x) / len(s["text"])
                chars = [
                    {
                        "c": c,
                        "origin": (x + i * width, y),
                        "bbox": (x + i * width, y - 12, x + (i + 1) * width, y + 2),
                    }
                    for i, c in enumerate(s["text"])
                ]
                data.append(dict(**s, chars=chars))
            return {"blocks": [{"type": 0, "lines": [{"spans": data}]}]}

    def render(lines, bars):
        blocks = [{"type": 0, "lines": [{"spans": line}]} for line in lines]
        spans = [s for line in lines for s in line]
        got = math_layout(blocks, Page(spans, bars))
        return "".join(got.get(id(s), s["text"]) for s in spans)

    # Three different negation scopes on one line: J times not Q^n,
    # the entire KQ^n, and K alone.
    scripts = [
        run("n", 157, 111, 12, 6),
        run("n", 207, 111, 12, 6),
        run("n", 257, 111, 12, 6),
    ]
    names = [
        run("F", 100, 120, 20, 12),
        run("JQ", 133, 120, 20, 24),
        run("KQ", 183, 120, 20, 24),
        run("KQ", 233, 120, 20, 24),
    ]
    signs = [
        run("=", 116, 120, 20, 12, "Symbol"),
        run("+", 167, 120, 20, 12, "Symbol"),
        run("+", 217, 120, 20, 12, "Symbol"),
    ]
    text = render(
        [scripts, names, signs], [(145, 99, 163), (183, 99, 213), (233, 101, 245)]
    )
    assert text == r"F=J\overline{Q^{n}}+\overline{KQ^{n}}+\overline{K}Q^{n}"

    nested = [
        run("= Y", 106, 120, 20, 30),
        run("0", 136, 124, 14, 8),
        run("∙Y", 148, 120, 20, 20),
        run("3", 168, 124, 14, 8),
    ]
    text = render([nested], [(126, 105, 144), (158, 105, 176), (126, 102, 176)])
    assert text == r"=\overline{\overline{Y_{0}}∙\overline{Y_{3}}}"

    # Display lettering and symbols may be painted in separate blocks.
    args = [
        run("F", 100, 120, 20, 12),
        run("A", 133, 120, 20, 12),
        run("B", 165, 120, 20, 12),
    ]
    ops = [run("=", 116, 120, 20, 12, "Symbol"), run("+", 149, 120, 20, 12, "Symbol")]
    assert render([args, ops], [(133, 102, 177)]) == r"F=\overline{A+B}"
    assert (
        render([args, ops], [(133, 102, 177), (133, 95, 177)])
        == r"F=\overline{\overline{A+B}}"
    )
    assert (
        render([args, ops], [(133, 102, 177), (133, 102, 177)]) == r"F=\overline{A+B}"
    )
    triple = render([args, ops], [(133, 102, 145), (133, 98, 145), (133, 94, 177)])
    assert triple == r"F=\overline{\overline{\overline{A}}+B}"
    # A caption rule well above the letters is not a negation.
    assert "overline" not in render([args, ops], [(133, 95, 177)])
    for bars in (
        [(110, 102, 180)],
        [(133, 123, 177)],
        [(118, 102, 177)],
        [(133, 102, 170)],
    ):
        assert "overline" not in render([args, ops], bars)


def test_cambria_overlay_applies_to_first_letter_only_and_preserves_real_tau() -> None:
    # The accent is painted separately, the variable is joined to more text.
    spans = [
        run("ഥ", 102, 116, 20, 11),
        run("𝑩𝑪+ 𝑫", 100, 120, 20, 55),
        run("Τ", 160, 120, 20, 11),
        run("𝑽", 172, 120, 20, 14),
    ]
    for text in read_spans(spans):
        assert r"\overline{B}C+ D" in text
        assert "Τ" in text and "/" not in text
    for text in read_spans(
        [run("ഥ", 107, 116, 20, 11), run("BCD", 100, 120, 20, 42, "Arial")]
    ):
        assert "ഥ" in text and "overline" not in text


def test_cambria_diagonal_follows_its_numerator_even_across_text_layers() -> None:
    pieces = [
        run("Τ", 114, 119, 20, 11),
        run("𝑷", 100, 120, 20, 14),
        run("ഥ", 126, 116, 20, 11),
        run("𝑸= 𝟏", 125, 120, 20, 52),
    ]
    for text in read_spans(pieces):
        assert r"P/\overline{Q}= 1" in text
        assert "Τ" not in text and "ഥ" not in text
    alone = [
        run("Τ", 114, 119, 20, 11),
        run("𝑷", 100, 120, 20, 14),
        run("𝑸", 158, 120, 20, 13),
    ]
    for text in read_spans(alone):
        assert "Τ" in text and "/" not in text


def test_cambria_in_span_overlay_and_diagonal_require_measured_glyph_positions() -> (
    None
):
    from ks_sidecar.pdf_math import math_layout

    a = run("ഥ𝑨𝑩", 81, 116, 20, 29)
    b = run("Τ", 226, 119, 20, 11)
    c = run("𝟏𝟐𝟑", 200, 120, 20, 50)
    d = run("𝟒", 250, 113, 15, 9)
    spans = [a, b, c, d]
    raw = [{"type": 0, "lines": [{"spans": spans}]}]

    class Sample:
        def __init__(self, offset: float) -> None:
            self.offset = offset

        def get_cdrawings(self) -> list[dict[str, Any]]:
            return []

        def get_text(self, mode: str, flags: int) -> dict[str, Any]:
            assert mode == "rawdict"

            def glyph(ch: str, x: float, y: float, width: float = 13) -> dict[str, Any]:
                return {
                    "c": ch,
                    "origin": (x, y),
                    "bbox": (x, y - 20, x + width, y + 1),
                }

            spans = [
                dict(
                    a,
                    chars=[
                        glyph("ഥ", 81, 116),
                        glyph("𝑨", 80 + self.offset, 120),
                        glyph("𝑩", 94, 120),
                    ],
                ),
                dict(
                    c,
                    chars=[
                        glyph("𝟏", 200, 120),
                        glyph("𝟐", 213, 120),
                        glyph("𝟑", 237 + self.offset, 120),
                    ],
                ),
            ]
            return {"blocks": [{"type": 0, "lines": [{"spans": spans}]}]}

    layout = math_layout(raw, Sample(0))
    assert layout[id(a)] == r"\overline{A}B"
    assert "".join(layout[id(s)] for s in spans[1:]) == "12/3^{4}"
    far = math_layout(raw, Sample(13))
    assert "ഥ" in far[id(a)] and "Τ" in far[id(b)]


def test_bar_covering_a_whole_control_name_is_not_a_sequence_of_negations() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [{"rect": (110, 103, 163, 104), "items": [("re",)]}]

        def get_text(self, mode: str, flags: int) -> dict[str, Any]:
            return {"blocks": []}

    a = run("LOAD", 110, 120, 20, 53)
    b = run("AB", 210, 120, 20, 26)
    layout = math_layout([{"type": 0, "lines": [{"spans": [a, b]}]}], Page())
    assert layout[id(a)] == r"\overline{LOAD}" and layout[id(b)] == "AB"


def test_geometric_accents_respect_parentheses_and_a_real_double_bar() -> None:
    from ks_sidecar.pdf_math import math_layout

    a = run("ഥഥ", 92, 113, 20, 11)
    b = run("𝑨𝑩", 90, 120, 20, 27)
    c = run("𝒎", 117, 113, 15, 11)

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return []

        def get_text(self, mode: str, flags: int) -> dict[str, Any]:
            chars = [
                {"c": "ഥ", "origin": (92, y), "bbox": (92, y - 20, 103, y)}
                for y in (113, 116)
            ]
            return {
                "blocks": [{"type": 0, "lines": [{"spans": [dict(a, chars=chars)]}]}]
            }

    layout = math_layout([{"type": 0, "lines": [{"spans": [a, b, c]}]}], Page())
    assert layout[id(a)] == "" and layout[id(b)] == r"\overline{\overline{A}}B^{m}"
    for text in read_spans(
        [run("ഥ", 92, 116, 20, 11), run("(𝑨𝑩+ C)", 90, 120, 20, 79)]
    ):
        assert r"(\overline{A}B+ C)" in text


def test_skew_fraction_recovers_the_denominator_exponent_and_balanced_numerator() -> (
    None
):
    from ks_sidecar.pdf_math import _cambria_slashes, _Run, math_layout

    slash = run("Τ", 112, 120, 20, 11)
    both = run("𝟑𝟓", 104, 114, 15, 27)
    power = run("𝒌", 131, 121, 12, 7)

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return []

        def get_text(self, mode: str, flags: int) -> dict[str, Any]:
            chars = [
                {"c": "𝟑", "origin": (104, 114), "bbox": (104, 99, 113, 116)},
                {"c": "𝟓", "origin": (122, 126), "bbox": (122, 111, 131, 128)},
            ]
            return {
                "blocks": [{"type": 0, "lines": [{"spans": [dict(both, chars=chars)]}]}]
            }

    layout = math_layout(
        [{"type": 0, "lines": [{"spans": [slash, both, power]}]}], Page()
    )
    assert "".join(layout.values()) == "3/5^{k}"

    pieces = [
        run("Τ", 162, 119, 20, 11),
        run("U", 100, 120, 20, 13),
        run("−V", 118, 120, 20, 34),
        run("I", 173, 120, 20, 9),
    ]
    runs = [
        _Run(span, span["text"], *span["origin"], span["bbox"][2], 20, 0)
        for span in pieces
    ]
    layout = {id(span): span["text"] for span in pieces}
    _cambria_slashes(runs, {}, layout, [(100, 103, 152, 124)])
    assert "".join(layout.values()) == "(U−V)/I"


def test_exponent_is_distinct_from_a_product_and_adjacent_constants() -> None:
    for text in read_spans(
        [
            run("𝟐", 110, 120, 20, 12),
            run("𝒌", 122, 113, 15, 10),
            run("−𝟏", 136, 120, 20, 25),
            run("𝑴= 𝟐𝒌", 201, 120, 20, 67),
        ]
    ):
        assert "2^{k}" in text and "−1" in text
        assert "2k" in text and text.count("^{") == 1


def test_subscript_runs_and_superscript_in_separate_block_attach_only_to_matching_base() -> (
    None
):
    first = [
        run("A", 80, 120, 24, 15),
        run("n", 95, 126, 16, 8),
        run("-1", 103, 126, 16, 13),
        run("= 𝑸", 146, 120, 20, 35),
        run("𝒌−𝟏", 181, 126, 15, 28),
    ]
    for text in read_spans(first, [run("𝒏", 181, 113, 15, 12)]):
        assert "A_{n-1}" in text
        assert "Q_{k−1}^{n}" in text


def test_unrelated_sizes_and_text_are_not_rewritten_as_math() -> None:
    for text in read_spans(
        [
            run("P", 80, 120, 14, 7, "Arial"),
            run("AGE", 87, 120, 11, 21, "Arial"),
            run("7", 108, 120, 14, 7, "Arial"),
            run("No.", 128, 120, 14, 20, "Arial"),
            run("2026", 245, 115, 10, 25, "Arial"),
        ]
    ):
        assert "P AGE 7 No. 2026" in text
        assert "^" not in text and "_{" not in text


def test_native_pdf_preserves_overline_but_not_an_underline() -> None:
    with pymupdf.open() as doc:
        page = doc.new_page(width=300, height=200)
        page.insert_text((80, 90), "Q", fontsize=20, fontname="tiro")
        page.draw_rect((80, 72, 94.4, 73), color=None, fill=(0, 0, 0))
        page.insert_text((100, 130), "W", fontsize=20, fontname="tiro")
        page.draw_rect((100, 132, 118.9, 133), color=None, fill=(0, 0, 0))
        result = _extract_pdf_page_markdown(doc, 0)
        assert r"\overline{Q}" in result
        assert "W" in result and r"\overline{W}" not in result


def test_native_pdf_preserves_paired_vector_parentheses() -> None:
    with pymupdf.open() as doc:
        page = doc.new_page(width=320, height=150)
        page.insert_text((36, 90), "N -   M + 1", fontsize=20, fontname="tiro")
        chars = page.get_text("rawdict")["blocks"][0]["lines"][0]["spans"][0]["chars"]
        begin = next(c["bbox"][0] for c in chars if c["c"] == "M")
        end = chars[-1]["bbox"][2]
        shape = page.new_shape()
        for x, sign in [(begin, -1), (end, 1)]:
            shape.draw_bezier(
                (x, 75), (x + 4 * sign, 77), (x + 6 * sign, 81), (x + 6 * sign, 84)
            )
            shape.draw_bezier(
                (x + 6 * sign, 84), (x + 6 * sign, 87), (x + 4 * sign, 91), (x, 93)
            )
            shape.draw_line((x, 93), (x, 92))
            shape.draw_bezier(
                (x, 92), (x + 3 * sign, 90), (x + 5 * sign, 87), (x + 5 * sign, 84)
            )
            shape.draw_bezier(
                (x + 5 * sign, 84), (x + 5 * sign, 81), (x + 3 * sign, 78), (x, 76)
            )
            shape.draw_line((x, 76), (x, 75))
        shape.finish(color=None, fill=(0, 0, 0))
        shape.commit()
        result = _extract_pdf_page_markdown(doc, 0)
        assert "N-(M+1)" in result.replace(" ", "")


def test_equation_editor_uses_glyph_geometry_not_pdf_paint_order() -> None:
    class EquationPage:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [
                {
                    "type": "s",
                    "rect": (148, 114, 194, 114),
                    "items": [("l", (148, 114), (194, 114))],
                }
            ]

    # Superscripts, numbers, variable, then operators. The PDF paints by font.
    tokens = [
        run("3", 173, 128, 12, 7),
        run("2", 212, 111, 12, 7),
        run("4", 166, 105, 20, 10),
        run("2", 161, 137, 20, 12),
        run("2", 201, 120, 20, 11),
        run("2", 258, 120, 20, 11),
        run("o", 93, 125, 12, 7),
        run("V", 80, 120, 20, 13),
        run("−", 154, 105, 20, 12),
        run("= −", 106, 120, 20, 28),
        run("=", 228, 120, 20, 15),
    ]
    block = {
        "type": 0,
        "bbox": (80, 83, 270, 140),
        "lines": [
            {"bbox": s["bbox"], "spans": [s], "dir": (1.0, 4.08e-8)} for s in tokens
        ],
    }
    data = {"width": 960, "blocks": [block]}
    for result in _extract_pdf_page_markdown_from_dict(data, EquationPage()):
        assert r"V_{o}=−\frac{−4}{2^{3}}2^{2}=2" in result.replace(" ", "")


def test_distributed_fraction_layers_keep_all_factors_indices_and_powers() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [{"type": "s", "rect": (120, 115, 176, 115), "items": [("l",)]}]

    # Equation Editor paints numbers, indices and principal symbols in different blocks.
    layers = [
        [
            run("2", 132, 126, 12, 7),
            run("3", 191, 125, 12, 7),
            run("3", 223, 111, 12, 7),
            run("2", 121, 135, 20, 11),
            run("2", 212, 120, 20, 11),
        ],
        [
            run("REF", 132, 112, 12, 22),
            run("F", 168, 112, 12, 7),
            run("O", 85, 125, 12, 7),
        ],
        [
            run("V", 120, 107, 20, 12),
            run("R", 156, 107, 20, 12),
            run("v", 73, 120, 20, 12),
            run("d", 179, 120, 20, 12),
            run("R", 141, 135, 20, 12),
            run("=−", 95, 120, 20, 23),
            run("×", 200, 120, 20, 10),
        ],
    ]

    def read():
        blocks = [
            {"type": 0, "lines": [{"spans": [s]} for s in tokens]} for tokens in layers
        ]
        result = math_layout(blocks, Page())
        return "".join(result[id(s)] for tokens in layers for s in tokens)

    assert read() == r"v_{O}=−\frac{V_{REF}R_{F}}{2^{2}R}d_{3}×2^{3}"
    # A colliding cell makes the row ambiguous. Do not publish a fraction
    # with lost factors or a dangling multiplication sign.
    layers[0].append(run("9", 121, 135, 20, 11))
    broken = read()
    assert r"\frac{VR}{R}" not in broken
    assert "9" in broken


def test_distributed_sum_separates_aligned_fraction_bars_and_keeps_the_intro() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [
                {"type": "s", "rect": (x, 115, x + 32, 115), "items": [("l",)]}
                for x in (120, 196)
            ]

    layers = [
        [run("则：", 56, 120, 20, 38, "KaiTi")],
        [run("1", 164, 125, 12, 7), run("0", 241, 125, 12, 7)],
        [
            run("V", 120, 107, 20, 12),
            run("V", 196, 107, 20, 12),
            run("d", 153, 120, 20, 11),
            run("d", 230, 120, 20, 11),
        ],
        [
            run("R", 129, 135, 20, 12),
            run("2", 200, 135, 20, 12),
            run("R", 212, 135, 20, 12),
        ],
        [run("=", 101, 120, 20, 12), run("+", 178, 120, 20, 12)],
    ]
    blocks = [
        {"type": 0, "lines": [{"spans": [s]} for s in tokens]} for tokens in layers
    ]
    result = math_layout(blocks, Page())
    assert result[id(layers[0][0])] == "则："
    assert (
        "".join(result[id(s)] for layer in layers[1:] for s in layer)
        == r"=\frac{V}{R}d_{1}+\frac{V}{2R}d_{0}"
    )


def test_native_cambria_fraction_after_operator_respects_both_baselines() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [{"type": "f", "rect": (120, 114, 154, 115.4), "items": [("re",)]}]

    def render(sign: str = "−", shift: int = 0, over: bool = False) -> str:
        pre = run(sign, 101, 120, 20, 16)
        top = [run("Z", 120, 109, 14, 10), run("max", 130, 112, 11, 24)]
        bottom = [run("3", 129 + shift, 131, 14, 9), run("k", 138 + shift, 126, 11, 8)]
        if over:
            top.append(run("X", 125, 119, 14, 10))
        blocks = [
            {"type": 0, "lines": [{"spans": row}]} for row in [[pre], bottom, top]
        ]
        out = math_layout(blocks, Page())
        return "".join(out[id(s)] for s in [pre, *top, *bottom])

    assert render() == r"−\frac{Z_{max}}{3^{k}}"
    assert render("=") == r"=\frac{Z_{max}}{3^{k}}"
    assert r"\frac" not in render("X")
    assert r"\frac" not in render(shift=9)
    assert r"\frac" not in render(over=True)


def test_native_fraction_chain_in_one_line_reassembles_only_the_matching_right_bracket() -> (
    None
):
    from ks_sidecar.pdf_math import math_layout

    class Page:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [
                {"type": "f", "rect": (x, 114, x + 34, 115.4), "items": [("re",)]}
                for x in [120, 180]
            ]

    signs = [run("=", 101, 120, 20, 16), run("=", 159, 120, 20, 16)]
    parts = [
        run("1", 132, 109, 14, 10),
        run("(B", 120, 131, 14, 15),
        run("−1", 135, 131, 14, 13),
        run("ሻ", 148, 131, 14, 6),
        run("1", 192, 109, 14, 10),
        run("5", 192, 131, 14, 10),
    ]
    extra = run("ሻ", 45, 205, 14, 6)
    blocks = [
        {"type": 0, "lines": [{"spans": [span]}]} for span in signs + parts + [extra]
    ]
    result = math_layout(blocks, Page())
    assert result[id(signs[0])] == r"=\frac{1}{(B−1)}=\frac{1}{5}"
    assert result[id(signs[1])] == ""
    assert result[id(extra)] == "ሻ"
    parts[1]["text"] = "B"
    assert "ሻ" in math_layout(blocks, Page()).values()


def test_related_symbolic_and_numeric_fractions_split_across_pdf_blocks() -> None:
    from ks_sidecar.pdf_math import math_layout

    class Fractions:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [
                {
                    "type": "s",
                    "rect": (x, 114, x + 64, 114),
                    "items": [("l", (x, 114), (x + 64, 114))],
                }
                for x in [120, 210]
            ]

    blocks = [
        [
            run("max", 157, 110, 12, 21),
            run("2", 211, 135, 20, 11),
            run("300", 214, 106, 20, 33),
            run("15", 237, 135, 20, 20),
            run("10", 303, 120, 20, 20),
        ],
        [
            run("OH", 141, 110, 12, 15),
            run("IH", 161, 140, 12, 16),
            run("OH", 89, 125, 12, 14),
        ],
        [
            run("N", 75, 120, 20, 14),
            run("I", 132, 105, 20, 8),
            run("I", 151, 135, 20, 8),
            run("2", 122, 135, 20, 11),
            run("A", 259, 106, 20, 12),
            run("A", 264, 135, 20, 11),
        ],
        [
            run("=", 106, 120, 20, 11),
            run("=", 191, 120, 20, 11),
            run("\uf0bb", 282, 120, 20, 12, "SymbolMT"),
            run("\uf06d", 247, 106, 20, 14, "SymbolMT"),
            run("\uf06d", 257, 135, 20, 11, "SymbolMT"),
            run("×", 134, 135, 20, 12),
            run("×", 223, 135, 20, 12),
        ],
        [run("unrelated", 53, 72, 18, 120, "Arial")],
    ]
    raw = [{"type": 0, "lines": [{"spans": [s]} for s in b]} for b in blocks]
    result = math_layout(raw, Fractions())
    assert (
        r"N_{OH}=\frac{I_{OHmax}}{2×I_{IH}}=\frac{300μA}{2×15μA}≈10" in result.values()
    )
    assert result[id(blocks[-1][0])] == "unrelated"

    class Absolute(Fractions):
        lines = (117.5, 186.5)

        def get_cdrawings(self) -> list[dict[str, Any]]:
            return super().get_cdrawings() + [
                {
                    "type": "s",
                    "rect": (x, 86, x, 142),
                    "items": [("l", (x, 86), (x, 142))],
                }
                for x in self.lines
            ]

    bounded = Absolute()
    result = math_layout(raw, bounded)
    assert (
        r"N_{OH}=\lvert\frac{I_{OHmax}}{2×I_{IH}}\rvert=\frac{300μA}{2×15μA}≈10"
        in result.values()
    )
    bounded.lines = (117.5,)
    assert not any(r"\lvert" in v for v in math_layout(raw, bounded).values())
    # If two unrelated quotients have no equality between them, keep each
    # line intact instead of inventing a chain of equations.
    blocks[3][1]["text"] = "?"
    result = math_layout(raw, Fractions())
    assert all(text.count(r"\frac") < 2 for text in result.values())


def test_math_decorations_do_not_replace_neighboring_scripts_in_prose() -> None:
    first = [
        run("ഥ", 114, 116, 20, 8),
        run("𝑿", 111, 120, 20, 13),
        run("𝟐", 124, 125, 15, 9),
    ]
    for text in read_spans(first + [run("ഥ", 165, 120, 20, 13, "NotoSansMalayalam")]):
        assert r"\overline{X_{2}}" in text and text.count("ഥ") == 1


def test_glyphs_in_a_single_span_keep_their_own_negations() -> None:
    with pymupdf.open() as doc:
        page = doc.new_page(width=320, height=190)
        page.insert_text((40, 92), "BCD", fontsize=20, fontname="tiro")
        page.insert_text((40, 151), "BCD", fontsize=20, fontname="tiro")
        rows = page.get_text("rawdict")["blocks"]
        first, second = (row["lines"][0]["spans"][0]["chars"] for row in rows)
        for i in (0, 2):
            x, _, end, _ = first[i]["bbox"]
            page.draw_line((x, 74), (end, 74), width=0.8)
        # A single long border must not turn into three independent marks.
        page.draw_line((second[0]["bbox"][0], 133), (second[2]["bbox"][2], 133))
        result = _extract_pdf_page_markdown(doc, 0)
        assert r"\overline{B}C\overline{D}" in result
        assert result.count(r"\overline{") == 2


def test_boolean_equation_combines_font_layers_in_reading_order() -> None:
    class LogicPage:
        def get_cdrawings(self) -> list[dict[str, Any]]:
            return [
                {
                    "type": "s",
                    "rect": (160, 101, 172, 101),
                    "items": [("l", (160, 101), (172, 101))],
                }
            ]

    # Indices first, then variables, then dots and signs. All on one baseline.
    tokens = [
        run("0", 95, 125, 12, 7),
        run("2", 136, 125, 12, 7),
        run("m", 80, 120, 20, 15),
        run("m", 121, 120, 20, 15),
        run("A", 160, 120, 20, 12),
        run("B", 184, 120, 20, 12),
        run("+", 105, 120, 20, 11, "SymbolMT"),
        run("=", 146, 120, 20, 11, "SymbolMT"),
        run("\uf0d7", 176, 120, 20, 5, "SymbolMT"),
    ]
    block = {
        "type": 0,
        "bbox": (80, 91, 200, 140),
        "lines": [{"bbox": s["bbox"], "spans": [s]} for s in tokens],
    }
    for result in _extract_pdf_page_markdown_from_dict(
        {"width": 960, "blocks": [block]}, LogicPage()
    ):
        assert r"m_{0}+m_{2}=\overline{A}·B" in result.replace(" ", "")


def test_minterm_sums_keep_indices_and_distinguish_dont_cares() -> None:
    from ks_sidecar.pdf_math import math_layout

    # Variables, operators and tall summations are separate font layers.
    tokens = [
        run("F(A,B)", 20, 120, 20, 58),
        run("m", 121, 120, 20, 15),
        run("(1,2)", 139, 120, 20, 46),
        run("(3)", 237, 120, 20, 25),
        run("\uf066", 225, 120, 20, 12, "SymbolMT"),
        run("=", 82, 120, 20, 12, "SymbolMT"),
        run("+", 189, 120, 20, 12, "SymbolMT"),
        run("\uf0e5", 98, 125, 30, 22, "SymbolMT"),
        run("\uf0e5", 202, 125, 30, 21, "SymbolMT"),
    ]
    result = math_layout([{"type": 0, "lines": [{"spans": [s]} for s in tokens]}])
    assert "".join(result[id(token)] for token in tokens) == "F(A,B)=∑m(1,2)+∑ϕ(3)"
    cross = run("\uf0cf", 50, 100, 18, 9, "Wingdings2")
    untouched = run("\uf0cf", 120, 100, 18, 9, "Other")
    rendered = math_layout([{"type": 0, "lines": [{"spans": [cross, untouched]}]}])
    assert rendered[id(cross)] == "×" and rendered[id(untouched)] == "\uf0cf"


def test_large_math_symbols_are_not_promoted_to_section_titles() -> None:
    doc, _ = read_spans(
        [run("F′=(A+B)(C+D)", 80, 100, 28, 175, "SymbolMT")],
        [run("First definition", 80, 148, 19, 100)],
        [run("Second definition", 80, 170, 19, 115)],
    )
    assert "F′=(A+B)(C+D)" in doc
    assert "## F′" not in doc
    doc, _ = read_spans(
        [run("F(A,B)=∑m(1,2)", 80, 100, 28, 175)],
        [run("Intro", 80, 145, 17, 48)],
        [run("Body", 80, 170, 17, 50)],
    )
    assert "## F(" not in doc


def test_layered_xor_preserves_label_and_symbol_operators() -> None:
    from ks_sidecar.pdf_math import math_layout

    tokens = [
        run("表示式", 64, 118, 18, 49, "SimSun"),
        run("F", 120, 120, 20, 11),
        run("A", 152, 120, 20, 12),
        run("B", 189, 120, 20, 12),
        run("=", 136, 120, 20, 12, "SymbolMT"),
        run("\uf0c5", 168, 120, 20, 17, "SymbolMT"),
    ]
    block = {"type": 0, "lines": [{"spans": [s]} for s in tokens]}
    result = math_layout([block])
    assert result[id(tokens[0])] == "表示式"
    assert "".join(result[id(token)] for token in tokens[1:]) == "F=A⊕B"


def test_layered_rows_respect_separate_baselines_prime_and_parentheses() -> None:
    from ks_sidecar.pdf_math import math_layout

    tokens = [
        run("F", 120, 120, 20, 11),
        run("A", 152, 120, 20, 12),
        run("B", 185, 120, 20, 12),
        run("C", 205, 120, 20, 12),
        run("=", 136, 120, 20, 12, "SymbolMT"),
        run("+", 168, 120, 20, 12, "SymbolMT"),
        run("(", 180, 162.2, 26.7, 7, "SymbolMT"),
        run(")", 236, 162.2, 26.7, 7, "SymbolMT"),
        run("F", 120, 159, 20, 11),
        run("A", 160, 159, 20, 12),
        run("B", 191, 159, 20, 12),
        run("C", 220, 159, 20, 12),
        run("\uf0a2=", 134, 157.6, 20, 20, "SymbolMT"),
        run("+", 205, 159, 20, 12, "SymbolMT"),
    ]
    block = {"type": 0, "lines": [{"spans": [s]} for s in tokens]}
    result = math_layout([block])
    assert [result[id(token)] for token in tokens if result[id(token)]] == [
        "F=A+BC",
        "F′=A(B+C)",
    ]


def test_math_image_dot_is_not_blindly_inserted_for_any_ring() -> None:
    from ks_sidecar.pdf_math import math_layout

    tokens = [
        run("F", 100, 120, 20, 11),
        run("A", 132, 120, 20, 12),
        run("B", 165, 120, 20, 12),
        run("=", 116, 120, 20, 11, "SymbolMT"),
        run("=", 181, 120, 20, 11, "SymbolMT"),
        run("C", 196, 120, 20, 12),
    ]
    blocks = [{"type": 0, "lines": [{"spans": [s]} for s in tokens]}]

    class Drawing:
        def __init__(self, page):
            self.get_cdrawings = page.get_cdrawings
            self.get_pixmap = page.get_pixmap

        def get_text(self, mode, *, flags):
            spans = [dict(s, chars=[s]) for s in tokens]
            return {"blocks": [{"type": 0, "lines": [{"spans": spans}]}]}

    for shape in ("blank", "circle", "cross", "dot", "dot only", "dot near border"):
        with pymupdf.open() as doc:
            p = doc.new_page(width=280, height=170)
            p.draw_line((196, 103), (208, 103))
            center = (154.5, 115)
            if shape not in ("blank", "dot only"):
                p.draw_circle(center, 6.8, width=1.4)
            if shape == "dot near border":
                p.draw_line((125, 123.8), (215, 123.8))
            if shape.startswith("dot"):
                p.draw_circle(center, 1.5, color=None, fill=(0, 0, 0))
            elif shape == "cross":
                p.draw_line((149, 115), (160, 115))
                p.draw_line((154.5, 109.5), (154.5, 120.5))
            rendered = math_layout(blocks, Drawing(p))
            value = "".join(rendered[id(s)] for s in tokens)
            if shape in ("dot", "dot near border"):
                assert value == r"F=A⊙B=\overline{C}"
            else:
                assert "⊙" not in value and "F=AB" not in value


def test_empty_space_cannot_be_used_as_an_implicit_product_or_a_joiner() -> None:
    from ks_sidecar.pdf_math import math_layout

    # The operator between A and B was embedded as a drawing, not a text glyph.
    tokens = [
        run("F", 100, 120, 20, 11),
        run("A", 132, 120, 20, 12),
        run("B", 165, 120, 20, 12),
        run("AB", 197, 120, 20, 24),
        run("=", 116, 120, 20, 11, "SymbolMT"),
        run("=", 181, 120, 20, 11, "SymbolMT"),
    ]
    result = math_layout([{"type": 0, "lines": [{"spans": [s]} for s in tokens]}])
    assert [result[id(s)] for s in tokens] == [s["text"] for s in tokens]


def test_layered_unknown_operator_or_unbalanced_row_is_left_in_original_order() -> None:
    from ks_sidecar.pdf_math import math_layout

    for operator in ["(", "\uf0ee", "😺"]:
        tokens = [
            run("F", 120, 120, 20, 11),
            run("A", 152, 120, 20, 12),
            run("B", 189, 120, 20, 12),
            run("=", 136, 120, 20, 12, "SymbolMT"),
            run(operator, 168, 120, 20, 12, "SymbolMT"),
        ]
        result = math_layout([{"type": 0, "lines": [{"spans": [s]} for s in tokens]}])
        assert result[id(tokens[0])] == "F"
        assert result[id(tokens[-1])] == operator
