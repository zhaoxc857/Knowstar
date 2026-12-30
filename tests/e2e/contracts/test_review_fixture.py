"""Read the generated originals independently of the review fixture builder."""

import json
import posixpath
import re
import subprocess
import sys
from collections import Counter
from datetime import datetime, timezone
from hashlib import sha256
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import BadZipFile, ZipFile

import pytest

from fixtures.review.build_samples import build_samples

pytestmark = pytest.mark.contracts
BUILDER = Path(__file__).resolve().parents[1] / "fixtures/review/build_samples.py"
REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"


def test_builds_reproducible_originals_in_a_fresh_directory(tmp_path):
    def generate(folder):
        result = subprocess.run([sys.executable, "-B", str(BUILDER), str(folder)], capture_output=True)
        assert result.returncode == 0, result.stderr
        expected = json.loads((folder / "expected.json").read_text(encoding="utf-8"))
        assert expected["courseId"] == "digital"
        files = {file.name: file.read_bytes() for file in folder.iterdir()}
        assert {"alpha.pptx", "beta.pptx", "edge.pptx", "scan.pdf", "legacy.ppt"} <= files.keys()
        return files

    assert generate(tmp_path / "甲") == generate(tmp_path / "乙")


def test_rejects_nonempty_output_before_writing(tmp_path):
    existing = tmp_path / "alpha.pptx"
    existing.write_bytes(b"do not touch")
    with pytest.raises(FileExistsError):
        build_samples(tmp_path)
    assert list(tmp_path.iterdir()) == [existing]
    assert existing.read_bytes() == b"do not touch"


def _relationships(archive, owner):
    directory, name = posixpath.split(owner)
    relationships = ET.fromstring(archive.read(f"{directory}/_rels/{name}.rels"))
    return {r.attrib["Id"]: posixpath.normpath(posixpath.join(directory, r.attrib["Target"]))
            for r in relationships}


def _read_pages(path):
    """Follow slide IDs and blips in document order, independently of ZIP entry names."""
    with ZipFile(path) as archive:
        presentation = "ppt/presentation.xml"
        slides = ET.fromstring(archive.read(presentation)).find("{*}sldIdLst")
        targets = _relationships(archive, presentation)
        pages = []
        visible = 0
        for number, slide in enumerate(slides, 1):
            name = targets[slide.attrib[REL + "id"]]
            row = dict(page=number, readerPage=None, images=[], missingImages=[], text="", part=name)
            pages.append(row)
            if name not in archive.namelist():
                row["missing"] = True
                continue
            xml = ET.fromstring(archive.read(name))
            if xml.get("show", "1") not in ("0", "false"):
                visible += 1
                row["readerPage"] = visible
            parts = ("".join(node.text or "" for node in p.findall(".//{*}t"))
                     for p in xml.findall(".//{*}p"))
            row["paragraphs"] = [part for part in parts if part]
            row["text"] = "\n".join(row["paragraphs"])
            rels = _relationships(archive, name)
            for blip in xml.findall(".//{*}blip"):
                target = rels[blip.attrib[REL + "embed"]]
                if target not in archive.namelist():
                    row["missingImages"].append(target)
                    continue
                image = archive.read(target)
                assert image.startswith(b"\x89PNG\r\n\x1a\n")
                row["images"].append(sha256(image).hexdigest())
    return pages


def _check_deck(path, material):
    pages = _read_pages(path)
    for actual, expected in zip(pages, material["pages"], strict=True):
        assert actual["page"] == expected["page"]
        assert actual["readerPage"] == expected["readerPage"], "reader page"
        assert actual["missingImages"] == expected.get("missingImageTargets", []), "missing image"
        assert actual["images"] == expected["imageSha256"], "image order"
        assert re.findall(r"KS_[A-Z0-9_]+", actual["text"]) == expected["tokens"], "page tokens"
        assert sha256(actual["text"].encode()).hexdigest() == expected["textSha256"], "page text"
    assert sha256(path.read_bytes()).hexdigest() == material["sha256"]
    return pages


@pytest.fixture(scope="module")
def samples(tmp_path_factory):
    root = tmp_path_factory.mktemp("review")
    return root, build_samples(root)


def test_batch_import_has_13_readable_decks_and_two_repairable_in_place(samples, tmp_path):
    root, manifest = samples
    batch = manifest["batch"]
    assert len(batch["keys"]) == len(set(batch["keys"])) == 15
    assert {"alpha", "beta", "many"} <= set(batch["keys"])
    assert set(batch["damaged"]) == {"unit14", "unit15"}
    inputs = {}
    for key in batch["keys"]:
        spec = manifest["materials"][key]
        path = tmp_path / spec["file"]
        path.write_bytes((root / batch["damaged"].get(key, spec["file"])).read_bytes())
        inputs[key] = path
    assert len(set(inputs.values())) == len(list(tmp_path.glob("*.pptx"))) == 15
    initial = {key: sha256(path.read_bytes()).hexdigest() for key, path in inputs.items()}
    assert len(set(initial.values())) == 15
    for key, path in inputs.items():
        spec = manifest["materials"][key]
        if key in batch["damaged"]:
            with pytest.raises(BadZipFile):
                _read_pages(path)
            path.write_bytes((root / spec["file"]).read_bytes())
        else:
            _check_deck(path, spec)
    repaired = {key: sha256(path.read_bytes()).hexdigest() for key, path in inputs.items()}
    assert {key for key in inputs if repaired[key] != initial[key]} == {"unit14", "unit15"}
    assert len(set(repaired.values())) == 15
    tokens = set()
    for key, path in inputs.items():
        for page in _check_deck(path, manifest["materials"][key]):
            markers = re.findall(r"KS_[A-Z0-9_]+", page["text"])
            assert markers and len(markers) == len(set(markers)) and tokens.isdisjoint(markers)
            tokens.update(markers)
    assert tokens - set(manifest["readableTokens"]) <= set(manifest["forbiddenTokens"])


def test_prepare_selects_two_of_four_flat_decks_and_independent_picture_pages(samples):
    root, manifest = samples
    batch = manifest["batch"]
    plan = batch["prepare"]
    weak = set(plan["weakOutlines"])
    assert len(weak) == len(plan["weakOutlines"]) == 4
    assert weak <= set(batch["keys"]) - set(batch["damaged"])
    assert len(plan["outlineTargets"]) == len(set(plan["outlineTargets"])) == 2
    assert set(plan["outlineTargets"]) < weak
    for key in weak:
        spec = manifest["materials"][key]
        rows = _check_deck(root / spec["file"], spec)
        assert len(rows) >= 8
        for n, row in enumerate(rows, 1):
            assert row["readerPage"] == n
            assert row["paragraphs"][0] == f"第 {n} 页"
            assert row["paragraphs"][1].startswith(f"KS_{key.upper()}_{n:02} ")
    assert plan["picturePage"] == ["alpha", 48]
    assert plan["manyPage"] == ["many", 1]
    for (key, page), count in [(plan["picturePage"], 2), (plan["manyPage"], 33)]:
        assert key in batch["keys"] and key not in batch["damaged"]
        spec = manifest["materials"][key]
        row = _check_deck(root / spec["file"], spec)[page - 1]
        assert len(set(row["images"])) == count


def test_physical_pages_hidden_slide_formula_and_repeat_images(samples):
    root, manifest = samples
    alpha, beta = (manifest["materials"][name] for name in ("alpha", "beta"))
    a = _check_deck(root / alpha["file"], alpha)
    b = _check_deck(root / beta["file"], beta)
    assert (alpha["revision"], beta["revision"]) == ("a1", "b1")
    assert len(a) >= 50 and len(b) == 14
    assert [row["readerPage"] for row in a] == list(range(1, len(a) + 1))
    assert [row["readerPage"] for row in b] == [1, None, *range(2, 14)]
    assert b[0]["part"] != "ppt/slides/slide1.xml"
    assert beta["pages"][1]["state"] == "hidden"
    assert len(b[13]["images"]) == 1 and b[13]["images"] == b[3]["images"]
    assert "跨边界" in b[13]["text"] and r"\overline{A}\,\overline{C}" in b[13]["text"]
    assert all("卡诺图" in row["text"] and row["images"] for row in a[7:10])
    assert len(a[8]["text"]) >= 40_000 and "📈" in a[8]["text"]
    assert [p.split()[0] for p in a[8]["paragraphs"]] == [f"KS_A09_EX{i:02}" for i in range(1, 49)]
    assert len(set(a[47]["images"])) == 2 and alpha["pages"][47]["state"] == "partial"
    assert alpha["pages"][47]["imageIds"] == ["left", "right"]
    assert beta["pages"][3]["imageIds"] == beta["pages"][13]["imageIds"] == ["beta-figure"]
    for i in (8, 9, 10):
        assert alpha["pages"][i-1]["imageIds"] == [f"alpha-{i}-figure"]


def test_partial_diagram_has_two_originals_and_a_dangling_image_reference(samples):
    root, manifest = samples
    alpha = manifest["materials"]["alpha"]
    rows = _check_deck(root / alpha["file"], alpha)
    assert [r["page"] for r in rows if r["missingImages"]] == [48]
    assert len(rows[47]["missingImages"]) == 1
    assert rows[47]["missingImages"][0].startswith("ppt/media/")
    assert len(rows[47]["images"]) == len(set(rows[47]["images"])) == 2


def test_selection_covers_every_example_and_excludes_neighbors(samples):
    root, manifest = samples
    assert manifest["selectedPages"] == [["alpha", 8], ["alpha", 9], ["alpha", 10], ["beta", 14]]
    selected, excluded = [], []
    for name in ("alpha", "beta"):
        rows = _read_pages(root / f"{name}.pptx")
        for row in rows:
            tokens = re.findall(r"KS_[A-Z0-9_]+", row["text"])
            assert tokens
            bucket = selected if [name, row["page"]] in manifest["selectedPages"] else excluded
            bucket.extend(tokens)
    assert all(n == 1 for n in Counter(selected + excluded).values())
    assert len(selected) > 41
    assert {"KS_A09_EX01", "KS_A09_EX24", "KS_A09_EX48"} <= set(selected)
    assert {"KS_A07_FORBIDDEN", "KS_A11_FORBIDDEN", "KS_B02_HIDDEN"} <= set(excluded)
    assert selected == manifest["readableTokens"]
    assert set(excluded) <= set(manifest["forbiddenTokens"])
    assert set(selected).isdisjoint(manifest["forbiddenTokens"])


@pytest.mark.parametrize("mutation,error", [
    ("swap-images", "image order"),
    ("replace-missing-image", "missing image"),
    ("duplicate-token", "page tokens"),
    ("truncate", "page text"),
    ("unhide", "reader page"),
])
def test_damage_is_detected_before_file_digest_check(samples, tmp_path, mutation, error):
    root, manifest = samples
    name = "beta" if mutation == "unhide" else "alpha"
    spec = manifest["materials"][name]
    with ZipFile(root / spec["file"]) as archive:
        files = {part: archive.read(part) for part in archive.namelist()}
    if mutation == "swap-images":
        first, second = spec["pages"][47]["imageSha256"]
        by_digest = {sha256(data).hexdigest(): part for part, data in files.items()}
        x, y = by_digest[first], by_digest[second]
        files[x], files[y] = files[y], files[x]
    elif mutation == "replace-missing-image":
        page = spec["pages"][47]
        original = next(data for data in files.values() if sha256(data).hexdigest() == page["imageSha256"][0])
        files[page["missingImageTargets"][0]] = original
    elif mutation == "truncate":
        # Delete the end of the last worked example but leave all 48 markers intact.
        slide = "ppt/slides/slide9.xml"
        text, closing = files[slide].rsplit(b"</a:t>", 1)
        assert b"KS_A09_EX48" in text
        files[slide] = text.rsplit(b"\n", 1)[0] + b"</a:t>" + closing
    else:
        old, new = ((b'show="0"', b'show="1"') if mutation == "unhide"
                    else (b"KS_A09_EX48", b"KS_A09_EX01"))
        files = {part: data.replace(old, new) for part, data in files.items()}
    modified = tmp_path / "damaged.pptx"
    with ZipFile(modified, "w") as archive:
        for part, data in files.items():
            archive.writestr(part, data)
    with pytest.raises(AssertionError, match=error):
        _check_deck(modified, spec)


def test_missing_and_blank_pages_do_not_drop_the_33rd_figure(samples):
    root, manifest = samples
    edge = manifest["materials"]["edge"]
    rows = _check_deck(root / edge["file"], edge)
    assert [r["readerPage"] for r in rows] == [1, None, 2, 3]
    assert rows[1]["missing"] and not rows[2]["text"] and not rows[2]["images"]
    assert [p["state"] for p in edge["pages"][1:3]] == ["unreadable", "unreadable"]
    assert len(set(rows[3]["images"])) == len(rows[3]["images"]) == 33


def test_standalone_33_figures_deck_has_all_relationship_targets(samples):
    root, manifest = samples
    many = manifest["materials"]["many"]
    path = root / many["file"]
    row, = _check_deck(path, many)
    assert row["readerPage"] == 1 and many["pages"][0]["state"] == "ready"
    assert len(set(row["images"])) == len(row["images"]) == 33
    assert row["images"] == manifest["materials"]["edge"]["pages"][3]["imageSha256"]
    with ZipFile(path) as archive:
        # Without a preset geometry or text-box flag, general shape enumerators can fail
        # on the template's title and body before they reach the first picture.
        for shape in ET.fromstring(archive.read(row["part"])).findall(".//{*}sp"):
            assert shape.find("./{*}nvSpPr/{*}cNvSpPr").get("txBox") == "1"
        for part in archive.namelist():
            if part.endswith(".rels"):
                parent = posixpath.dirname(posixpath.dirname(part))
                for rel in ET.fromstring(archive.read(part)):
                    assert posixpath.normpath(posixpath.join(parent, rel.attrib["Target"])) in archive.namelist()


def test_edge_scan_has_no_text_layer_and_duplicate_is_a_separate_file(samples):
    root, manifest = samples
    edge = manifest["edge"]
    pdf = (root / edge["scan"]).read_bytes()
    assert pdf.startswith(b"%PDF-") and b"/Subtype /Image" in pdf and b"/Im1 Do" in pdf
    assert b"BT\n" not in pdf
    assert (root / edge["missingSoffice"]).read_bytes().startswith(bytes.fromhex("d0cf11e0a1b11ae1"))
    copy = edge["duplicate"]
    alpha = manifest["materials"]["alpha"]
    assert copy["courseId"] != manifest["courseId"] and copy["file"] != alpha["file"]
    assert sha256((root / copy["file"]).read_bytes()).hexdigest() == alpha["sha256"]


def test_history_grants_do_not_cross_product_record_types_and_chapters(samples):
    _, manifest = samples
    history = manifest["history"]
    grants = {("alpha", "mistakes"), ("beta", "notes")}
    allowed, seen = [], set()
    for row in history["records"]:
        token = row["token"]
        assert token in manifest["forbiddenTokens"] and token not in seen
        seen.add(token)
        if row["deleted"] or row["courseId"] != "digital" or len(row["anchors"]) != 1:
            continue
        name, page = row["anchors"][0]
        if (name, row["recordType"]) in grants and [name, page] in manifest["selectedPages"]:
            allowed.append(token)
    assert sorted(allowed) == sorted(history["mixedGrantTokens"]) == ["KS_ALPHA_MISTAKES", "KS_BETA_NOTES"]
    assert any(r["deleted"] for r in history["records"])
    assert any(len(r["anchors"]) > 1 and r["recordType"] == "notes" for r in history["records"])
    assert any(r["courseId"] == manifest["edge"]["duplicate"]["courseId"] for r in history["records"])
    for material in ("ALPHA", "BETA"):
        for kind in ("MISTAKES", "NOTES", "ATTEMPTS", "MASTERY"):
            assert f"KS_{material}_{kind}" in seen


def test_practice_distinguishes_shared_revised_revealed_and_reserved_questions(samples):
    _, manifest = samples
    practice = manifest["practice"]
    cases = practice["submissions"]
    assert len(cases) == len({q["questionId"] for q in cases}) == 10
    assert len({q["attemptId"] for q in cases}) == len({q["sessionId"] for q in cases}) == 10
    assert all(q["kind"] == "short_answer" for q in cases)
    assert practice["gradeIds"] == [cases[2]["attemptId"], cases[6]["attemptId"]]
    assert practice["objective"]["kind"] == "tf"
    assert practice["otherStyle"]["questionId"] == cases[0]["questionId"]
    assert practice["otherStyle"]["stem"] == cases[0]["stem"]
    assert practice["revision"]["stem"] != cases[0]["stem"]
    assert practice["revision"]["questionId"] != cases[0]["questionId"]
    assert Counter(q["state"] for q in practice["pool"]) == {"reserved": 2, "unseen": 2, "revealed": 1}
    assert len({q["questionId"] for q in practice["pool"] + cases}) == 15
    assert cases[0]["submittedMs"] == practice["startMs"]
    assert practice["dueMs"] - cases[0]["submittedMs"] == 72 * 3_600_000


def _check_grants(manifest):
    history = manifest["history"]
    records = history["records"]
    assert any(not r["anchors"] for r in records)
    assert any(["beta", 2] in r["anchors"] for r in records)
    assert len(records) == len({r["recordId"] for r in records})
    for name, tokens in [("general", []), ("alphaOnly", ["KS_ALPHA_MISTAKES"]),
                         ("mixed", ["KS_ALPHA_MISTAKES", "KS_BETA_NOTES"])]:
        case = history["cases"][name]
        granted = {}
        for grant in case["selections"]:
            pages = set()
            for span in grant["ranges"]:
                key = span["materialId"]
                assert span["revision"] == manifest["materials"][key]["revision"]
                for page in range(span["startPage"], span["endPage"] + 1):
                    assert [key, page] in manifest["selectedPages"]
                    pages.add((key, page))
            granted[grant["recordType"]] = pages
        allowed = [r["token"] for r in records if r["courseId"] == "digital" and not r["deleted"]
                   and r["anchors"] and all(tuple(a) in granted.get(r["recordType"], ()) for a in r["anchors"])]
        assert sorted(allowed) == case["tokens"] == tokens, "record scope"
        assert case["analysisRequests"] == 0
    assert history["afterPublish"]["token"] in manifest["forbiddenTokens"]
    assert history["afterPublish"]["token"] not in {r["token"] for r in records}
    assert history["fault"]["retryKinds"] == ["personal_notes"]
    assert history["fault"]["preserveGeneral"] is True


def _check_grading(practice):
    cases, grading = practice["submissions"], practice["grading"]
    assert [q["answer"] for q in cases] == [f"KS_ANSWER_{n:02}" for n in range(1, 11)]
    assert {tuple(q["anchor"]) for q in cases} == {("alpha", 8)}
    assert len({q["cardKey"] for q in cases}) == 10
    event_ids = [e["eventId"] for q in cases for e in q["events"]]
    assert len(event_ids) == len(set(event_ids))
    for q in cases:
        kinds = [e["kind"] for e in q["events"]]
        assert kinds.count("submit") == 1 and kinds[-1] == "selfGrade"
        assert {e["atMs"] for e in q["events"]} == {q["submittedMs"]}
        assisted = bool({"hint", "reveal"}.intersection(kinds[:kinds.index("submit")]))
        assert assisted == q["assisted"], "assistance order"
    wrong = [q["attemptId"] for q in cases if q["events"][-1]["score"] == 0]
    assert wrong == practice["gradeIds"] == ["attempt-3", "attempt-7"]
    assert len(set(grading["concurrentQuoteIds"])) == 2
    assert grading["fault"]["attemptId"] == "attempt-7"
    assert grading["sentAnswers"] == [["KS_ANSWER_03", "KS_ANSWER_07"], ["KS_ANSWER_07"]], "retry scope"
    assert grading["mistakes"] == [wrong, ["attempt-7"], []]
    assert grading["attemptCounts"] == [10, 10, 10]


def _check_retests(practice):
    pool = {q["questionId"]: q for q in practice["pool"]}
    plans = practice["retests"]
    assert [p["count"] for p in plans] == [3, 3, 4, 3]
    assert [p["generate"] for p in plans] == [1, 0, 1, 0]
    assert [p["existingOnly"] for p in plans] == [False, False, False, True]
    for plan in plans:
        ids = plan["candidates"]
        assert len(ids) == len(set(ids))
        states = Counter(pool[q]["state"] for q in ids)
        expected = {"unseen": 1, "reserved": 2} if plan["prepared"] else {"unseen": 2}
        assert states == expected
        assert plan["ready"] == len(ids) + plan["generate"]
        assert plan["missing"] == plan["count"] - len(ids)
    reserved = {q["questionId"] for q in pool.values() if q["state"] == "reserved"}
    assert set(practice["publicPoolIds"]) == set(pool) - reserved, "reserved leak"


def test_personal_grants_filter_unmapped_and_hidden_records(samples):
    _, manifest = samples
    _check_grants(manifest)


def test_duplicate_quote_and_failed_grading_preserve_attempts(samples):
    practice = samples[1]["practice"]
    assert [e["kind"] for e in practice["submissions"][0].get("events", [])] == ["submit", "reveal", "selfGrade"]
    _check_grading(practice)


def test_retest_plans_use_prepared_questions_without_exposing_them(samples):
    practice = samples[1]["practice"]
    assert len(practice.get("retests", [])) == 4
    _check_retests(practice)


def test_stage_clock_distinguishes_regrade_from_a_new_variant(samples):
    _, manifest = samples
    practice = manifest["practice"]
    assert len(practice.get("observations", [])) == 4
    before, after, regraded, variant = practice["observations"]
    first, second = practice["submissions"][:2]
    assert [first["assisted"], second["assisted"]] == [False, True]
    assert [o["stage"] for o in practice["observations"]] == ["assisted", "independent", "independent", "retained"]
    assert before["evidence"] == [second["attemptId"]]
    assert regraded["evidence"] == after["evidence"] == [first["attemptId"]]
    assert variant["evidence"] == [first["attemptId"], practice["revision"]["attemptId"]]
    assert [o["source"] for o in practice["observations"]] == ["self", "self", "ai", "self"]
    assert after["atMs"] < practice["dueMs"] < regraded["atMs"] < variant["atMs"]
    assert datetime.fromtimestamp(regraded["atMs"] / 1000, timezone.utc).weekday() == 4


def test_private_sentinels_cover_keys_and_answers_without_collisions(samples):
    _, manifest = samples
    p = manifest["practice"]
    cards = p["submissions"] + p["pool"] + [p["revision"]]
    assert all(q.get("answerKey") for q in cards)
    markers = [q["answerKey"].split()[0] for q in cards]
    markers += [q["answer"] for q in p["submissions"] + [p["revision"]]]
    markers += [q["stem"].split()[0] for q in p["pool"]]
    assert all(re.fullmatch(r"KS_[A-Z0-9_]+", token) for token in markers)
    assert len(set(markers)) == len(markers)
    assert set(markers) <= set(manifest["forbiddenTokens"])
    assert all(n == 1 for n in Counter(manifest["forbiddenTokens"] + manifest["readableTokens"]).values())


@pytest.mark.parametrize("fault,reason", [
    ("grant", "record scope"), ("order", "assistance order"),
    ("retry", "retry scope"), ("leak", "reserved leak"),
])
def test_oracle_detects_corrupted_history_or_practice(samples, fault, reason):
    manifest = json.loads((samples[0] / "expected.json").read_text(encoding="utf-8"))
    assert manifest == samples[1]
    practice = manifest["practice"]
    if fault == "grant":
        mixed = manifest["history"]["cases"]["mixed"]["selections"]
        mixed[0]["ranges"].extend(mixed[1]["ranges"])
    elif fault == "order":
        events = practice["submissions"][0]["events"]
        events[0], events[1] = events[1], events[0]
    elif fault == "retry":
        practice["grading"]["sentAnswers"][1].append("KS_ANSWER_03")
    else:
        practice["publicPoolIds"].append("pool-4")
    with pytest.raises(AssertionError, match=reason):
        _check_grants(manifest)
        _check_grading(practice)
        _check_retests(practice)


def test_calendar_separates_same_round_links_and_later_retest(samples):
    _, manifest = samples
    calendar = manifest["calendar"]
    today, parallel, later = calendar["retests"]
    assert today["planId"] != parallel["planId"]
    assert today["occurrenceKey"] == parallel["occurrenceKey"] != later["occurrenceKey"]
    assert today["minutes"] == parallel["minutes"] == 20
    assert today["day"] == parallel["day"] < later["day"]
    slots = {s["courseId"]: s for s in calendar["slots"]}
    assert slots["digital"]["completed"] == 20
    assert slots["signal"]["manual"] and slots["english"]["locked"]
    assert sum(s["minutes"] for s in slots.values()) == 360
    assert slots["english"]["minutes"] - calendar["conflictBudget"] == 15
    assert calendar["demand"] - sum(calendar["dailyBudgets"]) == 480


def _check_sprint(calendar):
    units = calendar["units"]
    assert Counter(row["kpId"] for row in units) == Counter(f"k{n:02}" for n in range(1, 55)), "unit identity"
    assert [row["kpId"] for row in units if row["importance"] == 5] == [
        f"k{n:02}" for n in range(2, 32)
    ]
    assert [row["kpId"] for row in units if row["difficulty"] == 1] == ["k01"]
    assert [(row["kpId"], row["prerequisite"]) for row in units if row["prerequisite"]] == [("k32", "k01")]
    assert [row["kpId"] for row in units if row["assisted"]] == ["k02"]
    assert calendar["demand"] == 20 * len(units)
    first, partial, future, advance = calendar["batches"]
    assert first["batch"] == partial["batch"] != future["batch"], "retest identity"
    assert first["status"] == "started" and partial["status"] == "done"
    assert first["minute"] < partial["minute"] and future["offset"] == 3
    assert first["claimed"] and partial["claimed"] and future["claimed"] and not advance["claimed"]
    moved = calendar["moved"]
    assert moved == [150, 150, 60] and sum(moved) == sum(row["minutes"] for row in calendar["slots"])
    assert [m - (m - c) % 20 for m, c in zip(moved, [20, 120, 60])] == [140, 140, 60]


def test_sprint_goal_and_claimed_batch_inputs(samples):
    _check_sprint(samples[1]["calendar"])


@pytest.mark.parametrize("fault", ["unit identity", "retest identity"])
def test_sprint_detects_collisions(samples, fault):
    calendar = json.loads((samples[0] / "expected.json").read_text(encoding="utf-8"))["calendar"]
    if fault == "unit identity":
        calendar["units"][1]["kpId"] = "k01"
    else:
        calendar["batches"][2]["batch"] = calendar["batches"][0]["batch"]
    with pytest.raises(AssertionError, match=fault):
        _check_sprint(calendar)


def _check_semester(manifest):
    term = manifest["semester"]
    courses = term["courses"]
    assert term["planId"] == "shared" and set(courses) == {"digital", "english"}
    assert len({course["materialId"] for course in courses.values()}) == 2
    for course in courses.values():
        material = manifest["materials"][course["materialId"]]
        pages = [p["page"] for p in material["pages"]]
        assert [p for chapter in course["chapters"] for p in
                range(chapter["startPage"], chapter["endPage"] + 1)] == pages, "chapter coverage"
        assert set(course["points"].values()) <= set(pages)
    digital = courses["digital"]
    assert [digital["points"][kp] for kp in ("kmap", "timing", "next", "later")] == [1, 3, 5, 7]
    stable = [row["kpId"] for row in term["slots"] + term["cards"] + term["batches"]]
    assert len(set(stable)) == len(stable) and set(stable).isdisjoint({"kmap", "timing", "next", "later"})
    for row in term["slots"] + term["cards"] + term["batches"]:
        assert row["kpId"] in courses[row["courseId"]]["points"], "course scope"
    lessons = term["answers"]
    assert [q["kpId"] for q in lessons] == ["kmap", "timing"]
    assert [q["events"] for q in lessons] == [["submit", "selfGrade"], ["hint", "submit", "selfGrade"]], "help order"
    assert [q["stage"] for q in lessons] == ["independent", "assisted"]
    assert len({q["questionId"] for q in lessons}) == 2 and all(q["score"] == 1 for q in lessons)
    assert set(q["answer"] for q in lessons) <= set(manifest["forbiddenTokens"])
    cards = sorted(term["cards"], key=lambda c: (c["offset"], c["minute"]))
    assert [c["courseId"] for c in cards] == ["digital", "english"] and cards[-1]["offset"] < 0
    assert [s["mode"] for s in term["reminders"]] == ["classroom", "free", "classroom"]
    for state in term["reminders"]:
        visible = [c for c in cards if state["mode"] != "free" or c["courseId"] != "digital"]
        assert state["dueCards"] == len(visible) and state["firstDueCourseId"] == visible[0]["courseId"], "reminders"
    due, future, private = term["batches"]
    assert (due["offset"], future["offset"]) == (0, 3)
    assert due["claimed"] and future["claimed"] and not private["claimed"]
    assert len({b["batch"] for b in term["batches"]}) == 3, "round identity"
    done, manual, english = term["slots"]
    assert done["completed"] and not manual["completed"] and not english["completed"]
    assert [s["courseId"] for s in term["slots"]] == ["digital", "digital", "english"]
    assert manual["startMinute"] + manual["minutes"] <= english["startMinute"], "fixed overlap"
    assert (english["startMinute"], english["minutes"]) == (1080, 60)
    assert [(day["offset"], day["digital"], day["english"]) for day in term["days"]] == [
        (0, 240, 60), (1, 240, 60), (3, 20, 0)
    ], "shared days"
    assert all(day["totalMinutes"] == day["digital"] + day["english"] for day in term["days"])


def _check_term_cursors(manifest):
    term = manifest["semester"]
    digital = term["courses"]["digital"]
    source = manifest["materials"][digital["materialId"]]
    chapter_ids = [c["id"] for c in digital["chapters"]]
    assert len(chapter_ids) == len(set(chapter_ids)) == 4
    for name, cursor in term["cursors"].items():
        assert cursor["materialId"] == digital["materialId"]
        page, chapter = cursor["page"], cursor["chapterId"]
        assert (page is None) != (chapter is None), "ambiguous cursor"
        valid = (chapter in chapter_ids if page is None else 1 <= page <= len(source["pages"]))
        valid = valid and cursor["revision"] == source["revision"]
        assert valid == (name in {"chapter", "page"}), "stale cursor"
    cursors = term["cursors"]
    assert set(cursors) == {"chapter", "page", "missingChapter", "missingPage", "oldRevision"}
    assert cursors["chapter"]["chapterId"] == chapter_ids[1]
    assert cursors["page"]["page"] == digital["points"]["timing"]
    assert cursors["oldRevision"]["page"] == cursors["page"]["page"]
    assert cursors["missingPage"]["page"] == len(source["pages"]) + 1
    assert cursors["missingChapter"]["chapterId"] not in chapter_ids
    before, after = term["localTimes"]
    assert before == {"offset": 0, "minute": 1439}
    assert after == {"offset": 1, "minute": 1}, "completion day"
    assert {before["offset"], after["offset"]} <= {day["offset"] for day in term["days"] if day["digital"]}
    assert term["goal"]["examOffset"] > max(day["offset"] for day in term["days"])


def test_semester_scopes_answers_reminders_and_protected_slots(samples):
    root, manifest = samples
    _check_semester(manifest)
    for course in manifest["semester"]["courses"].values():
        material = manifest["materials"][course["materialId"]]
        assert course["materialId"] not in manifest["batch"]["keys"]
        pages = _check_deck(root / material["file"], material)
        for page in pages:
            token, = re.findall(r"KS_[A-Z0-9_]+", page["text"])
            assert token in manifest["forbiddenTokens"]


def test_semester_cursor_faults_and_local_midnight(samples):
    _check_term_cursors(samples[1])


@pytest.mark.parametrize("fault", [
    "course scope", "help order", "reminders", "round identity", "fixed overlap",
    "chapter coverage", "ambiguous cursor", "stale cursor", "completion day", "shared days",
])
def test_semester_detects_corruption(samples, fault):
    manifest = json.loads((samples[0] / "expected.json").read_text(encoding="utf-8"))
    term = manifest["semester"]
    if fault == "course scope":
        term["slots"][-1]["courseId"] = "digital"
    elif fault == "help order":
        term["answers"][1]["events"] = ["submit", "hint", "selfGrade"]
    elif fault == "reminders":
        term["reminders"][1]["firstDueCourseId"] = "digital"
    elif fault == "round identity":
        term["batches"][1]["batch"] = term["batches"][0]["batch"]
    elif fault == "fixed overlap":
        term["slots"][1]["startMinute"] = 1070
    elif fault == "chapter coverage":
        term["courses"]["digital"]["chapters"][0]["endPage"] += 1
    elif fault == "ambiguous cursor":
        term["cursors"]["chapter"]["page"] = 3
    elif fault == "stale cursor":
        term["cursors"]["missingPage"]["page"] = 1
    elif fault == "completion day":
        term["localTimes"][1]["offset"] = 0
    else:
        term["days"].pop(1)
    with pytest.raises(AssertionError, match=fault):
        _check_semester(manifest)
        _check_term_cursors(manifest)
