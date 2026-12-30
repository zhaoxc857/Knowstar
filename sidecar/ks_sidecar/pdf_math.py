"""Recover inline math when a slide stores scripts and delimiters separately.

Only high-confidence spatial matches are used. Page text, crop coordinates and
the original glyph dictionaries stay intact for garble detection and the reader.
"""

from __future__ import annotations

import itertools
import logging
import re
import unicodedata
from collections.abc import Iterable
from dataclasses import dataclass, field, replace
from typing import Any

logger = logging.getLogger(__name__)
_MATH_ALPHA = re.compile("[\U0001d400-\U0001d7ff]")
_SCRIPT = re.compile(r"[A-Za-z0-9Α-ω+−=,()\-]{1,16}")
_BASE = re.compile(r"[a-zA-Z0-9Α-ω)\]]$")
_SYMBOL = str.maketrans(
    {
        "\uf0c5": "⊕",
        "\uf0a2": "′",
        "\uf0e5": "∑",
        "\uf066": "ϕ",
        "\uf0d7": "·",
        "\uf07e": "~",
        "\uf02d": "−",
        "\uf0b4": "×",
        "\uf0b8": "÷",
        "\uf0b3": "≥",
        "\uf0a3": "≤",
        "\uf0b9": "≠",
        "\uf0b1": "±",
        "\uf057": "Ω",
        "\uf06d": "μ",
        "\uf0bb": "≈",
        "\uf03c": "<",
        "\uf03e": ">",
        "\uf053": "Σ",
        "\uf06a": "φ",
        "\uf070": "π",
        "\uf0d1": "∇",
        "\uf0d5": "∏",
        "\uf0de": "⇒",
    }
)
_TABLE_BRACES = str.maketrans(
    {
        "\uf0ec": "⎧",
        "\uf0ed": "⎨",
        "\uf0ee": "⎩",
        "\uf0ef": "⎪",
    }
)
Box = tuple[float, float, float, float]


def _plain(text: str, font: str) -> str:
    name = font.split("+")[-1].lower()
    if "symbol" in name:
        text = text.translate(_SYMBOL)
    elif name == "cambriamath" and text.count("(") == text.count(")") + text.count("ሻ"):
        # CID 4667 is a closing parenthesis in Office's embedded math face.
        text = text.replace("ሻ", ")")
    elif name == "wingdings3":
        text = text.replace("\uf0d2", "→")
    elif name in ("wingdings", "wingdings-regular"):
        text = text.replace("\uf070", "•")
    elif name == "wingdings2":
        text = text.replace("\uf0cf", "×")
    return _MATH_ALPHA.sub(lambda m: unicodedata.normalize("NFKC", m[0]), text)


def normalize_table_symbols(
    rows: list[list[str]], blocks: Iterable[dict[str, Any]]
) -> list[list[str]]:
    """PyMuPDF's table cells drop spans and can leave private-use font codes.

    A code point can mean different things in two fonts on the same page.
    Translate it only if every observed use on this page has the same value.
    """
    symbols: dict[str, set[str]] = {}
    for block in blocks:
        for line in block.get("lines", ()):
            for span in line.get("spans", ()):
                font = span.get("font", "")
                for char in span.get("text", ""):
                    if "\ue000" <= char <= "\uf8ff" or char == "ሻ":
                        value = _plain(char, font)
                        if font.split("+")[-1].lower() in ("symbol", "symbolmt"):
                            value = value.translate(_TABLE_BRACES)
                        if char == "ሻ" and font.split("+")[-1].lower() == "cambriamath":
                            value = ")"
                        symbols.setdefault(char, set()).add(value)
    replacements = str.maketrans(
        {c: next(iter(values)) for c, values in symbols.items() if len(values) == 1}
    )

    def normalize(cell: str) -> str:
        # Preserve unmatched accent layers for later visual verification.
        if "ഥ" in cell or "ത" in cell or "Τ" in cell:
            return cell
        return _plain(cell.translate(replacements), "")

    return [[normalize(cell) for cell in row] for row in rows]


@dataclass
class _Run:
    span: dict[str, Any]
    text: str
    x: float
    y: float
    right: float
    size: float
    line: int
    sub: list[_Run] = field(default_factory=list)
    sup: list[_Run] = field(default_factory=list)
    consumed: bool = False
    accent: bool = False

    def script_for(self, base: _Run) -> list[_Run] | None:
        if base.consumed or not (0.44 <= self.size / base.size <= 0.86):
            return None
        if not _BASE.search(base.text.rstrip()):
            return None
        dy = (self.y - base.y) / base.size
        if not (0.13 <= dy <= 0.43 or -0.65 <= dy <= -0.15):
            return None
        group = base.sub if dy > 0 else base.sup
        prev = group[-1] if group else base
        if group and (
            abs(self.y - prev.y) > 0.10 * base.size or prev.line != self.line
        ):
            return None
        # A displaced span from another line is only accepted as the other
        # half of a pair of scripts at the same x coordinate.
        if self.line != base.line and not group:
            other = base.sup if dy > 0 else base.sub
            if not other or abs(other[0].x - self.x) > 0.16 * base.size:
                return None
        if not -0.16 <= (self.x - prev.right) / base.size <= 0.32:
            return None
        return group

    def render(self, bars: list[Box]) -> str:
        if self.consumed:
            return ""
        text = self.text.rstrip()
        suffix = ""
        for mark, sequence in (("_", self.sub), ("^", self.sup)):
            if sequence:
                suffix += mark + "{" + "".join(s.text.strip() for s in sequence) + "}"
        if self.accent:
            return r"\overline{" + text + suffix + "}"
        if (
            self.span.get("font") == "CambriaMath"
            and re.fullmatch(r"[A-Z]{2,12}", text)
            and not suffix
            and any(
                0.64 <= (self.y - y1) / self.size <= 1.16
                and 0.015 <= (y1 - y0) / self.size <= 0.09
                and abs(self.x - x0) <= self.size * 0.12
                and abs(self.right - x1) <= self.size * 0.12
                for x0, y0, x1, y1 in bars
            )
        ):
            return r"\overline{" + text + "}"
        # An overbar must touch the boundaries of a single variable and its
        # attached indices. Reject underlines, table borders and fraction bars.
        if (
            text
            and re.fullmatch(r"[a-zA-ZΑ-ω]", text[-1])
            and (len(text) == 1 or text[-2] in " =(+−-·×")
        ):
            end = max([self.right, *(s.right for s in self.sub + self.sup)])
            for x0, y0, x1, y1 in bars:
                # A lowercase indexed variable has a shorter x-height. Require
                # an actual filled accent, aligned to the end of its subscript.
                lower = (
                    self.span.get("font") == "CambriaMath"
                    and text[-1].islower()
                    and self.sub
                    and not self.sup
                    and y1 - y0 >= 0.015 * self.size
                )
                if not (0.55 if lower else 0.64) <= (self.y - y1) / self.size <= 1.16:
                    continue
                if not 0.23 <= (self.right - x0) / self.size <= 1.16:
                    continue
                if abs(end - x1) > self.size * 0.17 or y1 - y0 > self.size * 0.09:
                    continue
                if len(text) == 1 and abs(self.x - x0) > self.size * 0.17:
                    continue
                return text[:-1] + r"\overline{" + text[-1] + suffix + "}"
        return text + suffix


def _bracket_pair(path: dict[str, Any]) -> Box | None:
    """Accept two disjoint, mirror-symmetric curved glyphs in one fill path."""
    items = path.get("items", ())
    if not 8 <= len(items) <= 40 or path.get("type") != "f":
        return None
    if sum(item[0] == "c" for item in items) < 8:
        return None
    segments: list[list[tuple[float, float]]] = []
    for item in items:
        if item[0] not in {"c", "l"}:
            return None
        start = item[1]
        if not segments or segments[-1][-1] != start:
            segments.append([])
        segments[-1].extend((start, item[-1]))
    if len(segments) != 2:
        return None
    bounds: list[Box] = []
    for i, points in enumerate(sorted(segments, key=lambda p: min(x for x, _ in p))):
        x0, x1 = min(x for x, _ in points), max(x for x, _ in points)
        y0, y1 = min(y for _, y in points), max(y for _, y in points)
        h = y1 - y0
        if h < 4 or not 0.12 <= (x1 - x0) / h <= 0.49:
            return None
        # The two open ends point toward the enclosed expression.
        for x, _ in (min(points, key=lambda p: p[1]), max(points, key=lambda p: p[1])):
            position = (x - x0) / (x1 - x0)
            if (i == 0 and position < 0.55) or (i == 1 and position > 0.45):
                return None
        bounds.append((x0, y0, x1, y1))
    (a, b, c, d), (x, y, z, w) = bounds
    if x <= c or max(abs(b - y), abs(d - w), abs((c - a) - (z - x))) > (d - b) * 0.12:
        return None
    return c, b, x, d


def _decorations(
    page: Any, vertical: list[Box] | None = None, wires: list[Box] | None = None
) -> tuple[list[Box], list[Box]]:
    bars: list[Box] = []
    pairs: list[Box] = []
    for path in page.get_cdrawings():
        if "rect" not in path:
            continue
        box = path["rect"]
        x0, y0, x1, y1 = box
        if wires is not None and path.get("type") in {"s", "fs"} and y1 - y0 > 3:
            # Include compound paths. A short rule ending at a perpendicular
            # conductor can be a resistor connection rather than an overbar.
            for item in path.get("items", []):
                if len(item) == 3 and item[0] == "l":
                    ax, ay = item[1]
                    bx, by = item[2]
                    if abs(ax - bx) < 0.4 and abs(ay - by) > 3:
                        wires.append((ax, min(ay, by), bx, max(ay, by)))
        # A filled overbar can span a parenthesised sum. Continue rejecting
        # long stroked table rules and require aligned endpoints downstream.
        limit = 540 if path.get("type") == "f" and 0.3 <= y1 - y0 <= 2 else 140
        if 2 <= x1 - x0 <= limit and y1 - y0 <= 2 and x1 - x0 > 6 * (y1 - y0):
            if all(item[0] in ("re", "l") for item in path["items"]):
                bars.append(box)
        elif (
            vertical is not None
            and x1 - x0 < 0.4
            and 8 < y1 - y0 < 180
            and path.get("type") == "s"
            and len(path["items"]) == 1
            and path["items"][0][0] == "l"
        ):
            vertical.append(box)
        elif pair := _bracket_pair(path):
            pairs.append(pair)
    return bars, pairs


def _glyphs(page: Any) -> dict[Any, Any]:
    import pymupdf

    raw = page.get_text(
        "rawdict", flags=pymupdf.TEXTFLAGS_RAWDICT & ~pymupdf.TEXT_PRESERVE_IMAGES
    )
    return {
        (s["origin"], s["font"], s["size"]): s["chars"]
        for block in raw["blocks"]
        if block["type"] == 0
        for line in block["lines"]
        for s in line["spans"]
    }


def _parenthesize(glyphs: dict[Any, Any], runs: list[_Run], pairs: list[Box]) -> None:
    for run in runs:
        s = run.span
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if not chars or len(chars) != len(run.text):
            continue
        inserts: list[tuple[int, int]] = []
        for x0, y0, x1, y1 in pairs:
            if not (
                0.72 <= (y1 - y0) / run.size <= 1.36
                and -0.1 <= (y1 - run.y) / run.size <= 0.38
            ):
                continue
            inside = [
                i
                for i, char in enumerate(chars)
                if x0 <= sum(char["bbox"][::2]) / 2 <= x1 and char["c"].strip()
            ]
            if not inside:
                continue
            a, b = inside[0], inside[-1]
            if (
                max(abs(chars[a]["bbox"][0] - x0), abs(chars[b]["bbox"][2] - x1))
                > run.size * 0.18
            ):
                continue
            if "(" in run.text[a : b + 1] or ")" in run.text[a : b + 1]:
                continue
            inserts.append((a, b + 1))
        previous = len(run.text)
        for a, end in sorted(set(inserts), reverse=True):
            if end <= previous:
                run.text = run.text[:a] + "(" + run.text[a:end] + ")" + run.text[end:]
                previous = a


def _formula_row(
    items: list[_Run], baseline: float, em: float, *, max_gap: float = 1.6
) -> str | None:
    """Flatten one equation row only if every raised/lowered token has a base."""
    ordered = sorted(items, key=lambda item: item.x)
    if not ordered:
        return None
    result: list[str] = []
    right = ordered[0].x
    for run in ordered:
        token = run.text.strip()
        if not token:
            continue
        gap = (run.x - right) / em
        # The Symbol μ bearing can extend into the following unit glyph.
        overlap = (
            0.34
            if result and result[-1] == "μ" and token in {"A", "V", "F", "s"}
            else 0.20
        )
        if gap > max_gap or gap < -overlap:
            return None
        rise = (baseline - run.y) / em
        if abs(rise) <= 0.20 and run.size >= 0.78 * em:
            result.append(token)
        elif (
            result
            and gap < 0.28
            and 0.35 * em <= run.size <= 0.84 * em
            and 0.13 <= abs(rise) <= 0.72
            and _SCRIPT.fullmatch(token)
        ):
            mark = "^{" if rise > 0 else "_{"
            if _BASE.search(result[-1]):
                result.append(mark + token + "}")
            elif result[-1].startswith(mark) and result[-1].endswith("}"):
                result[-1] = result[-1][:-1] + token + "}"
            else:
                return None
        else:
            return None
        right = run.right
    return "".join(result) or None


def _split_symbols(group: list[_Run], glyphs: dict[Any, Any]) -> list[_Run]:
    # A single Symbol run can straddle parentheses printed by a different
    # font. Insert each operator at its own coordinate, not the span origin.
    tokens = []
    for run in group:
        s = run.span
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if (
            chars
            and len(chars) == len(run.text)
            and re.fullmatch(r"[×÷−+=\- ]{2,}|[a-z] [A-Z]", run.text)
        ):
            for c, glyph in zip(run.text, chars):
                if not c.isspace():
                    tokens.append(
                        _Run(
                            s, c, *glyph["origin"], glyph["bbox"][2], run.size, run.line
                        )
                    )
        else:
            tokens.append(run)
    return tokens


def _circled_dot(page: Any, left: _Run, right: _Run) -> bool:
    """Validate a bitmap operator in the gap. Neither a bare ring nor a plus qualifies."""
    import math

    import pymupdf

    em = left.size
    area = pymupdf.Rect(left.right, left.y - 0.74 * em, right.x, left.y + 0.2 * em)
    try:
        pix = page.get_pixmap(
            clip=area, matrix=pymupdf.Matrix(2, 2), colorspace=pymupdf.csGRAY
        )
    except (
        pymupdf.mupdf.FzErrorBase,
        RuntimeError,
        OSError,
        TypeError,
        ValueError,
    ) as exc:
        logger.debug("PDF inline symbol unavailable: %s", exc)
        return False
    ink = [
        (i % pix.width, i // pix.width)
        for i, v in enumerate(pix.samples)
        if v < 135
        and 0.01 * pix.width < i % pix.width < 0.97 * pix.width
        and 0.06 * pix.height < i // pix.width < 0.93 * pix.height
    ]
    if len(ink) < 36:
        return False
    xs, ys = zip(*ink)
    width, height = max(xs) - min(xs), max(ys) - min(ys)
    if not (1.05 * em <= width <= 1.70 * em and 0.88 * width <= height <= 1.12 * width):
        return False
    x, y = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
    if abs(x - pix.width / 2) > 0.18 * em or abs(y - pix.height / 2) > 0.18 * em:
        return False
    radius = (width + height) / 4
    center = 0
    arcs = set()
    for xx, yy in ink:
        d = math.hypot(xx - x, yy - y) / radius
        if d < 0.30:
            center += 1
        elif 0.68 < d < 1.18:
            arcs.add(int((math.atan2(yy - y, xx - x) % math.tau) * 16 / math.tau))
        else:
            return False
    return len(arcs) == 16 and 0.025 <= center / len(ink) <= 0.22


def _inline_images(
    row: list[_Run], page: Any, cache: dict[tuple[int, int], bool]
) -> list[_Run]:
    if not hasattr(page, "get_pixmap") or len(row) > 120:
        return row
    out: list[_Run] = []
    for left, right in itertools.pairwise(row):
        out.append(left)
        if not (
            10 <= left.size <= 60
            and 0.78 < (right.x - left.right) / left.size < 1.32
            and abs(left.y - right.y) < left.size * 0.06
            and abs(left.size - right.size) < left.size * 0.06
            and re.fullmatch("[A-Z]", left.text)
            and re.fullmatch("[A-Z]", right.text)
        ):
            continue
        key = (id(left), id(right))
        if key not in cache and len(cache) < 8:
            cache[key] = _circled_dot(page, left, right)
        if cache.get(key):
            out.append(_Run({}, "⊙", left.right, left.y, right.x, left.size, left.line))
    return out + row[-1:]


def _barred_equations(
    runs: list[_Run], bars: list[Box], glyphs: dict[Any, Any], page: Any = None
) -> dict[int, str]:
    """Resolve the scope of bars spanning adjacent variables, operators and scripts.

    A bar must align with both ends of a complete mathematical expression.
    Text from overlapping prose, malformed indices and crossing scopes must
    not be collapsed. The standard per-span reader remains the fallback.
    """
    if not bars or not glyphs or len(runs) > 1200:
        return {}
    rendered: dict[int, str] = {}
    images: dict[tuple[int, int], bool] = {}
    candidates = [
        s
        for s in runs
        if re.search(r"(?i)cambria|symbol", s.span.get("font", ""))
        and s.text.strip()
        and (
            re.fullmatch(r"[A-Z0-9n=+∙·⊕() ]+", s.text)
            or (s.text == "ሻ" and s.span.get("font") == "CambriaMath")
        )
    ]
    for eq in candidates:
        if eq.consumed or "=" not in eq.text:
            continue
        em = eq.size
        row_bars = [
            (x0, x1, (eq.y - y1) / em)
            for x0, y0, x1, y1 in bars
            if 0.64 * em <= eq.y - y1 <= 1.52 * em and y1 - y0 <= 0.09 * em
        ]
        if not row_bars:
            continue
        nearby = sorted(
            (
                s
                for s in candidates
                if not s.consumed
                # A full-size digit on another baseline can be a cell from an
                # overlaid table. Only a smaller script can attach at that height.
                and abs(s.y - eq.y) <= (0.65 if s.size <= 0.84 * em else 0.2) * em
                and 0.35 * em <= s.size <= 1.10 * em
            ),
            key=lambda s: s.x,
        )
        nearby = _inline_images(nearby, page, images)
        i = next(j for j, s in enumerate(nearby) if s is eq)
        j = i + 1
        while i > 0 and nearby[i].x - nearby[i - 1].right <= 0.78 * em:
            i -= 1
        while j < len(nearby) and nearby[j].x - nearby[j - 1].right <= 0.78 * em:
            j += 1
        row = nearby[i:j]
        if not 2 <= len(row) <= 100:
            continue
        # A gap in X = A [missing operator] B = ... is not a new
        # assignment to B. Punctuation from another text box, a new
        # indexed left side or a continuation '=' is a different case.
        if (
            i >= 2
            and row[0].x - nearby[i - 1].right < 1.5 * em
            and nearby[i - 2].text.strip().endswith("=")
            and nearby[i - 1].text.strip().isalpha()
            and row[0].text.strip().isalpha()
            and row[1].text.strip().startswith("=")
            and not any(
                abs(s.y - eq.y) <= 0.40 * em
                and s.text.strip() in "，,；;、"
                and s.text.strip()
                and nearby[i - 1].right - 0.25 * em <= s.x < row[0].x
                for s in runs
            )
        ):
            continue
        left, right = row[0].x, row[-1].right
        if not any(
            left <= x0 + 0.16 * em and x1 <= right + 0.16 * em for x0, x1, _ in row_bars
        ) and not any(s.text == "⊙" for s in row):
            continue
        row_ids = {id(s) for s in row}
        if any(
            s.text.strip()
            and id(s) not in row_ids
            and abs(s.y - eq.y) <= 0.50 * em
            and s.right > left
            and s.x < right
            for s in runs
        ):
            continue
        letters = []
        for s in row:
            if s.text == "⊙":
                letters.append(s)
                continue
            chars = glyphs.get((s.span["origin"], s.span["font"], s.span["size"]))
            if not chars or len(chars) != len(s.text):
                break
            letters.extend(
                _Run(
                    {},
                    ")" if c == "ሻ" else c,
                    *g["origin"],
                    g["bbox"][2],
                    s.size,
                    s.line,
                )
                for c, g in zip(s.text, chars)
                if c != " "
            )
        else:
            value = _barred_row(letters, row_bars, eq.y, em)
            if value:
                rendered[id(row[0].span)] = value
                for s in row:
                    s.consumed = True
    return rendered


def _barred_row(
    letters: list[_Run],
    bars: list[tuple[float, float, float]],
    baseline: float,
    em: float,
) -> str | None:
    if not _formula_row(letters, baseline, em):
        return None
    bases: list[_Run] = []
    for token in sorted(letters, key=lambda t: t.x):
        if abs(token.y - baseline) <= 0.2 * em and token.size >= 0.78 * em:
            bases.append(token)
        elif bases and bases[-1].text.isalpha():
            base = bases[-1]
            group = base.sup if token.y < baseline else base.sub
            group.append(token)
            base.right = token.right
        else:
            return None
    if not bases or bases[-1].text in "+∙·⊕=":
        return None
    depth = 0
    for base in bases:
        depth += (base.text == "(") - (base.text == ")")
        if depth < 0:
            return None
    if depth:
        return None
    spans: list[tuple[int, int, float]] = []
    for x0, x1, rise in sorted(bars, key=lambda bar: bar[2]):
        starts = [
            i
            for i, s in enumerate(bases)
            if s.text.isalpha()
            and (
                abs(s.x - x0) <= 0.19 * em
                or (i and bases[i - 1].text in "·∙" and 0 < s.x - x0 <= 0.25 * em)
            )
        ]
        ends = [
            i
            for i, s in enumerate(bases)
            if (s.text.isalpha() or s.text == ")") and abs(s.right - x1) <= 0.18 * em
        ]
        if len(starts) != 1 or len(ends) != 1:
            continue
        a, b = starts[0], ends[0]
        if a > b or any(s.text == "=" for s in bases[a : b + 1]):
            continue
        scope = "".join(s.text for s in bases[a : b + 1])
        if scope.count("(") != scope.count(")"):
            continue
        # Higher rules must enclose a lower one. Repeated painting at
        # the same height is not a second logical negation.
        if rise > 1.20 and not any(
            a <= c <= d <= b and 0.08 < rise - h < 0.38 for c, d, h in spans
        ):
            continue
        if any((a, b) == (c, d) and rise - h < 0.08 for c, d, h in spans):
            continue
        if any(a < c <= b < d or c < a <= d < b for c, d, _ in spans):
            return None
        spans.append((a, b, rise))
    if not spans and not any(base.text == "⊙" for base in bases):
        return None
    out = []
    for i, base in enumerate(bases):
        out.append(r"\overline{" * sum(a == i for a, _, _ in spans))
        out.append(base.render([]))
        out.append("}" * sum(b == i for _, b, _ in spans))
    return "".join(out)


def _mark_adjacent_variables(
    runs: list[_Run], bars: list[Box], glyphs: dict[Any, Any]
) -> None:
    """Restore independent negations in runs like ABC, never split a group bar."""
    for run in runs:
        if not re.fullmatch(r"[A-Z]{2,12}", run.text):
            continue
        s = run.span
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if not chars or len(chars) != len(run.text):
            continue
        rendered = []
        for letter, glyph in zip(run.text, chars):
            part = _Run(
                s, letter, *glyph["origin"], glyph["bbox"][2], run.size, run.line
            )
            rendered.append(part.render(bars))
        run.text = "".join(rendered)


def _logic_row(group: list[_Run], bars: list[Box]) -> str | None:
    """Some equation editors paint the indices, variables and operators in separate layers."""
    if not (5 <= len(group) <= 96 and bars and len({r.line for r in group}) >= 3):
        return None
    equal = next((r for r in group if r.text.strip() == "="), None)
    if not equal or not any(
        "·" in r.text and "symbol" in r.span.get("font", "").lower() for r in group
    ):
        return None
    items = []
    for run in group:
        token = run.render(bars).strip()
        if not token:
            continue
        if not re.fullmatch(
            r"(?:[a-zA-Z0-9.+−=()· \-]|\\overline\{[A-Za-z]\})+", token
        ):
            return None
        items.append(_Run({}, token, run.x, run.y, run.right, run.size, run.line))
    if not any(r"\overline{" in item.text for item in items):
        return None
    return _formula_row(items, equal.y, equal.size, max_gap=0.78)


def _layered_logic(group: list[_Run], bars: list[Box]) -> list[tuple[list[_Run], str]]:
    """Recover stacked alphabet/operator layers, keeping labels and rows separate."""
    if len(group) > 144:
        return []
    rendered = []
    used: set[int] = set()
    for eq in group:
        if (
            eq.text.strip() not in {"=", "′="}
            or "symbol" not in eq.span.get("font", "").lower()
        ):
            continue
        row = [s for s in group if s.text.strip() and abs(s.y - eq.y) <= 0.48 * eq.size]
        # Do not take prose labels into the expression. Reject any unknown
        # symbols inside, raised indices, or a second overlapping expression.
        symbols = [
            s for s in row if re.search(r"(?i)cambria|symbol", s.span.get("font", ""))
        ]
        if len(symbols) < 5 or any(id(s) in used for s in symbols):
            continue
        left, right = min(s.x for s in symbols), max(s.right for s in symbols)
        if any(
            s.right > left
            and s.x < right
            and not re.search(r"(?i)cambria|symbol", s.span.get("font", ""))
            for s in row
        ):
            continue
        if not any(s is eq for s in symbols):
            continue
        eq_index = next(i for i, s in enumerate(symbols) if s is eq)
        if not any(s.x > eq.x for s in symbols[:eq_index]):
            continue
        # A prime next to the equals sign and oversized parentheses can
        # both shift their baselines. Use the letters as the row baseline.
        letters = [s.y for s in symbols if s.text[:1].isalpha()]
        if not letters:
            continue
        baseline = sorted(letters)[len(letters) // 2]
        items = []
        for s in symbols:
            text = s.render(bars).strip().replace(" ", "")
            # Tall display summations have a displaced baseline in MathType.
            y = baseline if text == "∑" and s.size > eq.size else s.y
            if (
                abs(y - baseline) > 0.2 * eq.size
                or s.size < 0.78 * eq.size
                or not re.fullmatch(
                    r"(?:[A-Za-z0-9=+·⊕′(),∑ϕ]|\\overline\{[A-Za-z]\})+", text
                )
            ):
                break
            items.append(_Run({}, text, s.x, y, s.right, s.size, s.line))
        else:
            expr = _formula_row(items, baseline, eq.size, max_gap=0.78)
            if (
                not expr
                or expr[0] in "=+·⊕"
                or expr[-1] in "=+·⊕"
                or re.search(r"[=+·⊕]{2}", expr)
            ):
                continue
            depth = 0
            for char in expr:
                depth += (char == "(") - (char == ")")
                if depth < 0:
                    break
            if depth == 0:
                rendered.append((symbols, expr))
                used.update(map(id, symbols))
    return rendered


def _magnitude(
    token: str, bar: tuple[float, float, float], em: float, vertical: list[Box]
) -> str:
    """Both sides must enclose this quotient symmetrically about its bar."""
    a, mid, b = bar
    sides = [
        v
        for v in vertical
        if 2.2 * em < v[3] - v[1] < 3.5 * em
        and abs((v[3] + v[1]) / 2 - mid) < 0.12 * em
    ]
    left = [v for v in sides if 0.02 * em < a - v[0] < 0.32 * em]
    right = [v for v in sides if 0.02 * em < v[0] - b < 0.32 * em]
    if (
        len(left) == len(right) == 1
        and max(abs(left[0][i] - right[0][i]) for i in (1, 3)) < 0.1 * em
    ):
        return r"\lvert" + token + r"\rvert"
    return token


def _paired_fractions(
    runs: list[_Run], bars: list[Box], glyphs: dict[Any, Any], vertical: list[Box]
) -> dict[int, str]:
    """Recover a symbolic fraction followed by its numerical substitution.

    Older equation editors can paint indices, digits, units and operators in
    separate PDF blocks. Require two fraction bars with a shared equals sign,
    a left-hand side, and a result. Never join independent rows of a table.
    """
    out: dict[int, str] = {}
    if len(bars) < 2 or len(runs) > 2000:
        return out
    for eq in runs:
        if eq.consumed or eq.text.strip() != "=":
            continue
        em, y = eq.size, eq.y
        near = [
            b
            for b in bars
            if 0.12 <= (y - b[1]) / em <= 0.43
            and b[3] - b[1] < 0.1 * em
            and 0.8 * em <= b[2] - b[0] <= 15 * em
        ]
        left = [b for b in near if -0.1 <= (eq.x - b[2]) / em < 0.85]
        right = [b for b in near if -0.1 <= (b[0] - eq.right) / em < 0.85]
        if (
            len(left) != 1
            or len(right) != 1
            or abs(left[0][1] - right[0][1]) > 0.08 * em
        ):
            continue
        x0, x1 = left[0][0], right[0][2]
        row = [
            r
            for r in runs
            if not r.consumed
            and r.text.strip()
            and x0 - 5 * em <= r.x <= x1 + 5 * em
            and abs(r.y - y) <= (1.15 if x0 <= (r.x + r.right) / 2 <= x1 else 0.44) * em
        ]
        if not 8 <= len(row) <= 100 or any(
            not re.fullmatch(r"[A-Za-z0-9Α-ω.′'+−=,()×÷/*≥≤≈ \-]+", r.text)
            or re.search(r"[A-Za-z]{5,}", r.text)
            for r in row
        ):
            continue
        remainder = _split_symbols(row, glyphs)
        for a, mid, b, _ in (left[0], right[0]):
            region = [r for r in remainder if a <= (r.x + r.right) / 2 <= b]
            above = [r for r in region if r.y < mid]
            below = [r for r in region if r.y > mid]
            if (
                not above
                or not below
                or any(r.x < a - 0.2 * em or r.right > b + 0.2 * em for r in region)
            ):
                break
            top, bottom = (max(part, key=lambda r: r.size) for part in (above, below))
            if not 0.7 <= (bottom.y - top.y) / em <= 2.3:
                break
            num = _formula_row(above, top.y, top.size)
            den = _formula_row(below, bottom.y, bottom.size)
            if not num or not den:
                break
            remainder = [r for r in remainder if not a <= (r.x + r.right) / 2 <= b]
            token = _magnitude(
                r"\frac{" + num + "}{" + den + "}", (a, mid, b), em, vertical
            )
            remainder.append(_Run({}, token, a, y, b, em, -1))
        else:
            expression = _formula_row(remainder, y, em)
            plain = (expression or "").replace(r"\lvert", "").replace(r"\rvert", "")
            if (
                not expression
                or not re.match(r"^[A-Za-z](?:_\{\w+\})?[=≥≤]\\frac", plain)
                or r"}=\frac" not in plain
                or not re.search(r"\}[=≈][+\-−]?\d+(?:\.\d+)?[a-zA-ZΑ-ω]*$", plain)
            ):
                continue
            out[id(row[0].span)] = expression
            for token in row:
                token.consumed = True
    return out


def _layered_fraction_rows(
    runs: list[_Run], bars: list[Box], glyphs: dict[Any, Any], vertical: list[Box]
) -> dict[int, str]:
    """Merge aligned Equation Editor layers before interpreting individual blocks.

    A numerator and its index can be painted in different fonts and blocks.
    Require a rule immediately after an equals sign, a connected row, and
    scripts that attach to real bases. Never join independent equations.
    """
    out: dict[int, str] = {}
    if not bars or len(runs) > 2000:
        return out
    for eq in runs:
        if eq.consumed or eq.text.replace(" ", "") not in ("=", "=−", "=-"):
            continue
        y, em = eq.y, eq.size
        rules = [
            b
            for b in bars
            if 0.12 * em <= y - b[1] <= 0.43 * em
            and 0.7 * em <= b[2] - b[0] <= 10 * em
            and b[3] - b[1] < 0.1 * em
        ]
        if not any(-0.1 * em <= b[0] - eq.right <= 0.65 * em for b in rules):
            continue
        if any(-0.1 * em <= eq.x - b[2] <= 0.65 * em for b in rules):
            continue
        aligned = []
        for r in runs:
            if (
                r.consumed
                or not r.text.strip()
                or not eq.x - 6 * em <= r.x <= eq.right + 32 * em
            ):
                continue
            if not (0.35 * em <= r.size <= 1.35 * em and abs(r.y - y) <= 1.16 * em):
                continue
            in_fraction = any(a < (r.x + r.right) / 2 < b for a, _, b, _ in rules)
            if (
                in_fraction
                or abs(r.y - y) <= (0.68 if r.size <= 0.84 * em else 0.2) * em
            ):
                aligned.append(r)
        aligned.sort(key=lambda r: r.x)
        i = next(j for j, r in enumerate(aligned) if r is eq)
        left = i
        right = i + 1
        while left and aligned[left].x - aligned[left - 1].right <= 0.75 * em:
            left -= 1
        while (
            right < len(aligned)
            and aligned[right].x - aligned[right - 1].right <= 0.75 * em
        ):
            right += 1
        # A short introductory label can touch the left hand side.
        if left < i and aligned[left].text.rstrip().endswith(("：", ":")):
            left += 1
        group = aligned[left:right]
        if sum("=" in r.text for r in group) != 1 or not any(
            r.size <= 0.8 * em for r in group
        ):
            continue
        if expr := _fraction_row(group, rules, glyphs, vertical, allow_series=True):
            out[id(eq.span)] = expr
            for r in group:
                r.consumed = True
    return out


def _fraction_row(
    group: list[_Run],
    bars: list[Box],
    glyphs: dict[Any, Any],
    vertical: list[Box],
    *,
    allow_series: bool = False,
) -> str | None:
    # Equation Editor can place all numerals first, then operators, with
    # separate lines for almost every token. Do not reorder ordinary text,
    # multi-row equations, stacked fractions or diagrams.
    if not (6 <= len(group) <= 96 and bars and len({r.line for r in group}) >= 4):
        return None
    if any(
        not re.fullmatch(r"[A-Za-z0-9Α-ω.+−=,()×÷/*\[\] \-]+", r.text)
        or re.search(r"[A-Za-z]{5,}", r.text)
        for r in group
    ):
        return None
    equal = next((r for r in group if "=" in r.text), None)
    if not equal:
        return None
    em, baseline = equal.size, equal.y
    left, right = min(r.x for r in group), max(r.right for r in group)
    candidates = [
        (x0, y0, x1)
        for x0, y0, x1, y1 in bars
        if left <= x0
        and x1 <= right
        and x1 - x0 >= 0.70 * em
        and 0.12 <= (baseline - y0) / em <= 0.43
        and y1 - y0 < 0.1 * em
    ]
    if not 1 <= len(candidates) <= 8:
        return None
    if len(candidates) > 1 and (
        not allow_series
        or any(abs(mid - candidates[0][1]) > 0.08 * em for _, mid, _ in candidates)
    ):
        return None
    outside = _split_symbols(group, glyphs)
    for x0, y0, x1 in sorted(candidates):
        region = [r for r in outside if x0 < (r.x + r.right) / 2 < x1]
        if any(r.x < x0 - 0.15 * em or r.right > x1 + 0.15 * em for r in region):
            return None
        above = [r for r in region if r.y < y0]
        below = [r for r in region if r.y >= y0]
        if not above or not below:
            return None
        top = max(
            above, key=lambda r: r.size if r.text.strip() not in ("(", ")") else 0
        )
        bot = max(
            below, key=lambda r: r.size if r.text.strip() not in ("(", ")") else 0
        )
        if not 0.55 <= (bot.y - top.y) / em <= 2.5:
            return None
        numerator = _formula_row(above, top.y, top.size)
        denominator = _formula_row(below, bot.y, bot.size)
        if not numerator or not denominator:
            return None
        fraction = _magnitude(
            r"\frac{" + numerator + "}{" + denominator + "}", (x0, y0, x1), em, vertical
        )
        outside = [r for r in outside if not x0 < (r.x + r.right) / 2 < x1]
        outside.append(_Run({}, fraction, x0, baseline, x1, em, -1))
    value = _formula_row(outside, baseline, em)
    if (
        not value
        or re.search(r"[×÷*/+=−]$|[×÷*/][+×÷*/=]", value)
        or value.count("(") != value.count(")")
    ):
        return None
    return value


def _inline_cambria_bars(
    runs: list[_Run], bars: list[Box], glyphs: dict[Any, Any]
) -> None:
    """A single CambriaMath span can contain both equalities and a barred term."""
    if not bars or not glyphs:
        return
    for run in runs:
        s = run.span
        if (
            run.consumed
            or run.accent
            or s.get("font") != "CambriaMath"
            or not ("=" in run.text or "′" in run.text)
        ):
            continue
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if not chars or len(chars) != len(run.text):
            continue
        # A composition such as F′=A+B+CP may have a line over A+B,
        # another over CP and a third over the entire sum. Reuse the same
        # nesting and crossing checks as for rows split into separate runs.
        if (
            "+" in run.text
            and len(run.text) <= 160
            and re.fullmatch(r"[A-Za-zΑ-ω0-9′=+⋅·∙⊕() ]+", run.text)
            and "′" not in run.text.partition("=")[2]
        ):
            rules = [
                (x0, x1, (run.y - y1) / run.size)
                for x0, y0, x1, y1 in bars
                if 0.65 <= (run.y - y1) / run.size <= 1.4
                and 0.015 <= (y1 - y0) / run.size <= 0.09
            ]
            if rules:
                letters = [
                    _Run(s, c, *g["origin"], g["bbox"][2], run.size, run.line)
                    for c, g in zip(run.text, chars)
                    if c != " "
                ]
                if value := _barred_row(letters, rules, run.y, run.size):
                    run.text = value
                    continue
        # Prime marks are part of the variable. A partially covered term or
        # rule ending on an operator cannot determine its negation.
        for match in reversed(list(re.finditer(r"[A-Za-zΑ-ω]{1,12}′{0,2}", run.text))):
            start, end = match.span()
            before, after = run.text[:start], run.text[end:]
            if (before and before[-1] not in " (=+−-·×") or (
                after and after[0] not in " )=+−-·×,"
            ):
                continue
            left, baseline = chars[start]["origin"]
            right = chars[end - 1]["bbox"][2]
            em = run.size
            if any(
                0.67 <= (baseline - y1) / em <= 1.10
                and 0.015 <= (y1 - y0) / em <= 0.09
                and abs(x0 - left) <= 0.1 * em
                and abs(x1 - right) <= 0.1 * em
                for x0, y0, x1, y1 in bars
            ):
                run.text = before + r"\overline{" + match[0] + "}" + after


def _cambria_accents(runs: list[_Run], glyphs: dict[Any, Any]) -> None:
    # In these exports the CID for the overbar is mapped to a Malayalam
    # letter. Only consume it when its glyph was printed on top of a base.
    for i, run in enumerate(runs):
        if (
            run.consumed
            or run.span.get("font") != "CambriaMath"
            or not re.search("[ഥത]", run.text)
        ):
            continue
        s = run.span
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if run.text in {"ഥ", "ത", "ഥഥ"} and i + 1 < len(runs):
            base = runs[i + 1]
            start = 1 if base.text.startswith("(") else 0
            if (
                base.consumed
                or base.span.get("font") != "CambriaMath"
                or not re.match(r"[A-Za-zΑ-ω]", base.text[start:])
                or abs(base.x - run.x) >= 0.36 * base.size
                or not 0 < (base.y - run.y) / base.size < 0.4
            ):
                continue
            if len(run.text) == 2:
                if not chars or len(chars) != 2:
                    continue
                (x0, y0), (x1, y1) = (c["origin"] for c in chars)
                if (
                    abs(x0 - x1) > 0.1 * base.size
                    or not 0.06 < (y1 - y0) / base.size < 0.25
                    or y1 >= base.y
                ):
                    continue
            if len(base.text) == len(run.text) == 1:
                base.accent = True
            else:
                accent = (
                    r"\overline{" * len(run.text)
                    + base.text[start]
                    + "}" * len(run.text)
                )
                base.text = base.text[:start] + accent + base.text[start + 1 :]
            run.consumed = True
            continue
        if not chars:
            continue
        # Vector parentheses may have been inserted before the accent pass.
        if len(chars) != len(run.text):
            raw = _plain("".join(c["c"] for c in chars), run.span["font"])
            if raw != run.text.replace("(", "").replace(")", ""):
                continue
            remaining = iter(chars)
            chars = [None if c in "()" else next(remaining) for c in run.text]
        for match in reversed(list(re.finditer(r"[ഥത]([A-Za-zΑ-ω])", run.text))):
            start, end = match.span()
            x, y = chars[start]["origin"]
            left, baseline = chars[start + 1]["origin"]
            if not (
                abs(left - x) < 0.36 * run.size and 0 < (baseline - y) / run.size < 0.4
            ):
                continue
            if len(run.text) == 2:
                run.text = match[1]
                run.accent = True
                run.x, run.y = left, baseline
            else:
                run.text = (
                    run.text[:start] + r"\overline{" + match[1] + "}" + run.text[end:]
                )


def _cambria_fractions(
    runs: list[_Run], bars: list[Box], rendered: dict[int, str]
) -> None:
    """A native stacked fraction following its operator, split across PDF text boxes."""
    if not bars or len(runs) > 2000:
        return
    marks = [
        r
        for r in runs
        if r.span.get("font") == "CambriaMath"
        and re.fullmatch(r"[−=≈≤≥]|[0-9]+~", r.text.strip())
        and not r.consumed
    ]
    fractions: list[tuple[_Run, float]] = []
    for a, y, b, bottom in bars:
        candidates = [
            r
            for r in marks
            if 0.20 <= (r.y - y) / r.size <= 0.40
            and -0.05 <= (a - r.right) / r.size <= 0.46
            and 0.03 <= (bottom - y) / r.size <= 0.1
            and 0.4 <= (b - a) / r.size <= 6.5
        ]
        if len(candidates) != 1:
            continue
        sign = candidates[0]
        em = sign.size
        region = [
            r
            for r in runs
            if r.text.strip()
            and a <= (r.x + r.right) / 2 <= b
            and -0.95 <= (r.y - y) / em <= 1.12
        ]
        if not 2 <= len(region) <= 20 or any(
            r.span.get("font") != "CambriaMath"
            or r.x < a - 0.11 * em
            or r.right > b + 0.11 * em
            or not 0.44 <= r.size / em <= 0.82
            or not re.fullmatch(r"[A-Za-zΑ-ω0-9+×−() .ሻ\-]{1,10}", r.text)
            for r in region
        ):
            continue
        values = []
        for sub in ([r for r in region if r.y < y], [r for r in region if r.y >= y]):
            active = sorted(
                (r for r in sub if rendered[id(r.span)].strip()), key=lambda t: t.x
            )
            if (
                not active
                or abs(min(r.x for r in sub) + max(r.right for r in sub) - a - b)
                > 0.23 * em
            ):
                break
            baseline = active[0].y
            if not 0.19 <= abs(baseline - y) / em <= 0.95 or any(
                abs(r.y - baseline) > 0.10 * em
                or not 0.62 <= r.size / em <= 0.81
                or any(not any(s is t for t in sub) for s in r.sub + r.sup)
                for r in active
            ):
                break
            ordered = sorted(sub, key=lambda r: r.x)
            if any(
                not -0.09 * em <= r.x - prev.right <= 0.35 * em
                for prev, r in itertools.pairwise(ordered)
            ):
                break
            text = "".join(rendered[id(r.span)].strip() for r in active)
            # Some embedded Cambria subsets encode the right parenthesis as
            # U+123B. Accept it only as the final, matched delimiter.
            if text.endswith("ሻ") and text.count("(") == text.count(")") + 1:
                text = text[:-1] + ")"
            if not re.fullmatch(r"[A-Za-zΑ-ω0-9+×−()^_{}.\-]+", text) or text.count(
                "("
            ) != text.count(")"):
                break
            values.append(text)
        if len(values) == 2:
            rendered[id(sign.span)] += r"\frac{" + values[0] + "}{" + values[1] + "}"
            for r in region:
                rendered[id(r.span)] = ""
            if sign.text.strip() == "=":
                fractions.append((sign, b))
    # A later, higher box can be sorted before the first fraction in a
    # chain. Reunite only contiguous equals signs on that same baseline.
    fractions.sort(key=lambda pair: pair[0].x)
    for i in range(len(fractions) - 1, 0, -1):
        mark, _ = fractions[i]
        prev, edge = fractions[i - 1]
        if (
            0 < (mark.x - edge) / prev.size <= 0.43
            and abs(mark.y - prev.y) < 0.08 * prev.size
            and abs(mark.size - prev.size) < 0.08 * prev.size
            and not any(
                edge < r.x < mark.x
                and abs(r.y - mark.y) < 0.45 * prev.size
                and rendered[id(r.span)].strip()
                for r in runs
            )
        ):
            rendered[id(prev.span)] += rendered[id(mark.span)]
            rendered[id(mark.span)] = ""


def _cambria_slashes(
    runs: list[_Run], glyphs: dict[Any, Any], rendered: dict[int, str], pairs: list[Box]
) -> None:
    # Some PDFs paint a diagonal first and use the glyph ID for Greek
    # capital tau. It is a slash only if the following operands straddle
    # that glyph and match its left and right edges.
    for i, mark in enumerate(runs[:-1]):
        if (
            mark.text != "Τ"
            or mark.span.get("font") != "CambriaMath"
            or rendered[id(mark.span)] != mark.text
        ):
            continue
        left = runs[i + 1]
        em = mark.size
        if left.span.get("font") != "CambriaMath" or left.consumed or left.x >= mark.x:
            continue
        result = rendered[id(left.span)]
        s = left.span
        chars = glyphs.get((s["origin"], s["font"], s["size"]))
        if abs(left.y - mark.y) > 0.18 * em:
            # A skew fraction can pack its raised numerator and lowered
            # denominator into a single span. Check the two baselines and
            # the exponent relative to the denominator, not the numerator.
            if (
                chars
                and len(chars) == len(result) == 2
                and result.isdigit()
                and 0.16 < (mark.y - chars[0]["origin"][1]) / em < 0.44
                and 0.16 < (chars[1]["origin"][1] - mark.y) / em < 0.44
                and max(
                    abs(chars[0]["bbox"][2] - mark.x),
                    abs(chars[1]["origin"][0] - mark.right),
                )
                < 0.14 * em
            ):
                equation = result[0] + "/" + result[1]
                if i + 2 < len(runs):
                    power = runs[i + 2]
                    if (
                        not power.consumed
                        and power.span.get("font") == "CambriaMath"
                        and 0.45 <= power.size / left.size <= 0.85
                        and re.fullmatch(r"[a-zA-Z0-9]{1,4}", power.text)
                        and 0.18 < (chars[1]["origin"][1] - power.y) / left.size < 0.65
                        and abs(power.x - left.right) < 0.14 * em
                    ):
                        equation += "^{" + power.text + "}"
                        rendered[id(power.span)] = ""
                rendered[id(left.span)] = equation
                rendered[id(mark.span)] = ""
            continue
        if chars and len(chars) == len(left.text) and result.startswith(left.text):
            # Both operands can belong to one span, e.g. 12/3^4 was
            # extracted as 123^4, with a measured gap between 2 and 3.
            splits = [
                j
                for j in range(1, len(chars))
                if abs(chars[j - 1]["bbox"][2] - mark.x) < 0.13 * em
                and abs(chars[j]["origin"][0] - mark.right) < 0.13 * em
            ]
            if len(splits) == 1:
                pos = splits[0]
                rendered[id(left.span)] = result[:pos] + "/" + result[pos:]
                rendered[id(mark.span)] = ""
                continue
        edge = max(t.right for t in [left, *left.sub, *left.sup])
        if abs(edge - mark.x) > 0.15 * em:
            # A pair of vector brackets can enclose several independently
            # subscripted symbols before the diagonal. Require both edges.
            for x0, y0, x1, y1 in pairs:
                if not (
                    abs(x0 - left.x) < 0.12 * em
                    and 0 < mark.x - x1 < 0.65 * em
                    and y0 < left.y < y1
                ):
                    continue
                numer = [
                    r
                    for r in runs[i + 1 : i + 10]
                    if not r.consumed
                    and r.text.strip()
                    and x0 - em * 0.1 <= r.x < x1
                    and abs(r.y - left.y) < 0.15 * em
                ]
                if not 2 <= len(numer) <= 5:
                    continue
                edge = max(t.right for t in [numer[-1], *numer[-1].sub, *numer[-1].sup])
                if abs(edge - x1) > 0.12 * em:
                    continue
                denom = next(
                    (
                        r
                        for r in runs[i + 1 : i + 10]
                        if not r.consumed
                        and abs(r.x - mark.right) < 0.14 * em
                        and abs(r.y - left.y) < 0.15 * em
                    ),
                    None,
                )
                tokens = [rendered[id(r.span)] for r in numer]
                if (
                    denom
                    and re.fullmatch(r"[a-zA-Z0-9]", rendered[id(denom.span)])
                    and all(re.fullmatch(r"[A-Za-z0-9−+_{}-]+", t) for t in tokens)
                ):
                    rendered[id(mark.span)] = (
                        "(" + "".join(tokens) + ")/" + rendered[id(denom.span)]
                    )
                    for r in numer + [denom]:
                        rendered[id(r.span)] = ""
                    break
            continue
        right = next(
            (t for t in runs[i + 2 : i + 6] if not t.consumed and t.text.strip()), None
        )
        if (
            right
            and right.span.get("font") == "CambriaMath"
            and abs(right.x - mark.right) < 0.14 * em
            and abs(right.y - mark.y) < 0.18 * em
            and result
            and rendered[id(right.span)]
        ):
            rendered[id(left.span)] = result + "/" + rendered[id(right.span)]
            rendered[id(mark.span)] = rendered[id(right.span)] = ""


def _join_scripted_terms(runs: list[_Run], rendered: dict[int, str]) -> None:
    """Keep an equation on its baseline when a PDF orders blocks by superscript height."""
    active = [r for r in runs if rendered[id(r.span)].strip()]
    # Work backwards so multiple continuations retain their reading order.
    for i in range(len(active) - 1, 0, -1):
        left, right = active[i - 1], active[i]
        if (
            not left.sup
            or not left.sub
            or not right.sup
            or not right.sub
            or left.line == right.line
            or left.span.get("font") != right.span.get("font")
            or not re.fullmatch(r"\s*[=⊕⨁+−·×\-]\s*[a-zA-ZΑ-ω]\s*", left.text)
            or not re.fullmatch(r"\s*[⊕⨁+−·×\-]\s*[a-zA-ZΑ-ω]\s*", right.text)
        ):
            continue
        edge = max(left.sub[-1].right, left.sup[-1].right)
        if (
            abs(left.size - right.size) > 0.05 * left.size
            or not -0.08 <= (right.x - edge) / left.size <= 0.22
            or any(
                abs(a.y - b.y) > 0.09 * left.size
                for a, b in (
                    (left, right),
                    (left.sub[0], right.sub[0]),
                    (left.sup[0], right.sup[0]),
                )
            )
        ):
            continue
        rendered[id(left.span)] += rendered[id(right.span)]
        rendered[id(right.span)] = ""


def _stacked_labels(group: list[_Run], bars: list[Box]) -> str | None:
    """Read isolated paired scripts even if painted in reverse, on different lines."""
    tokens = [r for r in group if r.text.strip()]
    if not 3 <= len(tokens) <= 48 or not all(len(t.text) <= 4 for t in tokens):
        return None
    em = max(t.size for t in tokens)
    if tokens[0].size > 0.8 * em:
        return None  # Forward runs are already handled by script_for.
    # A duplicated animation layer may paint the same caption twice.
    # Only collapse complete, identical layers at coincident positions.
    half = len(tokens) // 2
    if len(tokens) % 2 == 0 and all(
        a.text == b.text
        and a.span.get("font") == b.span.get("font")
        and max(abs(a.x - b.x), abs(a.y - b.y), abs(a.size - b.size)) < 0.03 * em
        for a, b in zip(tokens[:half], tokens[half:], strict=True)
    ):
        tokens = tokens[:half]
    ordered = sorted(tokens, key=lambda r: r.x)
    bases = [r for r in ordered if r.size > 0.8 * em]
    if not all(
        re.fullmatch("[A-Z]", r.text)
        and r.size >= 0.94 * em
        and abs(r.y - bases[0].y) <= 0.10 * em
        for r in bases
    ):
        return None
    labels = []
    j = 0
    for base in bases:
        if j >= len(ordered) or ordered[j] is not base:
            return None
        j += 1
        above: list[_Run] = []
        below: list[_Run] = []
        while j < len(ordered) and ordered[j].size <= 0.8 * em:
            part = ordered[j]
            dy = (part.y - base.y) / em
            if not 0.49 <= part.size / em <= 0.76 or not (
                -0.62 <= dy <= -0.23 or 0.14 <= dy <= 0.38
            ):
                return None
            row = above if dy < 0 else below
            edge = row[-1].right if row else base.right
            if abs(part.x - edge) > 0.14 * em or (row and abs(row[0].y - part.y) > 0.08 * em):
                return None
            row.append(part)
            j += 1
        if len(below) != 1 or not above or abs(above[0].x - below[0].x) > 0.13 * em:
            return None
        if j < len(ordered) and max(above[-1].right, below[0].right) > ordered[j].x + 0.04 * em:
            return None
        degree = "".join(r.text for r in above)
        if not re.fullmatch(r"[a-zA-Z](?:[+\-−]\d{1,2})?", degree):
            return None
        if not re.fullmatch("[0-9]{1,2}", below[0].text):
            return None
        labels.append(replace(base, sup=above, sub=below).render(bars))
    return " ".join(labels)


def _compact_pin_labels(
    runs: list[_Run], bars: list[Box], wires: list[Box], rendered: dict[int, str]
) -> None:
    """Some slide tables draw the pin number, italic name and index as separate runs."""
    if len(wires) > 4096:
        return
    rows = [list(row) for _, row in itertools.groupby(runs, key=lambda r: r.line)]
    for i, line in enumerate(rows):
        if not 2 <= len(line) <= 3:
            continue
        first, last = line[0], line[-1]
        numbered = bool(re.fullmatch(r"[0-9]{1,2}", first.text))
        base = line[int(numbered)]
        if (
            not re.fullmatch("[A-Za-z]{1,4}", base.text)
            or not (
                "Italic" in base.span.get("font", "") or base.span.get("flags", 0) & 2
            )
            or any(r.consumed or rendered[id(r.span)] != r.text for r in line)
        ):
            continue
        em = base.size
        if (
            abs(first.y - base.y) > 0.04 * em
            or abs(first.size - em) > 0.08 * em
            or any(
                not -0.08 * em <= b.x - a.right <= 0.12 * em
                for a, b in itertools.pairwise(line)
            )
        ):
            continue
        label = (first.text if numbered else "") + base.text
        if last is not base:
            if (
                len(line) != 2 + int(numbered)
                or not re.fullmatch("[0-9]{1,3}", last.text)
                or not 0.54 <= last.size / em <= 0.78
                or not 0.06 <= (last.y - base.y) / em <= 0.36
            ):
                continue
            label += "_{" + last.text + "}"
        separate = None
        if numbered and last is base and i > 0 and len(rows[i - 1]) == 1:
            # In some diagrams the lowered index was drawn before the label.
            digit = rows[i - 1][0]
            if (
                re.fullmatch("[0-9]", digit.text)
                and rendered[id(digit.span)] == digit.text
                and 0.48 <= digit.size / em <= 0.76
                and 0.03 <= (digit.y - base.y) / em <= 0.40
                and -0.16 <= (digit.x - base.right) / em <= 0.15
            ):
                separate = digit
        right = separate.right if separate else last.right
        width = right - first.x
        # PowerPoint can place the short rule slightly to the left of the ink.
        # Require equal width and both endpoints, never just overlap with a grid.
        if any(
            0.67 <= (base.y - y1) / em <= 1.12
            and (0.69 if separate else 0.81) * width <= x1 - x0 <= 1.19 * width
            and abs(x0 - first.x) <= 0.35 * em
            and abs(x1 - right) <= (0.33 if separate else 0.24) * em
            and all(
                not (
                    wy0 - 0.6 <= y1 <= wy1 + 0.6
                    and min(abs(x0 - wx), abs(x1 - wx)) <= 0.8
                )
                for wx, wy0, _, wy1 in wires
            )
            and y1 - y0 <= 0.09 * em
            for x0, y0, x1, y1 in bars
        ):
            if separate is not None:
                label += "_{" + separate.text + "}"
                rendered[id(separate.span)] = ""
            label = r"\overline{" + label + "}"
        elif last is base:
            continue
        rendered[id(first.span)] = label
        for part in line[1:]:
            rendered[id(part.span)] = ""


def math_layout(blocks: Iterable[dict[str, Any]], page: Any = None) -> dict[int, str]:
    runs: list[_Run] = []
    groups: list[list[_Run]] = []
    for block in blocks:
        if block.get("type") != 0:
            continue
        start = len(runs)
        for line in block.get("lines", []):
            dx, dy = line.get("dir", (1, 0))
            if abs(dx - 1.0) > 0.001 or abs(dy) > 0.001:
                continue
            for span in line.get("spans", []):
                size = float(span.get("size") or 0)
                if size <= 0 or "origin" not in span or "bbox" not in span:
                    continue
                text = _plain(span.get("text", ""), span.get("font", ""))
                runs.append(
                    _Run(span, text, *span["origin"], span["bbox"][2], size, id(line))
                )
        groups.append(runs[start:])
    if not runs:
        return {}
    bars: list[Box] = []
    glyphs: dict[Any, Any] = {}
    vertical: list[Box] = []
    wires: list[Box] = []
    pairs: list[Box] = []
    if page is not None:
        from pymupdf.mupdf import FzErrorBase

        try:
            bars, pairs = _decorations(page, vertical, wires)
            if (
                pairs
                or any("ഥ" in r.text or "ത" in r.text or r.text == "Τ" for r in runs)
                or (
                    0 < len(bars) <= 512
                    and any(
                        "=" in r.text
                        or "′" in r.text
                        or re.fullmatch(
                            r"[×÷−+=\-]{2,}|[A-Z]{2,12}|[a-z] [A-Z]", r.text
                        )
                        for r in runs
                    )
                )
            ):
                glyphs = _glyphs(page)
            if 0 < len(pairs) <= 128:
                _parenthesize(glyphs, runs, pairs)
        except (
            FzErrorBase,
            RuntimeError,
            OSError,
            TypeError,
            ValueError,
            AttributeError,
            LookupError,
            ArithmeticError,
        ) as exc:
            # Missing or malformed drawings must not lose native text.
            logger.debug("PDF formula decoration unavailable: %s", exc)
    if len(bars) > 512:
        bars = []
    equations = _barred_equations(runs, bars, glyphs, page)
    if equations:
        # Blocks may also contain an independent formula on another row.
        groups = [[r for r in g if not r.consumed] for g in groups]
    if bars and glyphs:
        _mark_adjacent_variables(runs, bars, glyphs)
    equations.update(_paired_fractions(runs, bars, glyphs, vertical))
    equations.update(_layered_fraction_rows(runs, bars, glyphs, vertical))
    for group in groups:
        if any(token.consumed for token in group):
            continue
        if expression := (
            _stacked_labels(group, bars)
            or _fraction_row(group, bars, glyphs, vertical)
            or _logic_row(group, bars)
        ):
            for token in group:
                token.consumed = True
            equations[id(group[0].span)] = expression
        else:
            for layer, expr in _layered_logic(group, bars):
                for token in layer:
                    token.consumed = True
                equations[id(layer[0].span)] = expr
    _cambria_accents(runs, glyphs)
    _inline_cambria_bars(runs, bars, glyphs)
    # Slide exports sometimes paint an italic pin's smaller index first, on
    # its own line. Require two adjacent isolated glyphs in the same block.
    for group in groups:
        if len(group) < 2:
            continue
        for i, (index, base) in enumerate(itertools.pairwise(group)):
            if (
                not index.consumed and not base.consumed
                and index.line != base.line
                and (not i or group[i - 1].line != index.line)
                and (i + 2 == len(group) or group[i + 2].line != base.line)
                and 0.5 <= index.size / base.size <= 0.76
                and 0.15 <= (index.y - base.y) / base.size <= 0.36
                and -0.10 <= (index.x - base.right) / base.size <= 0.12
                and re.fullmatch("[A-Z]", index.text)
                and re.fullmatch("[A-Z]", base.text)
                and "Italic" in base.span.get("font", "")
                and base.span["font"] == index.span.get("font")
            ):
                base.sub.append(index)
                index.consumed = True
    for i, run in enumerate(runs):
        if run.consumed:
            continue
        if _SCRIPT.fullmatch(run.text.strip()):
            for base in reversed(runs[max(0, i - 10) : i]):
                if (group := run.script_for(base)) is not None:
                    group.append(run)
                    run.consumed = True
                    break
    rendered = {id(run.span): run.render(bars) for run in runs} | equations
    _cambria_fractions(runs, bars, rendered)
    _cambria_slashes(runs, glyphs, rendered, pairs)
    _join_scripted_terms(runs, rendered)
    _compact_pin_labels(runs, bars, wires, rendered)
    return rendered
