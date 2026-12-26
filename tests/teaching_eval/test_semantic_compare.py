import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]


class CompareSemanticRuns(unittest.TestCase):
    def setUp(self):
        with (ROOT / "eval/teaching/semantic_checks.jsonl").open(encoding="utf8") as f:
            self.gold = [
                dict(json.loads(line), row=i, model="mock", digest="fixed", suite="teaching")
                for i, line in enumerate(f, 1)
            ]
        for row in self.gold:
            row["prediction"] = row["expected"]
        self.candidate = [row.copy() for row in self.gold]

    def compare(self):
        with tempfile.TemporaryDirectory() as temp:
            files = [Path(temp) / name for name in ("base", "candidate")]
            for path, rows in zip(files, [self.gold, self.candidate]):
                path.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf8")
            return subprocess.run(
                [sys.executable, "-B", "scripts/teaching_eval/semantic_compare.py", *files],
                cwd=ROOT, capture_output=True, encoding="utf8", check=False,
            )

    def test_blocks_false_support_even_if_total_accuracy_improves(self):
        self.gold[0]["prediction"] = "insufficient"
        self.gold[5]["prediction"] = "insufficient"
        self.candidate[2]["prediction"] = "supported"
        result = self.compare()
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["baseline"]["correct"], 22)
        self.assertEqual(report["candidate"]["correct"], 23)
        self.assertEqual(report["candidate"]["false_support"], [3])
        self.assertEqual(report["candidate"]["pairs_correct"], 5)

    def test_missing_prediction_is_explicit_and_uses_the_whole_denominator(self):
        self.gold[0]["prediction"] = None
        self.candidate.reverse()
        result = self.compare()
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["baseline"]["invalid"], [1])
        self.assertEqual(report["baseline"]["total"], 24)
        self.assertEqual(report["candidate"]["pairs_correct"], 6)

    def test_rejects_misaligned_corpora_duplicates_and_model_changes(self):
        for field, value in [("claim", "unknown"), ("digest", "changed"),
                             ("suite", "transfer"), ("expected", "contradicted"),
                             ("chunk_ids", ["other"]), ("row", 2)]:
            with self.subTest(field=field):
                self.candidate[0] = dict(self.gold[0], **{field: value})
                result = self.compare()
                self.assertEqual(result.returncode, 2)
                self.assertIn("invalid run", result.stderr)
        self.candidate.pop(0)
        self.assertEqual(self.compare().returncode, 2)
