"""Offline evaluation of KnowStar explanations, citations and grades (Python 3.10+)."""

import argparse
import hashlib
import json
import math
import re
import sys
import unicodedata
from collections import Counter, defaultdict
from itertools import combinations
from pathlib import Path

ROUNDING = 1e-12
RULES_VERSION = 2


def require(condition, message):
    if not condition:
        raise ValueError(message)


def text(value):
    return isinstance(value, str) and bool(value.strip())


def number(value):
    return type(value) in (int, float) and 0 <= value <= 1


def identifier(row, field):
    value = row.get(field)
    require(text(value) and value == value.strip() and value.isprintable(),
            f"{field} must be a nonempty single-line identifier")
    return value


def unique_keys(pairs):
    result = {}
    for name, value in pairs:
        require(name not in result, f"duplicate JSON key {name!r}")
        result[name] = value
    return result


def finite_float(raw):
    value = float(raw)
    require(math.isfinite(value), "non-finite JSON number")
    return value


def records(paths, validate):
    for path in paths:
        with Path(path).open(encoding="utf-8-sig") as source:
            for line_num, line in enumerate(source, 1):
                if not line.strip():
                    continue
                try:
                    row = json.loads(line, object_pairs_hook=unique_keys,
                                     parse_float=finite_float, parse_constant=finite_float)
                    require(isinstance(row, dict), "expected one JSON object per line")
                    yield validate(row)
                except ValueError as exc:
                    raise ValueError(f"{path}:{line_num}: {exc}") from exc


def strings(values, field, *, allow_empty=False):
    require(isinstance(values, list) and (values or allow_empty) and all(map(text, values)),
            f"{field} must be a list of nonempty strings")
    require(len(set(values)) == len(values), f"duplicate value in {field}")
    return values


def validate_case(case):
    identifier(case, "course")
    require(case.get("task") in ("grade", "explain"), "task must be grade or explain")
    require(text(case.get("question")), "missing question")
    chunks = case.get("chunks", [])
    require(isinstance(chunks, list), "chunks must be a list")
    chunk_ids = set()
    for chunk in chunks:
        require(isinstance(chunk, dict), "chunk must be an object")
        cid = identifier(chunk, "id")
        require(re.fullmatch(r"[^\s|\[\]]+", cid) and cid not in chunk_ids,
                f"invalid or duplicate chunk id {cid!r}")
        chunk_ids.add(cid)
        require(type(chunk.get("page")) is int and chunk["page"] >= 1,
                f"chunk {cid!r} needs a positive page number")
        require(text(chunk.get("text")), f"empty text for chunk {cid!r}")
    if case["task"] == "grade":
        for field in ("student_answer", "answer_key", "rubric"):
            require(text(case.get(field)), f"missing {field}")
        require(number(case.get("score")) and number(case.get("tolerance", 0)),
                "score and tolerance must be numbers in [0, 1]")
        require(isinstance(case.get("is_correct"), bool), "is_correct must be boolean")
        return
    require(chunk_ids, "an explanation needs source chunks")
    require(case.get("concepts"), "at least one concept is required")
    point_ids = set()
    for kind in ("concepts", "counterexamples"):
        require(isinstance(case.get(kind, []), list), f"{kind} must be a list")
        for point in case.get(kind, []):
            require(isinstance(point, dict), f"{kind} entries must be objects")
            pid = identifier(point, "id")
            require(pid not in point_ids, f"duplicate point id {pid!r}")
            point_ids.add(pid)
            strings(point.get("any"), f"{pid}.any")
            links = strings(point.get("chunks"), f"{pid}.chunks")
            require(chunk_ids.issuperset(links), f"unknown supporting chunk for {pid}")
    strings(case.get("forbidden", []), "forbidden", allow_empty=True)


def load_gold(path: str | Path) -> list[dict]:
    """Read validated JSONL gold cases in file order, preserving extra metadata."""
    seen = set()

    def validate(case):
        cid = identifier(case, "id")
        require(cid not in seen, f"duplicate gold case {cid!r}")
        seen.add(cid)
        validate_case(case)
        return case

    cases = list(records([path], validate))
    require(cases, "empty gold dataset")
    return cases


def load_outputs(paths, cases, *, reviews=False):
    rows = {}

    def validate(row):
        model = identifier(row, "model")
        cid = identifier(row, "case_id")
        run = row.get("run", 1)
        require(type(run) is int and run >= 1, "run must be a positive integer")
        key = model, run, cid
        require(cid in cases, f"unknown case {cid!r}")
        require(key not in rows, f"duplicate response {key!r}")
        if reviews:
            require(cases[cid]["task"] == "explain", "only explanations accept human reviews")
            require(number(row.get("score")), "human score must be a number in [0, 1]")
        return key, row

    for key, row in records(paths, validate):
        rows[key] = row
    return rows


def normalize(value):
    # Normalize presentation, not meaning. Preserve grouping, signs, negations
    # and decimal points. Do not evaluate algebra or try to infer equivalence.
    value = unicodedata.normalize("NFKC", value)
    value = value.replace("$", "").replace("**", "").replace("−", "-")
    value = re.sub(r"[′’ʼʹ]|\^\s*\{\s*\\prime\s*\}|\^?\\prime\b", "'", value)
    value = re.sub(r"\\(?:times|cdot)\b", "×", value)
    value = re.sub(r"\\(?:text|mathrm)\{([^{}]+)\}", r"\1", value)
    value = re.sub(r"\\[,!;: ]", "", value)
    return "".join(value.casefold().split())


# Word boundaries would lose adjacent Chinese text. Only reject an occurrence
# when it cuts a number or leaves a derivative, power or subscript unfinished.
NUMBER_TAIL = re.compile(r"\.\d|e[+-]?\d")
FORMULA_TAIL = re.compile(r"[\d'^_]|\\prime")


def has_phrase(normalized, phrase):
    needle = normalize(phrase)
    if not needle:
        return False
    last = needle[-1]
    formula = last.isascii() and (last.isalnum() or last in "')}]")
    start = normalized.find(needle)
    while start != -1:
        end = start + len(needle)
        before = normalized[start - 1] if start else ""
        # NFKC maps e.g. m/s² to m/s2 before this check.
        if not (
            (needle[0].isdigit() and (before.isdigit() or before in ("-", ".", "^", "_")))
            or (last.isdigit() and NUMBER_TAIL.match(normalized, end))
            or (formula and FORMULA_TAIL.match(normalized, end))
        ):
            return True
        start = normalized.find(needle, start + 1)
    return False


def matching(points, normalized):
    return {point["id"] for point in points
            if any(has_phrase(normalized, phrase) for phrase in point["any"])}


# Scan malformed tokens too. A bad extra marker must not disappear from the denominator.
MARKER = re.compile(r"\[{1,2}cite:[^\[\]\r\n]*\]{0,2}", re.IGNORECASE)
REFERENCE = re.compile(r"(\[{1,2})cite:([^\s|\[\]]+)(?:\|p\.(\d+))?(\]{1,2})")
BOUNDARY = re.compile(r"[。！？；;!?\n]|(?<!\d)\.|\.(?!\d)")


def citation_claims(answer):
    """Keep the literal clause alongside the exact normalized string used for scoring."""
    previous = 0
    raw_claim = claim = ""
    for marker in MARKER.finditer(answer):
        # Consecutive citations refer to the same claim. A later sentence cannot
        # justify an earlier marker, even when its chunk exists in this lesson.
        raw_gap = answer[previous:marker.start()]
        gap = raw_gap.rstrip(" \t\r\n。！？；;!?.，,")
        if gap:
            clause = BOUNDARY.split(gap)[-1]
            raw_claim = raw_gap[len(gap) - len(clause):].strip()
            claim = normalize(clause)
        previous = marker.end()
        yield marker, raw_claim, claim


def check_citations(answer, case, points, forbidden):
    pages = {chunk["id"]: chunk["page"] for chunk in case["chunks"]}
    supports = {point["id"]: point["chunks"] for point in points}
    covered = set()
    references = []
    for marker, _, claim in citation_claims(answer):
        token = marker.group()
        parsed = REFERENCE.fullmatch(token)
        entry = {"token": token, "points": []}
        references.append(entry)
        if not parsed or len(parsed[1]) != len(parsed[4]):
            entry["reason"] = "malformed"
            continue
        cid, page = parsed[2], parsed[3]
        if cid not in pages:
            entry["reason"] = "unknown_chunk"
        elif page and page != str(pages[cid]):
            entry["reason"] = "wrong_page"
        elif any(has_phrase(claim, phrase) for phrase in forbidden):
            entry["reason"] = "contradicted"
        else:
            aligned = {pid for pid in matching(points, claim) if cid in supports[pid]}
            if aligned:
                entry["points"] = sorted(aligned)
                covered.update(aligned)
            else:
                entry["reason"] = "unsupported"
    return references, covered


def citation_review_rows(report, cases):
    """Expose evidence for existing flags only, in model/run/case/marker order."""
    for detail in report["details"]:
        refs = detail.get("references", [])
        if not any("reason" in ref for ref in refs):
            continue
        case = cases[detail["case_id"]]
        chunks = {c["id"]: {k: c[k] for k in ("id", "page", "text")} for c in case["chunks"]}
        claims = citation_claims(detail["response"]["text"])
        for index, (ref, context) in enumerate(zip(refs, claims, strict=True), 1):
            if "reason" not in ref:
                continue
            marker, raw_claim, claim = context
            # A malformed page label or bracket can still have a literal, identifiable ID.
            literal_id = re.match(r"\[{1,2}cite:([^\s|\[\]]+)(?=\||\]|$)", ref["token"], re.I)
            cid = literal_id[1] if literal_id else None
            hits, candidates = [], set()
            for kind in ("concepts", "counterexamples"):
                for point in case.get(kind, []):
                    phrases = [phrase for phrase in point["any"] if has_phrase(claim, phrase)]
                    if phrases:
                        hits.append({"id": point["id"], "kind": kind, "phrases": phrases,
                                     "chunk_ids": point["chunks"]})
                        candidates.update(point["chunks"])
            yield {
                "rules_version": report["rules_version"], "gold_sha256": report["gold_sha256"],
                "model": detail["model"],
                "course": case["course"], "case_id": case["id"], "run": detail["run"],
                "question": case["question"], "citation_index": index, "offset": marker.start(),
                "claim": raw_claim, "token": ref["token"], "reason": ref["reason"],
                "chunk_id": cid, "cited_chunk": chunks.get(cid), "matched_points": hits,
                "candidate_chunks": [chunk for key, chunk in chunks.items() if key in candidates],
                "forbidden_hits": [s for s in detail["forbidden_hits"] if has_phrase(claim, s)],
            }


def explain(case, row):
    points = case["concepts"] + case.get("counterexamples", [])
    answer = row.get("text")
    if not text(answer):
        return {"invalid": "empty or missing text"}
    clean = normalize(MARKER.sub(" ", answer))
    if not clean:
        return {"invalid": "no explanation outside citation markers"}
    hit = matching(points, clean)
    forbidden = [phrase for phrase in case.get("forbidden", []) if has_phrase(clean, phrase)]
    refs, covered = check_citations(answer, case, points, forbidden)
    required = {point["id"] for point in points}
    return {
        "matched": sorted(hit),
        "missed": sorted(required - hit),
        "forbidden_hits": forbidden,
        "references": refs,
        "unsupported_points": sorted(required - covered),
        "explanation": 0.0 if forbidden else len(hit) / len(points),
    }


def grade(case, row):
    score = row.get("score")
    correct = row.get("is_correct", row.get("isCorrect"))
    if not number(score) or not isinstance(correct, bool):
        return {"invalid": "expected score in [0, 1] and a boolean is_correct"}
    if "isCorrect" in row and "is_correct" in row:
        return {"invalid": "duplicate verdict fields"}
    error = abs(score - case["score"])
    within = error <= case.get("tolerance", 0) + ROUNDING
    decision = correct == case["is_correct"]
    return {
        "score": score, "is_correct": correct, "absolute_error": error,
        "within_tolerance": within, "decision_match": decision, "grading": within and decision,
    }


def evaluate_one(case, model, run, row, review):
    detail = {"model": model, "run": run, "case_id": case["id"], "course": case["course"],
              "task": case["task"], "response": row}
    if row is None:
        detail["status"] = "missing"
    elif row.get("error"):
        detail["status"] = "error"
    else:
        metrics = grade(case, row) if case["task"] == "grade" else explain(case, row)
        detail["status"] = "invalid" if "invalid" in metrics else "ok"
        detail.update(metrics)
    if case["task"] == "grade":
        detail.update(expected_score=case["score"], expected_correct=case["is_correct"],
                      tolerance=case.get("tolerance", 0))
    else:
        if review is not None:
            require(detail["status"] == "ok", f"review lacks a valid answer for {model}/{run}/{case['id']}")
            detail["review"] = review
        for kind in ("concepts", "counterexamples"):
            detail[kind] = [point["id"] for point in case.get(kind, [])]
    return detail


def rate(numerator, denominator):
    return numerator / denominator if denominator else None


def repeat_scores(grades):
    groups = defaultdict(list)
    for item in grades:
        groups[item["case_id"]].append(item)
    pairs = observed = agree = verdicts = 0
    error_sum = 0.0
    for group in groups.values():
        pairs += math.comb(len(group), 2)
        for left, right in combinations((g for g in group if g["status"] == "ok"), 2):
            observed += 1
            error = abs(left["score"] - right["score"])
            decision = left["is_correct"] == right["is_correct"]
            error_sum += error
            verdicts += decision
            agree += decision and error <= left["tolerance"] + ROUNDING
    return {
        "repeat_pairs": pairs, "observed_pairs": observed,
        "repeat_agreement": rate(agree, pairs),
        "repeat_verdict_agreement": rate(verdicts, pairs),
        "repeat_score_mae": rate(error_sum + (pairs - observed), pairs),
    }


def summarize(items):
    counts = Counter(item["status"] for item in items)
    grades = [d for d in items if d["task"] == "grade"]
    explanations = [d for d in items if d["task"] == "explain"]
    reviews = [d["review"]["score"] for d in explanations if "review" in d]
    refs = [ref for d in explanations for ref in d.get("references", [])]
    issues = Counter(ref["reason"] for ref in refs if "reason" in ref)
    unsupported = sum(issues.values())
    location_errors = sum(issues[k] for k in ("wrong_page", "unknown_chunk", "malformed"))
    covered = sum(len(d["concepts"]) + len(d["counterexamples"]) - len(d["unsupported_points"])
                  for d in explanations if d["status"] == "ok")
    totals = {}
    recalls = {}
    for key in ("concepts", "counterexamples"):
        totals[key] = sum(len(d[key]) for d in explanations)
        hits = sum(len(set(d[key]).intersection(d.get("matched", []))) for d in explanations)
        recalls[key] = rate(hits, totals[key])
    points = sum(totals.values())
    return {
        "expected": len(items), "valid": counts["ok"], "missing": counts["missing"],
        "errors": counts["error"], "invalid": counts["invalid"],
        "coverage": rate(counts["ok"], len(items)),
        "explanation_count": len(explanations), "grade_count": len(grades),
        "explanation": rate(sum(d.get("explanation", 0) for d in explanations), len(explanations)),
        "concept_recall": recalls["concepts"], "counterexample_recall": recalls["counterexamples"],
        "contradictions": sum(bool(d.get("forbidden_hits")) for d in explanations),
        "review_coverage": rate(len(reviews), len(explanations)),
        "human_explanation": rate(sum(reviews), len(reviews)),
        "required_points": points, "supported_points": covered,
        "references": len(refs), "bad_references": unsupported,
        "citation_issues": dict(sorted(issues.items())),
        "citation_location_accuracy": rate(len(refs) - location_errors, len(refs)),
        "citation_precision": rate(len(refs) - unsupported, max(len(refs), 1)) if points else None,
        "citation_recall": rate(covered, points),
        "citation_alignment": rate(covered, points + unsupported),
        "decision_accuracy": rate(sum(d.get("decision_match", False) for d in grades), len(grades)),
        "within_tolerance": rate(sum(d.get("within_tolerance", False) for d in grades), len(grades)),
        "grading": rate(sum(d.get("grading", False) for d in grades), len(grades)),
        "score_mae": rate(sum(d.get("absolute_error", 1.0) for d in grades), len(grades)),
        **repeat_scores(grades),
    }


MIN_METRICS = {
    "coverage", "explanation", "concept_recall", "counterexample_recall",
    "citation_precision", "citation_recall", "citation_alignment", "citation_location_accuracy",
    "review_coverage",
    "human_explanation", "grading", "within_tolerance", "decision_accuracy",
    "repeat_agreement", "repeat_verdict_agreement",
}
MAX_METRICS = {"score_mae", "repeat_score_mae"}


def thresholds(entries, valid):
    result = {}
    for entry in entries:
        key, _, value = entry.partition("=")
        require(key in valid, f"unknown metric {key!r}, choose from {', '.join(sorted(valid))}")
        require(key not in result, f"duplicate threshold {key!r}")
        require(number(float(value)), f"threshold {entry!r} must be in [0, 1]")
        result[key] = float(value)
    return result


def check_destination(target, protected):
    # resolve() covers relative aliases and symlinks, samefile() also covers hard links.
    resolved = target.resolve()
    for source in protected:
        path = Path(source).resolve()
        require(resolved != path and not (resolved.exists() and path.exists() and resolved.samefile(path)),
                f"report path {target} must not overwrite an input or another output: {source}")


def evaluate(gold, outputs, *, models=(), runs=None, reviews=(), minimum=(), maximum=(),
             citation_review=None):
    """Evaluate all expected model/run/case combinations and retain their responses."""
    outputs, reviews = tuple(outputs), tuple(reviews)
    if citation_review is not None:
        citation_review = Path(citation_review)
        check_destination(citation_review, [gold, *outputs, *reviews])
    cases = {case["id"]: case for case in load_gold(gold)}
    predictions = {Path(path).resolve() for path in outputs}
    require(all(Path(path).resolve() not in predictions for path in reviews),
            "supply human reviews separately from model outputs")
    rows = load_outputs(outputs, cases)
    manual = load_outputs(reviews, cases, reviews=True)
    require(manual.keys() <= rows.keys(), "review without matching model/run/case output")
    names = sorted(set(models) | {key[0] for key in rows})
    require(names, "provide --model for an empty output file")
    for name in names:
        identifier({"model": name}, "model")
    observed = max((key[1] for key in rows), default=1)
    if runs is None:
        runs = observed
    require(type(runs) is int and runs >= observed, "--runs must cover every observed run")
    limits = {**thresholds(minimum, MIN_METRICS), **thresholds(maximum, MAX_METRICS)}
    fingerprint = json.dumps(cases, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    report = {
        "schema_version": 1, "rules_version": RULES_VERSION,
        "gold_sha256": hashlib.sha256(fingerprint.encode()).hexdigest(),
        "cases": len(cases), "runs": runs, "thresholds": limits, "gate_failures": [],
        "explanation_method": "heuristic_phrase_matching",
        "citation_method": "heuristic_local_claim_and_gold_chunk",
        "models": {}, "details": [],
    }
    for name in names:
        items = []
        by_course, by_run = defaultdict(list), defaultdict(list)
        for run in range(1, runs + 1):
            for cid, case in cases.items():
                key = name, run, cid
                item = evaluate_one(case, name, run, rows.get(key), manual.get(key))
                items.append(item)
                by_course[case["course"]].append(item)
                by_run[str(run)].append(item)
        summary = summarize(items)
        report["details"].extend(items)
        report["models"][name] = {
            "summary": summary,
            "courses": {course: summarize(group) for course, group in by_course.items()},
            "runs": {run: summarize(group) for run, group in by_run.items()},
        }
        for metric, limit in limits.items():
            actual = summary[metric]
            higher = metric in MIN_METRICS
            if actual is None or (actual < limit - ROUNDING if higher else actual > limit + ROUNDING):
                report["gate_failures"].append({
                    "model": name, "metric": metric, "actual": actual,
                    "operator": ">=" if higher else "<=", "limit": limit,
                })
    if citation_review is not None:
        citation_review.parent.mkdir(parents=True, exist_ok=True)
        with citation_review.open("w", encoding="utf-8", newline="\n") as stream:
            for record in citation_review_rows(report, cases):
                stream.write(json.dumps(record, ensure_ascii=False, allow_nan=False) + "\n")
    return report


def human_report(report):
    def fmt(value):
        return "n/a" if value is None else f"{value:.1%}"

    def line(label, summary):
        scores = ("explanation", "concept_recall", "counterexample_recall", "citation_alignment",
                  "grading", "decision_accuracy", "score_mae", "repeat_agreement")
        return (f"{label} | {summary['valid']}/{summary['expected']} | "
                + " | ".join(fmt(summary[key]) for key in scores))

    lines = [
        f"Teaching evaluation | {report['cases']} cases x {report['runs']} runs | "
        f"gold {report['gold_sha256'][:12]} | rules v{report['rules_version']}",
        "Explanation and citation support are phrase-based heuristics. Review meaning manually.",
        "Model / course | valid | explain | concepts | counterexamples | citations | "
        "grade | verdict | score MAE | repeat",
    ]
    for model, data in report["models"].items():
        summary = data["summary"]
        lines.append(line(model, summary))
        lines.extend(line("  " + k, v) for k, v in data["courses"].items())
        lines.append(
            f"  missing={summary['missing']} errors={summary['errors']} invalid={summary['invalid']} "
            f"contradictions={summary['contradictions']} bad_refs={summary['bad_references']} "
            f"locations={fmt(summary['citation_location_accuracy'])} "
            f"reviewed={fmt(summary['review_coverage'])} human={fmt(summary['human_explanation'])}"
        )
        if summary["citation_issues"]:
            lines.append("  citation issues | " + " ".join(
                f"{reason}={count}" for reason, count in summary["citation_issues"].items()))
    for failure in report["gate_failures"]:
        lines.append("FAIL {model}: {metric}={actual} (expected {operator}{limit})".format(**failure))
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gold", required=True, type=Path)
    parser.add_argument("--outputs", required=True, type=Path, action="append", help="JSONL, repeatable")
    parser.add_argument("--reviews", type=Path, action="append", default=[], help="human reviews JSONL")
    parser.add_argument("--model", action="append", default=[], help="additional expected model, repeatable")
    parser.add_argument("--runs", type=int, help="expected runs, defaults to the highest run ID observed")
    parser.add_argument("--min", action="append", default=[], metavar="METRIC=VALUE",
                        help="per-model floor for " + ", ".join(sorted(MIN_METRICS)))
    parser.add_argument("--max", action="append", default=[], metavar="METRIC=VALUE",
                        help="per-model ceiling for " + ", ".join(sorted(MAX_METRICS)))
    parser.add_argument("--json", type=Path, help="save the complete machine-readable report")
    parser.add_argument("--citation-review", type=Path, metavar="JSONL",
                        help="export one evidence record for each flagged citation")
    args = parser.parse_args(argv)
    try:
        if args.json:
            protected = [args.gold, *args.outputs, *args.reviews]
            if args.citation_review:
                protected.append(args.citation_review)
            check_destination(args.json, protected)
        report = evaluate(args.gold, args.outputs, models=args.model, runs=args.runs,
                          reviews=args.reviews, minimum=args.min, maximum=args.max,
                          citation_review=args.citation_review)
        if args.json:
            args.json.parent.mkdir(parents=True, exist_ok=True)
            args.json.write_text(json.dumps(report, ensure_ascii=False, allow_nan=False, indent=2)
                                 + "\n", encoding="utf-8")
        print(human_report(report))
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    return 1 if report["gate_failures"] else 0


if __name__ == "__main__":
    sys.exit(main())
