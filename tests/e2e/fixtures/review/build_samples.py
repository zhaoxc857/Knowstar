"""Build offline review originals and expected.json in an empty temporary directory."""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from xml.etree import ElementTree as ET
from xml.sax.saxutils import escape
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from fixtures.generate_fixtures import _build_pdf, _encode_png_rgb, _render_bitmap_rgb, _write_pptx

GATES = tuple((f"gate-{n}", f"GATE {n}") for n in range(1, 34))


@dataclass(frozen=True)
class Page:
    text: str
    figures: tuple[tuple[str, str | None], ...] = ()  # alias, caption (None leaves the target absent)
    state: str = "ready"
    missing: bool = False


def _examples() -> str:
    """A long physical page with independent anchors, not assumed model slice IDs."""
    sections = []
    for i in range(48):
        start, bit = divmod(i, 3)
        end = start ^ (1 << bit)
        lines = [f"KS_A09_EX{i+1:02} 卡诺图例题 {i+1} 📈  "
                 f"$F(A,B,C,D)=Σm({start},{end})$，两格恰好一位不同。"]
        for m in range(16):
            lines.append(f"输入 {m:04b} | 行 AB={m >> 2:02b} | 列 CD={m & 3:02b} | "
                         f"最小项 m{m} | 输出 {int(m in (start, end))} | "
                         "按格雷码定位，逐格核对真值表。")
        lines.append(f"圈组后消去变量 {'DCB'[bit]}，其余三位保持不变。")
        sections.append("\n".join(lines))
    return "\n\n".join(sections)


def _alpha() -> list[Page]:
    pages = [Page(f"KS_A{n:02} 数字电路 第 {n} 页") for n in range(1, 51)]
    pages[6] = Page("KS_A07_FORBIDDEN 选区前例题：求半加器的进位信号。")
    pages[7] = Page("KS_A08 卡诺图按格雷码排列，相邻两格仅一位不同。",
                    (("alpha-8-figure", "GRAY CODE\n00 01 11 10"),))
    pages[8] = Page(_examples(), (("alpha-9-figure", "K MAP AB CD\n00 01 11 10\n01 11 10 00"),))
    pages[9] = Page("KS_A10 卡诺图圈组必须是含 $2^k$ 个格子的矩形，可以跨边界但不能斜连。",
                    (("alpha-10-figure", "GROUP SIZES\n1  2  4  8  16"),))
    pages[10] = Page("KS_A11_FORBIDDEN 选区后例题：用触发器构造二进制计数器。")
    pages[47] = Page("KS_A48 电路缺失部分连线，须复核。",
                     (("left", "A --- AND --- X\nB ---"), ("right", "X --- OR --- F\n  ---"),
                      ("missing-wires", None)), "partial")
    return pages


def _beta() -> list[Page]:
    pages = [Page(f"KS_B{n:02} 数电例题 第 {n} 页") for n in range(1, 15)]
    diagram = (("beta-figure", "A BC 00 01 11 10\n0     1  0  0  1\n1     0  0  0  0"),)
    pages[1] = Page("KS_B02_HIDDEN 隐藏解答", state="hidden")
    pages[3] = Page("KS_B04 请读图写出最小项。", diagram)
    pages[13] = Page(r"KS_B14 卡诺图跨边界圈组例题：同一行最左、最右两格相邻，"
                     r"$F(A,B,C)=Σm(0,2)=\overline{A}\,\overline{C}$。", diagram)
    return pages


def _edge() -> list[Page]:
    return [
        Page("KS_EDGE_01 照常读取"),
        Page("", state="unreadable", missing=True),
        Page("", state="unreadable"),
        Page("KS_EDGE_04 多图页", GATES, "partial"),
    ]


def _picture(index: int, columns: int) -> str:
    """Give each occurrence a separate shape and relationship, even for shared media."""
    width = 8_000_000 // columns
    y, x = divmod(index, columns)
    return (
        f'<p:pic><p:nvPicPr><p:cNvPr id="{4+index}" name="Figure {index+1}"/>'
        '<p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill>'
        f'<a:blip r:embed="pic{index}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f'<p:spPr><a:xfrm><a:off x="{500_000+x*width}" y="{2_000_000+y*width//3}"/>'
        f'<a:ext cx="{width}" cy="{width//3}"/></a:xfrm>'
        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
    )


def _deck(path: Path, revision: str, pages: list[Page], reverse_files: bool = False) -> dict:
    # Reuse the existing E2E template for the package and slide scaffolding.
    stored = pages[::-1] if reverse_files else pages
    seed = BytesIO()
    # Encode each worked example as a separate DrawingML paragraph.
    paragraph = "</a:t></a:r></a:p><a:p><a:r><a:t>"
    _write_pptx(seed, [{"body": escape(p.text).replace("\n\n", paragraph), "blank": not p.text}
                       for p in stored])
    with ZipFile(seed) as archive:
        files = {name: archive.read(name) for name in archive.namelist()}
    if reverse_files:
        presentation = ET.fromstring(files["ppt/presentation.xml"])
        ids = presentation.find("{*}sldIdLst")
        ids[:] = ids[::-1]
        files["ppt/presentation.xml"] = ET.tostring(presentation, encoding="utf-8")

    rows = []
    visible = 0
    for n, page in enumerate(pages, 1):
        part = len(pages) + 1 - n if reverse_files else n
        slide = f"ppt/slides/slide{part}.xml"
        rels = f"ppt/slides/_rels/slide{part}.xml.rels"
        xml = files[slide].decode("utf-8").replace("<p:cNvSpPr/>", '<p:cNvSpPr txBox="1"/>')
        if page.state == "hidden":
            xml = xml.replace("<p:sld ", '<p:sld show="0" ', 1)
        readable_in_viewer = not page.missing and page.state != "hidden"
        if readable_in_viewer:
            visible += 1
        image_ids, digests, missing_targets = [], [], []
        for index, (alias, label) in enumerate(page.figures):
            if label is None:
                filename = f"{alias}.png"
                missing_targets.append(f"ppt/media/{filename}")
            else:
                png = _encode_png_rgb(*_render_bitmap_rgb(label.splitlines()))
                digest = sha256(png).hexdigest()
                image_ids.append(alias)
                digests.append(digest)
                filename = f"{digest}.png"
                files[f"ppt/media/{filename}"] = png
            rel = (f'<Relationship Id="pic{index}" Target="../media/{filename}" '
                   'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image"/>')
            files[rels] = files[rels].replace(b"</Relationships>", rel.encode() + b"</Relationships>")
            picture = _picture(index, min(6, len(page.figures)))
            xml = xml.replace("</p:spTree>", picture + "</p:spTree>")
        if page.missing:
            # Retain the relationship slot so later slides cannot silently shift up.
            del files[slide], files[rels]
        else:
            files[slide] = xml.encode("utf-8")
        rows.append({"page": n, "readerPage": visible if readable_in_viewer else None,
                     "state": page.state, "tokens": re.findall(r"KS_[A-Z0-9_]+", page.text),
                     "textSha256": sha256(page.text.replace("\n\n", "\n").encode()).hexdigest(),
                     "imageIds": image_ids, "imageSha256": digests, "missingImageTargets": missing_targets})

    with ZipFile(path, "x") as output:
        for name, data in sorted(files.items()):
            # ZipInfo fixes member timestamps independently of the local clock.
            output.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED)
    return {"file": path.name, "sha256": sha256(path.read_bytes()).hexdigest(),
            "revision": revision, "pages": rows}


def _batch(folder: Path, materials: dict) -> dict:
    keys = ["alpha", "beta", "many"]
    weak = ["unit04", "unit05", "unit06", "unit07"]
    for n in range(4, 16):
        key = f"unit{n:02}"
        keys.append(key)
        if key in weak:
            pages = [
                Page(f"第 {i+1} 页\n\nKS_UNIT{n:02}_{i+1:02} {n:04b} 与 {i:04b} 按位异或得到 {n ^ i:04b}。")
                for i in range(8)
            ]
        else:
            pages = [Page(f"KS_UNIT{n:02}_01 四位二进制 {n:04b} 表示十进制 {n}。")]
        materials[key] = _deck(folder / f"{key}.pptx", f"u{n:02}-1", pages)
    damaged = {}
    for key in ("unit14", "unit15"):
        # Drop the ZIP end-of-central-directory record. Keep the good original
        # for a retry at the same path in the driver's temporary import folder.
        source = folder / materials[key]["file"]
        damaged[key] = f"{key}-damaged.pptx"
        (folder / damaged[key]).write_bytes(source.read_bytes()[:-22])
    prepare = {"weakOutlines": weak, "outlineTargets": ["unit04", "unit06"],
               "picturePage": ["alpha", 48], "manyPage": ["many", 1]}
    return {"keys": keys, "damaged": damaged, "prepare": prepare}


def _history() -> dict:
    records = [
        {"courseId": "digital", "recordType": kind, "anchors": [[name, number]],
         "deleted": False, "token": f"KS_{name.upper()}_{kind.upper()}"}
        for name, number in (("alpha", 8), ("beta", 14))
        for kind in ("mistakes", "notes", "attempts", "mastery")
    ]
    records.extend([
        {"courseId": "digital", "recordType": "notes", "anchors": [["beta", 14], ["beta", 13]],
         "deleted": False, "token": "KS_QUICK_NOTE_WHOLE"},
        {"courseId": "digital", "recordType": "notes", "anchors": [["beta", 14]],
         "deleted": True, "token": "KS_DELETED_NOTE"},
        {"courseId": "outside", "recordType": "mistakes", "anchors": [["other-alpha", 8]],
         "deleted": False, "token": "KS_FOREIGN_MISTAKE"},
        {"courseId": "digital", "recordType": "notes", "anchors": [["beta", 2]],
         "deleted": False, "token": "KS_HIDDEN_NOTE"},
        {"courseId": "digital", "recordType": "mistakes", "anchors": [],
         "deleted": False, "token": "KS_UNMAPPED_MISTAKE"},
        {"courseId": "digital", "recordType": "mistakes", "anchors": [["alpha", 8], ["alpha", 11]],
         "deleted": False, "token": "KS_CROSS_CHAPTER_MISTAKE"},
    ])
    for row in records:
        row["recordId"] = row["token"].removeprefix("KS_").lower()
    mistakes = {"recordType": "mistakes", "ranges": [
        {"materialId": "alpha", "revision": "a1", "startPage": 8, "endPage": 10}]}
    notes = {"recordType": "notes", "ranges": [
        {"materialId": "beta", "revision": "b1", "startPage": 14, "endPage": 14}]}
    mixed = ["KS_ALPHA_MISTAKES", "KS_BETA_NOTES"]
    return {
        "records": records, "mixedGrantTokens": mixed,
        # Start from a completed general version. Publish a later answer separately.
        "cases": {
            "general": {"selections": [], "tokens": [], "analysisRequests": 0},
            "alphaOnly": {"selections": [mistakes], "tokens": ["KS_ALPHA_MISTAKES"], "analysisRequests": 0},
            "mixed": {"selections": [mistakes, notes], "tokens": mixed, "analysisRequests": 0},
        },
        "afterPublish": {"recordId": "later", "courseId": "digital", "recordType": "attempts",
                         "anchors": [["beta", 14]], "deleted": False, "token": "KS_LATER_ATTEMPT"},
        "fault": {"kind": "personal_notes", "error": "invalid_output", "preserveGeneral": True,
                  "retryKinds": ["personal_notes"]},
    }


def _events(n: int, at_ms: int) -> list[dict]:
    # Sequence within the session breaks ties, even when the clock doesn't advance.
    kinds = {1: ["submit", "reveal"], 2: ["reveal", "submit"], 4: ["hint", "submit"]}
    actions = kinds.get(n, ["submit"]) + ["selfGrade"]
    events = [{"kind": kind, "eventId": f"e{n}-{kind}", "atMs": at_ms} for kind in actions]
    events[-1]["score"] = 0 if n in (3, 7) else 1
    return events


def _retests() -> list[dict]:
    # Independent snapshots. Pool 1 was revealed. Pools 4/5 are prepared in advance.
    return [
        {"count": count, "prepared": prepared, "existingOnly": existing_only,
         "candidates": ["pool-4", "pool-5", "pool-2"] if prepared else ["pool-2", "pool-3"],
         "missing": missing, "generate": generate, "ready": ready}
        for count, prepared, existing_only, missing, generate, ready in [
            (3, False, False, 1, 1, 3), (3, True, False, 0, 0, 3),
            (4, True, False, 1, 1, 4), (3, False, True, 1, 0, 2),
        ]
    ]


def _practice() -> dict:
    # Monday UTC. Keep order and clock separate so drivers can replay delayed grading.
    start = 1_767_571_200_000
    friday = start + 96 * 3_600_000
    submissions = [
        {"questionId": f"q{n}", "kind": "short_answer", "style": "layered",
         "stem": f"在四变量卡诺图中定位最小项 m{n}，说明理由。",
         "anchor": ["alpha", 8], "cardKey": f"card-{n}",
         "answerKey": f"KS_KEY_{n:02} AB={n >> 2:02b}，CD={n & 3:02b}。",
         "sessionId": f"s{n}", "attemptId": f"attempt-{n}", "answer": f"KS_ANSWER_{n:02}",
         "submittedMs": start + n - 1, "events": _events(n, start + n - 1), "assisted": n in (2, 4)}
        for n in range(1, 11)
    ]
    states = ["revealed", "unseen", "unseen", "reserved", "reserved"]
    return {
        "startMs": start, "dueMs": start + 72 * 3_600_000,
        "submissions": submissions, "gradeIds": ["attempt-3", "attempt-7"],
        "grading": {
            "concurrentQuoteIds": ["quote-a", "quote-b"],
            "fault": {"attemptId": "attempt-7", "error": "invalid_output", "round": 1},
            "sentAnswers": [["KS_ANSWER_03", "KS_ANSWER_07"], ["KS_ANSWER_07"]],
            "attemptCounts": [10, 10, 10], "mistakes": [["attempt-3", "attempt-7"], ["attempt-7"], []],
        },
        "objective": {"questionId": "tf", "kind": "tf", "stem": "对角格必相邻。", "answerKey": False},
        "otherStyle": {"questionId": "q1", "style": "exam", "stem": submissions[0]["stem"],
                       "answerKey": submissions[0]["answerKey"], "anchor": ["alpha", 8], "kind": "short_answer"},
        "revision": {"questionId": "variant", "stem": "圈出最小项 m1 和 m3，说明消去的变量。",
                     "answerKey": "KS_VARIANT_KEY 消去 C。", "kind": "short_answer", "anchor": ["alpha", 8],
                     "answer": "KS_VARIANT_REPLY", "attemptId": "attempt-v", "sessionId": "sv",
                     "submittedMs": friday + 1, "events": _events(11, friday + 1)},
        # The assisted control is replayed on its own. The other three share one timeline.
        "observations": [
            {"atMs": start + 1, "stage": "assisted", "source": "self", "evidence": ["attempt-2"]},
            {"atMs": start, "stage": "independent", "source": "self", "evidence": ["attempt-1"]},
            {"atMs": friday, "stage": "independent", "source": "ai", "evidence": ["attempt-1"]},
            {"atMs": friday + 1, "stage": "retained", "source": "self", "evidence": ["attempt-1", "attempt-v"]},
        ],
        "retests": _retests(), "publicPoolIds": ["pool-1", "pool-2", "pool-3"],
        "pool": [{"state": state, "questionId": f"pool-{n}", "stem": f"KS_POOL_{n:02} 找出 m{n} 的相邻格。",
                  "answerKey": f"KS_POOL_KEY_{n:02} 例如 m{n ^ 1}。"}
                 for n, state in enumerate(states, 1)],
    }


def _calendar() -> dict:
    return {
        "dailyBudgets": [120] * 5, "demand": 1080, "conflictBudget": 45,
        "units": [
            {"kpId": f"k{n:02}", "difficulty": 1 if n == 1 else 3 if n <= 31 else 2,
             "importance": 5 if 2 <= n <= 31 else 2, "assisted": n == 2,
             "prerequisite": "k01" if n == 32 else None}
            for n in range(1, 55)
        ],
        # Resolve offsets from the driver's local date. Even a finished slot counts
        # toward the round's maximum due time. Early unclaimed slots stay private.
        "batches": [
            {"batch": "first", "offset": 0, "minute": 480, "status": "started", "claimed": True},
            {"batch": "first", "offset": 0, "minute": 510, "status": "done", "claimed": True},
            {"batch": "next", "offset": 3, "minute": 480, "status": "reserved", "claimed": True},
            {"batch": "advance", "offset": 0, "minute": 480, "status": "reserved", "claimed": False},
        ],
        "moved": [150, 150, 60],
        "slots": [
            {"courseId": "digital", "minutes": 180, "completed": 20},
            {"courseId": "signal", "minutes": 120, "manual": True, "startMinute": 840},
            {"courseId": "english", "minutes": 60, "locked": True, "startMinute": 1080},
        ],
        "retests": [
            {"planId": "daily", "occurrenceKey": "digital-1", "day": "2026-01-05", "minutes": 20},
            {"planId": "sprint", "occurrenceKey": "digital-1", "day": "2026-01-05", "minutes": 20},
            {"planId": "daily", "occurrenceKey": "digital-2", "day": "2026-01-08", "minutes": 20},
        ],
    }


def _semester(folder: Path, materials: dict) -> dict:
    # Fixture aliases are resolved to importer-generated IDs by the cross-layer driver.
    lessons = [
        ("卡诺图", "格雷码相邻格仅一位不同。", "边界两侧的格子也可能相邻。"),
        ("时序电路", "上升沿触发器在上升沿采样。", "保持时间从有效沿之后计算。"),
        ("计数器", "模四计数器需要两位状态。", "同步计数器采用共同的时钟。"),
        ("存储器", "地址线用来选择存储单元。", "读写控制信号决定访问方向。"),
    ]
    pages = [Page(f"KS_TERM_D{2*i+j} {title} {body}")
             for i, (title, first, second) in enumerate(lessons)
             for j, body in enumerate((first, second), 1)]
    materials["term-digital"] = _deck(folder / "term-digital.pptx", "term-d1", pages)
    materials["term-english"] = _deck(folder / "term-english.pptx", "term-e1", [
        Page("KS_TERM_E1 Reading comprehension"), Page("KS_TERM_E2 Vocabulary review")])
    cursor = {"materialId": "term-digital", "revision": "term-d1", "chapterId": None, "page": None}
    return {
        "planId": "shared",
        "courses": {
            "digital": {
                "materialId": "term-digital",
                "chapters": [{"id": f"term-{i+1}", "title": title, "startPage": 2*i+1, "endPage": 2*i+2}
                             for i, (title, _, _) in enumerate(lessons)],
                "points": {"kmap": 1, "timing": 3, "next": 5, "later": 7, "done": 2, "manual": 4,
                           "card-d": 2, "due": 4, "future": 6, "advance": 8},
            },
            "english": {
                "materialId": "term-english",
                "chapters": [{"id": "term-e", "title": "Reading", "startPage": 1, "endPage": 2}],
                "points": {"fixed": 1, "card-e": 2},
            },
        },
        "cursors": {
            "chapter": dict(cursor, chapterId="term-2"),
            "page": dict(cursor, page=3),
            "missingChapter": dict(cursor, chapterId="term-removed"),
            "missingPage": dict(cursor, page=9),
            "oldRevision": dict(cursor, revision="term-d0", page=3),
        },
        "answers": [
            {"questionId": "term-q1", "kpId": "kmap", "stem": "卡诺图相邻格有几位不同？",
             "answerKey": "一位", "answer": "KS_TERM_KMAP", "events": ["submit", "selfGrade"],
             "score": 1, "stage": "independent"},
            {"questionId": "term-q2", "kpId": "timing", "stem": "上升沿触发器何时采样？",
             "answerKey": "上升沿", "answer": "KS_TERM_TIMING", "events": ["hint", "submit", "selfGrade"],
             "score": 1, "stage": "assisted"},
        ],
        # All offsets refer to local calendar days, never a fixed 24-hour duration.
        "cards": [
            {"courseId": "digital", "kpId": "card-d", "offset": -1, "minute": 480},
            {"courseId": "english", "kpId": "card-e", "offset": -1, "minute": 510},
        ],
        "reminders": [
            {"mode": "classroom", "dueCards": 2, "firstDueCourseId": "digital"},
            {"mode": "free", "dueCards": 1, "firstDueCourseId": "english"},
            {"mode": "classroom", "dueCards": 2, "firstDueCourseId": "digital"},
        ],
        "batches": [
            {"courseId": "digital", "kpId": kp, "batch": f"term-{kp}", "offset": offset,
             "minute": 0, "claimed": claimed}
            for kp, offset, claimed in [("due", 0, True), ("future", 3, True), ("advance", 0, False)]
        ],
        "slots": [
            {"courseId": "digital", "kpId": "done", "minutes": 20, "startMinute": None, "completed": True},
            {"courseId": "digital", "kpId": "manual", "minutes": 20, "startMinute": 840, "completed": False},
            {"courseId": "english", "kpId": "fixed", "minutes": 60, "startMinute": 1080, "completed": False},
        ],
        "days": [{"offset": 0, "digital": 240, "english": 60, "totalMinutes": 300},
                 {"offset": 1, "digital": 240, "english": 60, "totalMinutes": 300},
                 {"offset": 3, "digital": 20, "english": 0, "totalMinutes": 20}],
        "localTimes": [{"offset": 0, "minute": 1439}, {"offset": 1, "minute": 1}],
        "goal": {"goal": "pass", "examOffset": 5, "focusKpIds": ["timing"]},
    }


def build_samples(folder: Path) -> dict:
    folder.mkdir(parents=True, exist_ok=True)
    if any(folder.iterdir()):
        raise FileExistsError("Use an empty fixture directory")
    materials = {
        "alpha": _deck(folder / "alpha.pptx", "a1", _alpha()),
        "beta": _deck(folder / "beta.pptx", "b1", _beta(), reverse_files=True),
        "edge": _deck(folder / "edge.pptx", "e1", _edge()),
        "many": _deck(folder / "many.pptx", "m1", [Page("KS_MANY_01 多图页", GATES)]),
    }
    batch = _batch(folder, materials)
    semester = _semester(folder, materials)
    (folder / "other-alpha.pptx").write_bytes((folder / "alpha.pptx").read_bytes())
    scan = _render_bitmap_rgb(["K MAP SCAN", "A + B = 1"])
    (folder / "scan.pdf").write_bytes(_build_pdf([{"image_rgb": scan}]))
    # Like generate_fixtures.py, use only the OLE signature for the missing-soffice path.
    (folder / "legacy.ppt").write_bytes(bytes.fromhex("d0cf11e0a1b11ae1") + bytes(504))
    edge = {"scan": "scan.pdf", "missingSoffice": "legacy.ppt",
            "duplicate": {"courseId": "outside", "title": "数电", "file": "other-alpha.pptx"}}
    selected = [["alpha", 8], ["alpha", 9], ["alpha", 10], ["beta", 14]]
    readable, forbidden = [], []
    for key, material in materials.items():
        for row in material["pages"]:
            bucket = readable if [key, row["page"]] in selected else forbidden
            bucket.extend(row["tokens"])
    history, practice = _history(), _practice()
    forbidden.extend(item["answer"] for item in semester["answers"])
    forbidden.extend(row["token"] for row in history["records"])
    forbidden.append(history["afterPublish"]["token"])
    answered = practice["submissions"] + [practice["revision"]]
    forbidden.extend(case["answer"] for case in answered)
    forbidden.extend(q["answerKey"].split()[0] for q in answered + practice["pool"])
    forbidden.extend(q["stem"].split()[0] for q in practice["pool"])
    expected = {"courseId": "digital", "title": "数电", "materials": materials, "selectedPages": selected,
                "readableTokens": readable, "forbiddenTokens": forbidden, "edge": edge,
                "history": history, "practice": practice, "calendar": _calendar(), "batch": batch,
                "semester": semester}
    (folder / "expected.json").write_text(
        json.dumps(expected, ensure_ascii=False, indent=2) + "\n", encoding="utf-8", newline="\n"
    )
    return expected


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    build_samples(parser.parse_args().folder)
