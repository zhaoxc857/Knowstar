"""Compare two complete semantic_eval runs of one model and one test suite."""

import argparse
import json
import sys
from collections import defaultdict
from pathlib import Path


FIXTURES = Path(__file__).resolve().parents[2] / "eval/teaching"
SUITES = {"teaching": "semantic_checks.jsonl", "transfer": "transfer_checks.jsonl"}
LABELS = ("supported", "insufficient", "contradicted")


def read_rows(path):
    return [json.loads(line) for line in path.read_text(encoding="utf8").splitlines()
            if line.strip()]


def score(rows, path, identity, gold):
    runs = {}
    for row in rows:
        line = row["row"]
        if type(line) is not int or not 1 <= line <= len(gold) or line in runs:
            raise ValueError(f"{path.name}: duplicate or unknown row {line}")
        if run_key(row) != identity:
            raise ValueError(f"{path.name}: model, digest or suite changed at row {line}")
        sample = gold[line - 1]
        if any(row[key] != sample[key] for key in ("case_id", "claim", "chunk_ids", "expected")):
            raise ValueError(f"{path.name}: row {line} differs from fixture")
        if row["prediction"] not in (*LABELS, None):
            raise ValueError(f"{path.name}: invalid prediction at row {line}")
        runs[line] = row["prediction"]
    if len(runs) != len(gold):
        raise ValueError(f"{path.name}: missing rows, expected {len(gold)}")

    pairs = defaultdict(list)
    hits = {k: 0 for k in LABELS}
    wrong, invalid, false_support = [], [], []
    for i, sample in enumerate(gold, 1):
        expected = sample["expected"]
        prediction = runs[i]
        pairs[(sample["case_id"], sample["claim"])].append(i)
        if prediction == expected:
            hits[expected] += 1
        else:
            wrong.append(i)
            if prediction is None:
                invalid.append(i)
            elif prediction == "supported":
                false_support.append(i)
    controls = [ids for ids in pairs.values() if len(ids) == 2 and
                {gold[i - 1]["expected"] for i in ids} == {"supported", "insufficient"}]
    return dict(total=len(gold), correct=sum(hits.values()), hits=hits, wrong=wrong,
                invalid=invalid, false_support=false_support, pairs=len(controls),
                pairs_correct=sum(not any(i in wrong for i in ids) for ids in controls))


def run_key(row):
    # Early versions of semantic_eval shipped only the teaching fixture.
    return row.get("suite", "teaching"), row["model"], row["digest"]


def compare(baseline, candidate):
    first = read_rows(baseline)
    if not first:
        raise ValueError("empty baseline")
    identity = run_key(first[0])
    suite, model, digest = identity
    if suite not in SUITES or any(not isinstance(v, str) or not v.strip() for v in identity):
        raise ValueError("missing model identity or unknown suite")
    gold = read_rows(FIXTURES / SUITES[suite])
    old = score(first, baseline, identity, gold)
    new = score(read_rows(candidate), candidate, identity, gold)
    passed = (new["correct"] >= old["correct"] and
              new["pairs_correct"] >= old["pairs_correct"] and
              len(new["invalid"]) <= len(old["invalid"]) and
              len(new["false_support"]) <= len(old["false_support"]))
    return dict(suite=suite, model=model, digest=digest, baseline=old, candidate=new,
                improved=sorted(set(old["wrong"]) - set(new["wrong"])),
                regressed=sorted(set(new["wrong"]) - set(old["wrong"])), passed=passed)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    try:
        result = compare(args.baseline, args.candidate)
    except (OSError, KeyError, ValueError, TypeError, AttributeError) as exc:
        parser.error(f"invalid run: {exc}")
    print(json.dumps(result, indent=2))
    sys.exit(0 if result["passed"] else 1)
