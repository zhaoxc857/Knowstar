"""Read ruled timing tables whose clock edges and polarity marks are drawings.

A text-only table detector can put multiple states in one row or leave the
clock column out. Accept a replacement only if every input is visible and
every empty clock cell contains an unambiguous arrow with its own stem.
"""

from __future__ import annotations

import itertools
import re
from dataclasses import dataclass
from typing import Any

Box = tuple[float, float, float, float]
Span = dict[str, Any]
_CLOCK = re.compile(r"(?:CLK|CP|CK)[A-Z0-9]{0,4}")


@dataclass
class ClockTable:
    bbox: Box
    rows: list[list[str]]
    spans: set[int]


def _edge(path: Span, stems: list[Box]) -> tuple[float, float, str] | None:
    if path.get("type") not in ("f", "fs") or path.get("fill_opacity", 0) < 0.95:
        return None
    parts = path["items"]
    if "".join(p[0] for p in parts) not in ("lll", "lcl", "ll") or not path.get("fill"):
        return None
    if min(path["fill"]) > 0.9:
        return None
    a, b, c, d = path["rect"]
    h = d - b
    if h < 2 or not 0.55 * h <= c - a <= 1.6 * h:
        return None
    # All three vertices must lie at the tip or either end of the base.
    # A square, hollow arrow or truncated leader must not fill a clock cell.
    x = (a + c) / 2
    points = [parts[0][1], *(item[-1] for item in parts)]
    for y, direction, symbol in [(b, 1, "↑"), (d, -1, "↓")]:
        corners = [(x, y), (a, y + direction * h), (c, y + direction * h)]
        if not all(
            any(abs(px - cx) + abs(py - cy) < h * 0.08 for px, py in points)
            for cx, cy in corners
        ):
            continue
        for u, v, _, w in stems:
            near, far = (v, w) if direction > 0 else (w, v)
            if (
                abs(u - x) < h * 0.1
                and 0.5 * h < (near - y) * direction < 1.15 * h
                and 1.6 * h < (far - y) * direction < 4 * h
            ):
                return x, (y + far) / 2, symbol
    return None


def _label(span: Span, bars: list[Box]) -> str:
    text = span["text"].strip()
    if not re.fullmatch("[A-Z]{1,10}", text):
        return text
    x, y = span["origin"]
    right, em = span["bbox"][2], span["size"]
    for a, _, c, d in bars:
        if (
            0.62 * em < y - d < 1.13 * em
            and abs(x - a) < 0.23 * em and abs(right - c) < 0.27 * em
            and c - a > 0.79 * (right - x)
        ):
            return r"\overline{" + text + "}"
    return text


def _columns(header: list[Span], bars: list[Box], em: float) -> list[tuple[float, str]]:
    columns: list[tuple[float, str]] = []
    i = 0
    while i < len(header):
        base = header[i]
        i += 1
        left, y = base["origin"]
        right = base["bbox"][2]
        value = _label(base, bars)
        if value.endswith("/") and i < len(header) and abs(header[i]["origin"][0] - right) < em * 0.4:
            value += _label(header[i], bars)
            right = header[i]["bbox"][2]
            i += 1
        if i < len(header):
            sub = header[i]
            if (
                0.45 * em <= sub["size"] <= 0.76 * em
                and abs(sub["origin"][0] - right) < 0.16 * em
                and 0.13 * em < sub["origin"][1] - y < 0.36 * em
                and re.fullmatch("[A-Z0-9]", sub["text"].strip())
            ):
                value += "_{" + sub["text"].strip() + "}"
                right = sub["bbox"][2]
                i += 1
        # Several output bits can share one output cell with a state label.
        if columns and "_{" in value and "_{" in columns[-1][1]:
            columns[-1] = (columns[-1][0], columns[-1][1] + " " + value)
        else:
            columns.append(((left + right) / 2, value))
    return columns


def _read(
    bounds: Box, step: float, em: float, spans: list[Span],
    rules: list[Box], edges: list[tuple[float, float, str]],
) -> ClockTable | None:
    left, top, right, bottom = bounds
    bands: list[list[Span]] = [[] for _ in range(round((bottom - top) / step))]
    bars = rules.copy()
    used: set[int] = set()
    for s in spans:
        x, y = s["origin"]
        if not (left - 0.1 * em <= x <= right + 1.5 * em and top <= y < bottom):
            continue
        band = int((y - top) / step)
        if band >= len(bands):
            return None
        used.add(id(s))
        if band == 0 and re.fullmatch("_{2,}", s["text"].strip()):
            bars.append((x, y, s["bbox"][2], y))
        else:
            bands[band].append(s)
    for group in bands:
        group.sort(key=lambda s: s["origin"][0])
    for mark in bars[len(rules):]:
        if not any(_label(s, [mark]) != s["text"].strip() for s in bands[0]):
            return None  # Preserve unrelated underscore runs.
    columns = _columns(bands[0], bars, em)
    if not 3 <= len(columns) <= 32 or any(
        b - a < em for (a, _), (b, _) in itertools.pairwise(columns)
    ):
        return None
    clocks = [i for i, (_, text) in enumerate(columns[:-1]) if _CLOCK.fullmatch(text)]
    if not clocks:
        return None
    rows = [[label for _, label in columns]]
    arrows = 0
    for i, group in enumerate(bands[1:], 1):
        mid_y = top + step * (i + 0.5)
        row = []
        for j, (x, _) in enumerate(columns[:-1]):
            marks = [v for a, b, v in edges if abs(x - a) < 0.55 * em and abs(mid_y - b) < 0.38 * step]
            if marks:
                if j not in clocks or len(marks) != 1:
                    return None
                row.append(marks[0])
                arrows += 1
                continue
            if not group:
                return None
            bit = group.pop(0)
            center = (bit["bbox"][0] + bit["bbox"][2]) / 2
            value = bit["text"].strip()
            if abs(x - center) > 0.55 * em or not re.fullmatch(r"[01a-zA-Z]", value):
                return None
            row.append(value)
        if not group or group[0]["origin"][0] < columns[-2][0] + 0.55 * em:
            return None
        row.append("".join(_label(s, bars) for s in group))
        rows.append(row)
    if not arrows:
        return None
    return ClockTable(bounds, rows, used)


def clock_tables(page: Any, data: dict[str, Any]) -> list[ClockTable]:
    spans = [
        s for block in data.get("blocks", []) for line in block.get("lines", [])
        for s in line.get("spans", []) if s["text"].strip()
    ]
    clocks = [s for s in spans if _CLOCK.fullmatch(s["text"].strip())]
    if not 1 <= len(clocks) <= 12 or len(spans) > 4096:
        return []
    paths = [d for d in page.get_cdrawings() if "rect" in d]
    if len(paths) > 4096:
        return []
    lines = [
        path["rect"] for path in paths
        if path["type"] == "s" and len(path["items"]) == 1
        and path["items"][0][0] == "l" and path.get("stroke_opacity", 0) >= 0.95
        and path.get("color") and min(path["color"]) <= 0.9
    ]
    stems = [line for line in lines if line[2] - line[0] < 0.35 < line[3] - line[1]]
    edges = [e for path in paths if (e := _edge(path, stems))]
    if not edges:
        return []
    horizontal = sorted((line for line in lines if line[3] - line[1] < 0.35), key=lambda line: line[1])
    tables: list[ClockTable] = []
    for clock in clocks:
        if any(id(clock) in table.spans for table in tables):
            continue
        x, y = clock["origin"]
        em = clock["size"]
        rules = [r for r in horizontal if r[0] <= x < r[2] and r[2] - r[0] >= 8 * em]
        before = [r for r in rules if 0.85 * em < y - r[1] < 1.55 * em]
        if len(before) != 1:
            continue
        left, top, right, _ = before[0]
        below = [
            r[1] for r in rules if r[1] > y and abs(r[0] - left) < 0.15 * em
            and abs(r[2] - right) < 0.15 * em
        ]
        if len(below) < 2:
            continue
        step = below[0] - top
        height = below[-1] - top
        if not 1.3 * em <= step <= 2.5 * em or not 3 <= round(height / step) <= 64:
            continue
        if abs(height / step - round(height / step)) > 0.08:
            continue
        bounds = (left, top, right, below[-1])
        found = _read(bounds, step, em, spans, horizontal, edges)
        if found and all(found.spans.isdisjoint(t.spans) for t in tables):
            tables.append(found)
    return tables
