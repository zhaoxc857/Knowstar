"""Run from the repository root with python -m unittest discover -s tests/teaching_eval."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from scripts.teaching_eval.evaluate import evaluate, has_phrase, load_gold, normalize


EXPLAIN = {
    "id": "e", "course": "微积分", "task": "explain",
    "question": "可导和连续有什么关系？反过来呢？",
    "chunks": [
        {"id": "d", "page": 3, "text": "函数在一点可导则在该点连续。"},
        {"id": "a", "page": 4, "text": "绝对值函数在零点连续，但左右导数不同。"},
        {"id": "x", "page": 4, "text": "本节讨论积分。"},
    ],
    "concepts": [{"id": "rule", "any": ["可导则连续", "可导必连续"], "chunks": ["d"]}],
    "counterexamples": [{"id": "abs", "any": ["左右导数不同", "左导数不等于右导数"],
                         "chunks": ["a"]}],
    "forbidden": ["连续则可导"],
}
GRADE = {
    "id": "g", "course": "physics", "task": "grade", "question": "Find the net force.",
    "student_answer": "6", "rubric": "0.8 for value, 0.2 for units.",
    "answer_key": "6 N", "score": 0.8, "is_correct": True, "tolerance": 0.05,
}
ANSWER = "可导 必连续。[[cite:d|p.3]] 但绝对值函数在零点的左右导数不同 [cite:a]。"


def response(**kwargs):
    return dict({"case_id": "e", "model": "alpha", "run": 1, "text": ANSWER}, **kwargs)


def grade(**kwargs):
    return dict({"case_id": "g", "model": "alpha", "run": 1, "score": 0.8, "is_correct": True},
                **kwargs)


class TeachingEvalTests(unittest.TestCase):
    def test_math_typesetting_does_not_hide_a_claim_or_change_its_sign(self):
        self.assertEqual(normalize(r"**速度**为 $-2\,\mathrm{m/s}$"), normalize("速度为−2 m/s"))
        self.assertEqual(normalize(r"$2 \times 3 = 6$"), normalize("2×3=6"))
        self.assertNotEqual(normalize("1.5"), normalize("15"))
        self.assertNotEqual(normalize("$-2$"), normalize("$2$"))
        self.assertNotEqual(normalize("不成立"), normalize("成立"))

    def test_formula_boundaries_preserve_chinese_phrases_primes_and_punctuation(self):
        for phrase, wrong in [
            ("u'v", "u'v'"), ("u′v", "u′v′"), ("u’v", "u’v’"),
            ("u'v", r"$u^\prime v^{\prime}$"), ("uv′", "uv″"),
            ("6", "60"), ("6", "6.5"), ("6", "16"), ("6", "0.6"), ("6", "−6"),
            ("斜率是6", "斜率是60"), ("6", "6e2"), ("2 m/s", "12 m/s"),
            ("2 m/s", "2 m/s²"), ("2 m/s", r"$2\,\mathrm{m/s}^{2}$"), ("v", "v_0"),
        ]:
            with self.subTest(phrase=phrase, wrong=wrong):
                self.assertFalse(has_phrase(normalize(wrong), phrase))
        for phrase, right in [
            ("u'v", "得到 u′v + uv′。"), ("u′v", r"第一项是 $u^{\prime}v$，"),
            ("uv′", r"保留 $uv^\prime$。"), ("u'v", "u’v’是误解，正确项是u’v。"),
            ("6", "60，6.5，最终是6。"), ("6", "6."), ("斜率为6", "此处斜率为 6 而非 18"),
            ("2 m/s", r"结果为 $2\,\mathrm{m/s}$。"), ("位移除以", "用位移除以时间"),
        ]:
            with self.subTest(phrase=phrase, right=right):
                self.assertTrue(has_phrase(normalize(right), phrase))

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.gold = self.write("gold.jsonl", [EXPLAIN, GRADE])

    def write(self, name, rows):
        path = self.root / name
        path.write_text("".join(json.dumps(row, ensure_ascii=False) + "\n" for row in rows),
                        encoding="utf-8-sig")
        return path

    def report(self, rows, **options):
        return evaluate(self.gold, [self.write("answers.jsonl", rows)], **options)

    def summary(self, rows, **options):
        return self.report(rows, **options)["models"]["alpha"]["summary"]

    def test_perfect_answers_across_courses(self):
        report = self.report([response(), grade(score=0.85)])
        model = report["models"]["alpha"]
        summary = model["summary"]
        for metric in ("coverage", "explanation", "concept_recall", "counterexample_recall",
                       "citation_alignment", "citation_recall", "citation_precision", "grading"):
            self.assertEqual(summary[metric], 1, metric)
        self.assertAlmostEqual(summary["score_mae"], 0.05)
        self.assertIsNone(summary["repeat_agreement"])
        self.assertIsNone(model["courses"]["微积分"]["grading"])
        self.assertIsNone(model["courses"]["physics"]["explanation"])
        self.assertEqual(report["details"][0]["response"]["text"], ANSWER)
        self.assertEqual(report, self.report([grade(score=0.85), response()]))

    def test_missing_example_and_contradiction_are_visible_even_with_concept_hits(self):
        summary = self.summary([response(text="可导则连续 [[cite:d]]")])
        self.assertEqual(summary["concept_recall"], 1)
        self.assertEqual(summary["counterexample_recall"], 0)
        self.assertEqual(summary["explanation"], 0.5)
        self.assertEqual(summary["citation_alignment"], 0.5)
        bad = self.report([response(text=ANSWER + "连续则可导。")])["details"][0]
        self.assertEqual(bad["matched"], ["abs", "rule"])
        self.assertEqual(bad["forbidden_hits"], ["连续则可导"])
        self.assertEqual(bad["explanation"], 0)

    def test_misplaced_known_citations_wrong_pages_malformed_and_fake_ids(self):
        misplaced = response(text="可导则连续 [[cite:a|p.4]]。左右导数不同 [[cite:d|p.3]]")
        info = self.report([misplaced])["details"][0]
        self.assertEqual(info["unsupported_points"], ["abs", "rule"])
        self.assertEqual([ref["reason"] for ref in info["references"]], ["unsupported"] * 2)
        answer = "可导则连续。左右导数不同 [[cite:d]] [[cite:x|p.4]] [[cite:a|p.7]] [[cite:fake]] [[cite:a|p.4]"
        info = self.report([response(text=answer)])["details"][0]
        self.assertEqual([ref["reason"] for ref in info["references"]],
                         ["unsupported", "unsupported", "wrong_page", "unknown_chunk", "malformed"])
        self.assertEqual(self.summary([response(text="可导则连续。左右导数不同。")])["citation_alignment"], 0)

    def test_citation_issues_distinguish_page_errors_from_unmatched_claims(self):
        answer = "可导则连续 [[cite:a|p.4]] [[cite:d|p.5]] [[cite:d|p.7]] [[cite:fake]]"
        summary = self.summary([response(text=answer)])
        self.assertEqual(summary["bad_references"], 4)
        self.assertEqual(summary["citation_issues"],
                         {"wrong_page": 2, "unknown_chunk": 1, "unsupported": 1})
        self.assertEqual(self.summary([response(text=ANSWER)])["citation_issues"], {})

    def test_location_gate_is_independent_of_phrase_and_semantic_support(self):
        gate = ["citation_location_accuracy=1"]
        unrelated = response(text="可导则连续 [[cite:a|p.4]]")
        self.assertFalse(self.report([unrelated], minimum=gate)["gate_failures"])
        self.assertEqual(self.summary([unrelated])["citation_alignment"], 0)
        broken = response(text="[[cite:d]] [[cite:ghost]] [[cite:a|p.7]] [[cite:a]。可导则连续")
        self.assertEqual(self.summary([broken])["citation_location_accuracy"], 0.25)
        self.assertTrue(self.report([broken], minimum=gate)["gate_failures"])
        missing = self.report([response(text="可导则连续")], minimum=gate)
        self.assertIsNone(missing["gate_failures"][0]["actual"])

    def test_citation_review_preserves_raw_claims_and_matches_all_flags_in_order(self):
        claim = r"**左右导数不同**，例如 $x=1.5$。"
        answer = ("可导则连续 [[cite:d|p.3]]。" + claim +
                  "[[cite:x|p.4]] [[cite:a|p.7]] [cite:ghost] [[cite:a|p.4]。\n连续则可导 [[cite:d]]")
        rows = [response(), response(run=2, model="beta", text=answer), grade()]
        target = self.root / "new" / "review.jsonl"
        report = self.report(rows, citation_review=target)
        self.assertEqual(report, self.report(rows))
        entries = [json.loads(line) for line in target.read_text(encoding="utf-8").splitlines()]
        self.assertEqual(len(entries), report["models"]["beta"]["summary"]["bad_references"])
        self.assertEqual([entry["reason"] for entry in entries], [
            "unsupported", "wrong_page", "unknown_chunk", "malformed", "contradicted",
        ])
        for index, entry in enumerate(entries, 2):
            self.assertEqual(entry["gold_sha256"], report["gold_sha256"])
            self.assertEqual(entry["rules_version"], 2)
            self.assertEqual((entry["model"], entry["course"], entry["run"], entry["case_id"]),
                             ("beta", "微积分", 2, "e"))
            self.assertEqual(entry["question"], EXPLAIN["question"])
            self.assertEqual(entry["citation_index"], index)
            self.assertTrue(answer.startswith(entry["token"], entry["offset"]))
        for entry in entries[:4]:
            self.assertEqual(entry["claim"], claim)
            self.assertEqual(entry["candidate_chunks"], [EXPLAIN["chunks"][1]])
            self.assertEqual(entry["matched_points"], [
                {"id": "abs", "kind": "counterexamples", "phrases": ["左右导数不同"], "chunk_ids": ["a"]}
            ])
        self.assertEqual(entries[0]["cited_chunk"], EXPLAIN["chunks"][2])
        self.assertEqual(entries[1]["token"], "[[cite:a|p.7]]")
        self.assertEqual(entries[1]["cited_chunk"]["page"], 4)
        self.assertEqual(entries[2]["chunk_id"], "ghost")
        self.assertIsNone(entries[2]["cited_chunk"])
        self.assertEqual(entries[3]["cited_chunk"], EXPLAIN["chunks"][1])
        self.assertEqual(entries[4]["forbidden_hits"], ["连续则可导"])
        self.assertEqual(entries[4]["candidate_chunks"], [])
        self.report([response(), grade()], citation_review=target)
        self.assertEqual(target.read_bytes(), b"")

    def test_explanation_citation_forbidden_and_review_use_identical_boundaries(self):
        case = {**EXPLAIN, "concepts": [{"id": "term", "any": ["u′v"], "chunks": ["d"]}],
                "counterexamples": [], "forbidden": ["6", "2 m/s"]}
        self.gold = self.write("boundaries.jsonl", [case])
        target = self.root / "review.jsonl"
        report = self.report([response(text="u'v'、60、6.5、2 m/s² [[cite:d]]")],
                             citation_review=target)
        item = report["details"][0]
        self.assertEqual(item["explanation"], 0)
        self.assertEqual(item["forbidden_hits"], [])
        flagged = json.loads(target.read_text(encoding="utf-8"))
        self.assertEqual(flagged["reason"], "unsupported")
        self.assertEqual(flagged["matched_points"], [])
        self.assertEqual(flagged["candidate_chunks"], [])
        self.assertEqual(self.summary([response(text="u'v+uv' [[cite:d]]")])["citation_alignment"], 1)

    def test_duplicate_good_citations_cannot_hide_extra_fake_references(self):
        summary = self.summary([response(text=ANSWER + " [[cite:a]] [[cite:a]] [[cite:fake]]")])
        self.assertEqual(summary["bad_references"], 1)
        self.assertEqual(summary["citation_precision"], 4 / 5)
        self.assertEqual(summary["citation_recall"], 1)
        self.assertEqual(summary["citation_alignment"], 2 / 3)

    def test_grade_requires_both_judgment_and_score_and_checks_repeats(self):
        rows = [grade(is_correct=False), grade(run=2, score=0.6), grade(run=3)]
        summary = self.summary(rows)
        self.assertEqual(summary["decision_accuracy"], 2 / 3)
        self.assertEqual(summary["within_tolerance"], 2 / 3)
        self.assertEqual(summary["grading"], 1 / 3)
        self.assertAlmostEqual(summary["score_mae"], 0.2 / 3)
        self.assertEqual(summary["repeat_pairs"], 3)
        self.assertEqual(summary["repeat_verdict_agreement"], 1 / 3)
        self.assertEqual(summary["repeat_agreement"], 0)
        self.assertAlmostEqual(summary["repeat_score_mae"], 0.4 / 3)
        repeated = self.summary([grade(score=0.65), grade(run=2, score=0.65)])
        self.assertEqual(repeated["repeat_agreement"], 1)
        self.assertEqual(repeated["grading"], 0)

    def test_missing_runs_and_wholly_absent_model_stay_in_denominators(self):
        report = self.report([response(), grade(), grade(run=3, score=0.8)], models=["beta"])
        alpha = report["models"]["alpha"]
        self.assertEqual(alpha["summary"]["coverage"], 0.5)
        self.assertEqual(alpha["summary"]["missing"], 3)
        self.assertEqual(alpha["summary"]["repeat_agreement"], 1 / 3)
        self.assertEqual(alpha["summary"]["repeat_score_mae"], 2 / 3)
        self.assertEqual(alpha["summary"]["citation_alignment"], 1 / 3)
        self.assertEqual(alpha["runs"]["2"]["coverage"], 0)
        beta = report["models"]["beta"]["summary"]
        self.assertEqual((beta["missing"], beta["coverage"], beta["score_mae"]), (6, 0, 1))
        self.assertEqual(len(report["details"]), 12)
        self.assertEqual(self.summary([], models=["alpha"], runs=2)["missing"], 4)

    def test_malformed_model_payloads_and_provider_errors_are_failed_samples(self):
        rows = [response(text="  "), response(run=2, error="provider error"), grade(score=True),
                grade(run=2, score=1.5), grade(run=3, is_correct="yes"), grade(run=4, isCorrect=True)]
        summary = self.summary(rows)
        self.assertEqual((summary["invalid"], summary["errors"], summary["missing"]), (5, 1, 2))
        self.assertEqual(summary["coverage"], 0)
        self.assertEqual(summary["grading"], 0)
        self.assertEqual(summary["score_mae"], 1)
        self.assertEqual(summary["citation_alignment"], 0)
        camel = grade()
        camel["isCorrect"] = camel.pop("is_correct")
        self.assertEqual(self.summary([camel])["grading"], 1)

    def test_review_files_are_independent_and_must_match_a_valid_explanation(self):
        rows = [response(review={"score": 1}), response(run=2)]
        self.assertIsNone(self.summary(rows)["human_explanation"])
        review = self.write("review.jsonl", [response(score=0.25, note="Invalid implication")])
        summary = self.summary(rows, reviews=[review])
        self.assertEqual(summary["human_explanation"], 0.25)
        self.assertEqual(summary["review_coverage"], 0.5)
        self.assertEqual(summary["explanation"], 1)
        with self.assertRaisesRegex(ValueError, "without matching"):
            self.report([grade()], reviews=[review])
        with self.assertRaisesRegex(ValueError, "valid answer"):
            self.report([response(error="failed")], reviews=[review])
        with self.assertRaisesRegex(ValueError, "separately"):
            evaluate(self.gold, [review], reviews=[review])

    def test_grade_and_gate_boundaries_use_the_same_rounding(self):
        rows = [grade(score=0.7), response(text="[[cite:d|p.3]]")]
        report = self.report(rows, maximum=["score_mae=0.1"])
        self.assertEqual(report["gate_failures"], [])
        self.assertEqual(report["details"][0]["status"], "invalid")
        self.assertEqual(report["models"]["alpha"]["summary"]["citation_precision"], 0)

    def test_curated_explanation_keys_match_their_local_textbook_paragraphs(self):
        # Validate the benchmark itself. These are human-written keys, not provider predictions.
        source = Path("eval/teaching")
        cases = load_gold(source / "gold.jsonl")
        questions = {case["id"] for case in cases if case["task"] == "explain"}
        refs = (source / "reference_answers.jsonl").read_text(encoding="utf-8-sig")
        keys = [json.loads(line) for line in refs.splitlines() if line.strip()]
        self.assertTrue(questions)
        self.assertEqual({key["id"] for key in keys}, questions)
        rows = [response(case_id=key["id"], text=key["answer"], model="human-reference")
                for key in keys]
        report = evaluate(source / "gold.jsonl", [self.write("references.jsonl", rows)])
        summary = report["models"]["human-reference"]["summary"]
        self.assertEqual(summary["explanation"], 1)
        self.assertEqual(summary["citation_alignment"], 1)
        self.assertEqual(summary["counterexample_recall"], 1)

    def test_bad_gold_and_corrupt_metadata_fail_with_input_locations(self):
        for gold in [
            [GRADE, GRADE], [{**GRADE, "score": False}], [{**GRADE, "tolerance": -1}],
            [{**EXPLAIN, "concepts": []}], [{**EXPLAIN, "chunks": EXPLAIN["chunks"][:1]}],
            [{**EXPLAIN, "counterexamples": EXPLAIN["concepts"]}],
        ]:
            with self.subTest(gold=gold), self.assertRaisesRegex(ValueError, r"bad.jsonl:\d+"):
                load_gold(self.write("bad.jsonl", gold))
        for rows in [[response(), response()], [grade(case_id="other")], [response(run=0)],
                     [grade(model="")], [grade(run=True)], [grade(score=float("nan"))]]:
            with self.subTest(rows=rows), self.assertRaisesRegex(ValueError, r"answers.jsonl:\d+"):
                self.report(rows)
        for value in ['{"case_id": "g", "case_id":"g"}', '{"score":1e999}', "[1]", "{"]:
            path = self.root / "invalid.jsonl"
            path.write_text(value, encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "invalid.jsonl:1"):
                evaluate(self.gold, [path])
        with self.assertRaisesRegex(ValueError, "empty output"):
            self.report([])
        with self.assertRaisesRegex(ValueError, "--runs"):
            self.report([response(run=2)], runs=1)

    def test_cli_reports_failures_per_model_and_rejects_unsafe_inputs(self):
        first = self.write("alpha.jsonl", [response(), grade()])
        other = self.write("beta.jsonl", [response(model="beta"), grade(model="beta", score=0.6)])
        target = self.root / "out" / "report.json"
        cmd = [sys.executable, "-B", "scripts/teaching_eval/evaluate.py", "--gold", self.gold,
               "--outputs", first]

        def cli(*args):
            return subprocess.run(cmd + list(args), capture_output=True, text=True,
                                  encoding="utf-8", errors="replace", check=False)

        result = cli("--json", target, "--min", "grading=1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("heuristics", result.stdout)
        result = cli("--outputs", other, "--json", target, "--min", "grading=0.5",
                     "--max", "score_mae=0.1")
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads(target.read_text(encoding="utf-8"))
        self.assertEqual([f["model"] for f in report["gate_failures"]], ["beta", "beta"])
        self.assertIn("FAIL beta", result.stdout)
        self.assertEqual(cli("--min", "repeat_agreement=0").returncode, 1)
        self.assertEqual(cli("--min", "wrong=0.5").returncode, 2)
        self.assertEqual(cli("--json", first).returncode, 2)
        self.assertEqual(cli("--outputs", first).returncode, 2)

    def test_cli_review_exports_on_gate_failure_and_protects_every_input_and_output(self):
        source = self.write("input.jsonl", [response(text="左右导数不同 [[cite:d]]")])
        human = self.write("human.jsonl", [response(score=0.5)])
        report = self.root / "result.json"
        target = self.root / "out" / "flags.jsonl"
        cmd = [sys.executable, "-B", "scripts/teaching_eval/evaluate.py", "--gold", self.gold,
               "--outputs", source, "--reviews", human, "--min", "citation_alignment=1"]

        def cli(json_path, review_path):
            return subprocess.run(cmd + ["--json", json_path, "--citation-review", review_path],
                                  capture_output=True, check=False)

        self.assertEqual(cli(report, target).returncode, 1)
        self.assertEqual(json.loads(target.read_text(encoding="utf-8"))["reason"], "unsupported")
        originals = {p: p.read_bytes() for p in (self.gold, source, human, report, target)}
        for path in (self.gold, source, human, report):
            self.assertEqual(cli(report, path).returncode, 2)
        self.assertEqual(cli(source, target).returncode, 2)
        self.assertEqual(cli(target, target).returncode, 2)
        self.assertEqual({p: p.read_bytes() for p in originals}, originals)

    def test_citation_review_cannot_overwrite_a_hard_link_to_an_input(self):
        alias = self.root / "hardlink.jsonl"
        try:
            alias.hardlink_to(self.gold)
        except OSError as exc:
            self.skipTest(f"hard links unavailable: {exc}")
        original = self.gold.read_bytes()
        with self.assertRaisesRegex(ValueError, "overwrite"):
            self.report([response()], citation_review=alias)
        self.assertEqual(self.gold.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
