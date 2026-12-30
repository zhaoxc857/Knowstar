"""Resolve overprinted single-bit table cells without guessing a truth table."""

from __future__ import annotations

import itertools
import re
from typing import Any


def _covers(path: dict[str, Any], ink: Any) -> bool:
    if ink not in path["rect"]:
        return False
    parts = path["items"]
    if len(parts) == 1 and parts[0][0] == "re":
        return ink in parts[0][1]
    # Office often paints a rounded white box over the old value. Its
    # bounding rectangle alone would include the uncovered corners. Test
    # against the inscribed polygon through the four lines and arc midpoints.
    if parts and parts[0][0] == "l":
        parts = parts[1:] + parts[:1]
    if [part[0] for part in parts] != ["c", "l"] * 4:
        return False
    vertices = []
    for i in range(0, 8, 2):
        _, a, b, c, d = parts[i]
        if parts[i - 1][-1] != a or parts[i + 1][1] != d:
            return False
        if not ((a.x == b.x and c.y == d.y) or (a.y == b.y and c.x == d.x)):
            return False
        vertices.extend((a, (a + b * 3 + c * 3 + d) / 8, d))
    sides = list(itertools.pairwise([*vertices, vertices[0]]))
    corners = (ink.tl, ink.tr, ink.bl, ink.br)
    cross = [
        (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
        for a, b in sides
        for p in corners
    ]
    return min(cross) >= 0 or max(cross) <= 0


def restore_overprinted_bits(page: Any, table: Any, rows: list[list[str]]) -> None:
    """Keep the last visible glyph only when geometry and paint order agree."""
    if not 3 <= len(rows) <= 64 or not 3 <= len(rows[0]) <= 32:
        return
    cells = [value for row in rows for value in row if value]
    if sum(value in {"0", "1", "X", "x"} for value in cells) < len(cells) / 2:
        return
    candidates = [
        (i, j, value)
        for i, row in enumerate(rows)
        for j, value in enumerate(row)
        if re.fullmatch("[01xX]{2}", value)
    ]
    if not 1 <= len(candidates) <= 64 or not hasattr(table, "rows"):
        return
    import pymupdf

    traces = page.get_texttrace()
    if len(traces) > 4096:
        return
    covers = [
        path
        for path in page.get_drawings()
        if path["type"] in ("f", "fs")
        and path["fill_opacity"] == 1
        and path["fill"] == (1.0, 1.0, 1.0)
    ]
    bounds = page.get_bboxlog()
    for i, j, value in candidates:
        box = table.rows[i].cells[j]
        if not box:
            continue
        cell = pymupdf.Rect(box)
        runs = [r for r in traces if cell.contains(r["bbox"])]
        if not 2 <= len(runs) <= 6 or any(
            len(r["chars"]) != 1 or r["type"] != 0 or r["opacity"] != 1 for r in runs
        ):
            continue
        runs.sort(key=lambda r: r["seqno"])
        chars = [chr(r["chars"][0][0]) for r in runs]
        if set(chars) != set(value):
            continue
        last = pymupdf.Rect(runs[-1]["bbox"])
        # Distinct, adjacent bits (such as a Gray code 01) must remain two bits.
        for char, run in zip(chars[:-1], runs[:-1], strict=True):
            old = pymupdf.Rect(run["bbox"])
            overlap = old & last
            if overlap.width < 0.5 * max(
                old.width, last.width
            ) or overlap.height < 0.75 * max(old.height, last.height):
                break
            if char == chars[-1]:
                continue
            seq = run["seqno"]
            if bounds[seq][0] != "fill-text" or not any(
                seq < cover["seqno"] < runs[-1]["seqno"]
                and _covers(cover, pymupdf.Rect(bounds[seq][1]))
                for cover in covers
            ):
                break
        else:
            rows[i][j] = chars[-1]
