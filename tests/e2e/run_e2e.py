"""Unified Python 3.12 stdlib E2E orchestrator for KnowStar.

Supports:
  --mode baseline|m1_sidecar|m1_rust|m1_frontend|full
  --milestone comma-separated {m0,m1,m2a,m2b,m2c,m2d,m2,m3a,m3b,m3,r2,m4,m5,m6,research,all}
  --tier 1|2|3|4|all
  --dry-run
  --desktop-smoke
  --json-report <path>
  --include-build
"""

from __future__ import annotations

import argparse
import json
import os
import py_compile
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Dict, List, Optional, Set, Tuple

E2E_ROOT = Path(__file__).resolve().parent
REPO_ROOT = E2E_ROOT.parents[1]
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"
SRC_TAURI_CARGO = DESKTOP_DIR / "src-tauri" / "Cargo.toml"
SIDECAR_DIR = REPO_ROOT / "sidecar"
RUST_E2E_CARGO = E2E_ROOT / "rust_e2e" / "Cargo.toml"

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
if hasattr(sys.stderr, "reconfigure"):
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from fixtures.generate_fixtures import generate_all_fixtures
from manifest import M2_TESTS, M3_TESTS, TESTS, VALID_MILESTONES, TestEntry, validate_manifest

VALID_MILESTONE_TOKENS = VALID_MILESTONES | {"all"}
M2_MILESTONES = {"m2a", "m2b", "m2c", "m2d", "m2"}
M3_MILESTONES = {"m3a", "m3b", "m3"}


@dataclass
class StepResult:
    name: str
    command: List[str]
    returncode: int
    duration_sec: float
    status: str  # passed | failed | dry_run | skipped
    stdout_tail: str = ""
    stderr_tail: str = ""


def _run_step(
    name: str,
    cmd: List[str],
    cwd: Path = REPO_ROOT,
    extra_env: Optional[Dict[str, str]] = None,
) -> StepResult:
    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)
    resolved = [shutil.which(cmd[0]) or cmd[0], *cmd[1:]]
    print(f"\n==> [{name}] {' '.join(cmd)}")
    t0 = time.monotonic()
    max_attempts = 4 if cmd and cmd[0] == "cargo" and sys.platform == "win32" else 1
    proc: subprocess.CompletedProcess[str]
    for attempt in range(1, max_attempts + 1):
        proc = subprocess.run(
            resolved,
            cwd=str(cwd),
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        if (
            proc.returncode != 0
            and attempt < max_attempts
            and "failed to remove file" in proc.stderr
            and ("os error 5" in proc.stderr or "os error 32" in proc.stderr)
        ):
            err_code = "os error 32" if "os error 32" in proc.stderr else "os error 5"
            print(
                f"[{name}] Transient Windows file-lock (`{err_code}`) during cargo build; "
                f"retrying ({attempt}/{max_attempts - 1})...",
                file=sys.stderr,
            )
            time.sleep(1.5 * attempt)
            continue
        break
    dt = round(time.monotonic() - t0, 2)
    if proc.stdout:
        print(proc.stdout.rstrip())
    if proc.stderr:
        print(proc.stderr.rstrip(), file=sys.stderr)
    status = "passed" if proc.returncode == 0 else "failed"
    return StepResult(
        name=name,
        command=cmd,
        returncode=proc.returncode,
        duration_sec=dt,
        status=status,
        stdout_tail="\n".join(proc.stdout.splitlines()[-25:]),
        stderr_tail="\n".join(proc.stderr.splitlines()[-25:]),
    )


def _pytest_cmd(targets: List[str], marker_expr: str, include_build: bool = False) -> List[str]:
    cmd = [
        "uv",
        "run",
        "--project",
        str(SIDECAR_DIR),
        "pytest",
        "-c",
        str(E2E_ROOT / "pytest.ini"),
        "-m",
        marker_expr,
    ]
    if include_build:
        cmd.append("--include-build")
    cmd.extend(targets)
    return cmd


def _tier12_marker(tier: str) -> str:
    if tier == "all":
        return "(tier1 or tier2)"
    return f"tier{tier}"


def _integ_tier_marker(tier: str) -> str:
    if tier == "all":
        return "(tier3 or tier4)"
    return f"tier{tier}"


def _vitest_tier_args(tier: str) -> List[str]:
    if tier == "1":
        return ["-t", "T1-"]
    if tier == "2":
        return ["-t", "T2-"]
    return []


def _vitest_m2_args(milestones: Set[str], tier: str) -> List[str]:
    if "m2" in milestones or {"m2a", "m2c", "m2d"} <= milestones:
        return _vitest_tier_args(tier)
    has_a = "m2a" in milestones
    has_c = "m2c" in milestones
    has_d = "m2d" in milestones
    if has_a and not has_c and not has_d:
        feat_expr = "M2-02"
    elif has_d and not has_a and not has_c:
        feat_expr = "M2-15"
    elif has_c and not has_a and not has_d:
        feat_expr = "M2-[01][019]"
    elif has_a and has_c and not has_d:
        feat_expr = "M2-[01][0129]"
    elif has_a and has_d and not has_c:
        feat_expr = "M2-[01][25]"
    elif has_c and has_d and not has_a:
        feat_expr = "M2-[01][0159]"
    else:
        return _vitest_tier_args(tier)
    if tier == "1":
        return ["-t", f"T1-{feat_expr}"]
    if tier == "2":
        return ["-t", f"T2-{feat_expr}"]
    return ["-t", feat_expr]


def _resolve_scope(mode: Optional[str], milestone_arg: Optional[str]) -> Tuple[str, Set[str]]:
    if milestone_arg is None:
        eff_mode = mode or "baseline"
        milestones = {"m0"} if eff_mode == "baseline" else {"m0", "m1"}
        return eff_mode, milestones

    raw_tokens = [tok.strip() for tok in milestone_arg.split(",")]
    tokens = [tok for tok in raw_tokens if tok]
    if not tokens or any(not tok for tok in raw_tokens):
        raise ValueError(f"Invalid --milestone value: {milestone_arg!r}")

    unknown = [tok for tok in tokens if tok not in VALID_MILESTONE_TOKENS]
    if unknown:
        raise ValueError(
            f"Unknown --milestone token(s): {', '.join(unknown)}. "
            f"Allowed: {', '.join(sorted(VALID_MILESTONE_TOKENS))}"
        )

    milestones: Set[str] = set()
    for tok in tokens:
        if tok == "all":
            milestones.update(VALID_MILESTONES)
        elif tok == "m2":
            milestones.update(M2_MILESTONES)
        elif tok == "m3":
            milestones.update(M3_MILESTONES)
        else:
            milestones.add(tok)

    eff_mode = mode or "full"
    return eff_mode, milestones


def _entry_matches_scope(entry: TestEntry, eff_mode: str, milestones: Set[str], tier: str) -> bool:
    if tier != "all" and str(entry.tier) != tier:
        return False
    if entry.milestone not in milestones:
        return False
    if entry.milestone == "m1" and eff_mode in ("m1_sidecar", "m1_rust", "m1_frontend"):
        return entry.mode == eff_mode
    return True


def _contracts_marker_expr(eff_mode: str, milestones: Set[str], tier: str = "all") -> Optional[str]:
    terms: List[str] = []
    if "m0" in milestones:
        terms.extend(["baseline", "m0"])
    if "m1" in milestones:
        if eff_mode in ("m1_sidecar", "m1_rust", "m1_frontend"):
            terms.append(eff_mode)
        else:
            terms.extend(["m1_sidecar", "m1_rust", "m1_frontend", "full", "m1"])
    for m in ("m2a", "m2b", "m2c", "m2d", "m3a", "m3b", "r2", "m4", "m5", "m6", "research"):
        if m in milestones:
            terms.append(m)
    if not terms:
        return None
    if tier in ("1", "2", "all") and not any(
        t.file_rel.startswith("contracts/") and _entry_matches_scope(t, eff_mode, milestones, tier)
        for t in TESTS
    ):
        return None
    deduped = list(dict.fromkeys(terms))
    return f"contracts and ({' or '.join(deduped)}) and {_tier12_marker(tier)}"


def _rust_test_exists(filename: str) -> bool:
    return (E2E_ROOT / "rust_e2e" / "tests" / filename).is_file()


def _validation_milestones(milestones: Set[str]) -> Set[str]:
    selected: Set[str] = set()
    for m in milestones:
        if m in ("m0", "m1", "r2", "m4", "m5", "m6", "research"):
            selected.add(m)
        elif m in M2_MILESTONES and M2_TESTS:
            selected.add(m)
        elif m in M3_MILESTONES and M3_TESTS:
            selected.add(m)
    return selected


def _run_dry_run(mode: str, milestones: Set[str], tier: str) -> List[StepResult]:
    results: List[StepResult] = []
    ok, errs, stats = validate_manifest(E2E_ROOT, milestones=_validation_milestones(milestones))
    print(f"\n==> [manifest] stats={stats}")
    if not ok:
        for e in errs:
            print(f"ERROR: {e}", file=sys.stderr)
        results.append(StepResult("manifest_validate", ["manifest.validate_manifest()"], 1, 0.0, "failed", stderr_tail="\n".join(errs)))
        return results
    results.append(StepResult("manifest_validate", ["manifest.validate_manifest()"], 0, 0.0, "passed", stdout_tail=json.dumps(stats)))

    # Verify deterministic fixture generation into isolated temp dir
    t0 = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="ks_e2e_dry_") as tmp:
        manifest = generate_all_fixtures(Path(tmp))
        missing = [k for k, v in manifest.items() if not Path(v).is_file()]
        zero_unexpected = [k for k, v in manifest.items() if not k.startswith("empty_") and Path(v).stat().st_size == 0]
        if missing or zero_unexpected:
            msg = f"missing={missing}, zero_unexpected={zero_unexpected}"
            results.append(StepResult("fixture_generator", ["generate_all_fixtures"], 1, round(time.monotonic() - t0, 2), "failed", stderr_tail=msg))
            return results
    results.append(
        StepResult(
            "fixture_generator",
            ["generate_all_fixtures"],
            0,
            round(time.monotonic() - t0, 2),
            "passed",
            stdout_tail=f"Generated & verified {len(manifest)} fixtures",
        )
    )

    # Syntax-check all Python files under tests/e2e/ (excluding build/target/cache dirs)
    skip_dirs = {"target", ".venv", "__pycache__", "node_modules", ".pytest_cache"}
    py_files = sorted(
        pyf for pyf in E2E_ROOT.rglob("*.py")
        if not any(part in skip_dirs or part.startswith(".smoke_tmp") for part in pyf.relative_to(E2E_ROOT).parts)
    )
    t1 = time.monotonic()
    for pyf in py_files:
        py_compile.compile(str(pyf), doraise=True)
    results.append(
        StepResult(
            "python_syntax",
            ["py_compile", f"{len(py_files)} files"],
            0,
            round(time.monotonic() - t1, 2),
            "passed",
        )
    )

    # Cargo check + clippy on rust_e2e crate
    results.append(
        _run_step(
            "rust_e2e_cargo_check",
            ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--tests", "--bins"],
        )
    )
    results.append(
        _run_step(
            "rust_e2e_clippy",
            ["cargo", "clippy", "--manifest-path", str(RUST_E2E_CARGO), "--all-targets", "--all-features"],
        )
    )

    # Cargo check M1 rust_e2e tests & driver when mode/milestone includes M1 Rust
    if "m1" in milestones and mode in ("m1_rust", "full"):
        results.append(
            _run_step(
                "rust_e2e_m1_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m1", "--tests", "--bins"],
            )
        )

    m2_cargo_checks = [
        ("m2a", "m2_a", "m2_gateway_e2e.rs"),
        ("m2b", "m2_b", "m2_tasks_skills_e2e.rs"),
        ("m2d", "m2_d", "m2_export_e2e.rs"),
    ]
    for ms, feat, target_rs in m2_cargo_checks:
        if ms in milestones and _rust_test_exists(target_rs):
            results.append(
                _run_step(
                    f"rust_e2e_{ms}_cargo_check",
                    ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", feat, "--tests", "--bins"],
                )
            )
    if "m2c" in milestones and "m2b" not in milestones and _rust_test_exists("m2_tasks_skills_e2e.rs"):
        results.append(
            _run_step(
                "rust_e2e_m2c_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m2_b", "--tests", "--bins"],
            )
        )
    if (milestones & {"m2d", "m2"}) and _rust_test_exists("cross_layer_m2_m3_e2e.rs"):
        results.append(
            _run_step(
                "rust_e2e_m2_cross_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m2", "--tests", "--bins"],
            )
        )

    m3_cargo_checks = [
        ("m3a", "m3_a", "m3_preview_practice_e2e.rs"),
        ("m3b", "m3_b", "m3_review_export_e2e.rs"),
    ]
    for ms, feat, target_rs in m3_cargo_checks:
        if ms in milestones and _rust_test_exists(target_rs):
            results.append(
                _run_step(
                    f"rust_e2e_{ms}_cargo_check",
                    ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", feat, "--tests", "--bins"],
                )
            )
    if (milestones & M3_MILESTONES) and _rust_test_exists("cross_layer_m2_m3_e2e.rs"):
        results.append(
            _run_step(
                "rust_e2e_m3_cross_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m3", "--tests", "--bins"],
            )
        )

    for ms, feat, target_rs in (
        ("r2", "r2", "r2_backend_opt_e2e.rs"),
        ("m4", "m4", "m4_tutor_e2e.rs"),
        ("m5", "m5", "m5_skills_e2e.rs"),
    ):
        if ms in milestones and _rust_test_exists(target_rs):
            results.append(
                _run_step(
                    f"rust_e2e_{ms}_cargo_check",
                    ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", feat, "--tests", "--bins"],
                )
            )
    if "m6" in milestones and _rust_test_exists("m6_release_e2e.rs"):
        results.append(
            _run_step(
                "rust_e2e_m6_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--test", "m6_release_e2e"],
            )
        )
    if "research" in milestones and _rust_test_exists("research_e2e.rs"):
        results.append(
            _run_step(
                "rust_e2e_research_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--test", "research_e2e"],
            )
        )

    # Print Tier 1-4 selection summary without masking unimplemented tests as passes
    selected = [t for t in TESTS if _entry_matches_scope(t, mode, milestones, tier)]
    pending_non_m0 = [t.test_id for t in selected if t.mode != "baseline"]
    print(
        f"\n[DRY-RUN] mode={mode}, milestones={','.join(sorted(milestones))}, tier={tier}: "
        f"selected={len(selected)}/{len(TESTS)} cases "
        f"(baseline={len(selected) - len(pending_non_m0)}, gated={len(pending_non_m0)})"
    )
    return results


def main() -> int:
    parser = argparse.ArgumentParser(description="KnowStar E2E Test Suite Runner")
    parser.add_argument(
        "--mode",
        choices=["baseline", "m1_sidecar", "m1_rust", "m1_frontend", "full"],
        default=None,
        help="Execution gate mode (defaults to baseline when --milestone is omitted, else full)",
    )
    parser.add_argument(
        "--milestone",
        default=None,
        help="Comma-separated milestones from {m0,m1,m2a,m2b,m2c,m2d,m2,m3a,m3b,m3,r2,m4,m5,m6,research,all}",
    )
    parser.add_argument(
        "--tier",
        choices=["1", "2", "3", "4", "all"],
        default="all",
        help="Test tier filter",
    )
    parser.add_argument("--dry-run", action="store_true", help="Validate manifest, fixtures, syntax, and cargo check without running full suites")
    parser.add_argument("--desktop-smoke", action="store_true", help="Run live Windows Tauri + Sidecar desktop smoke harness")
    parser.add_argument("--json-report", type=Path, default=None, help="Optional JSON summary output path")
    parser.add_argument("--include-build", action="store_true", help="Include PyInstaller sidecar bundle smoke test")
    args = parser.parse_args()

    try:
        eff_mode, milestones = _resolve_scope(args.mode, args.milestone)
    except ValueError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2

    # Always validate manifest invariants before running
    ok, errs, stats = validate_manifest(E2E_ROOT, milestones=_validation_milestones(milestones))
    if not ok:
        print("Manifest validation failed:", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1

    if eff_mode == "baseline" and milestones == {"m0"} and args.tier in ("3", "4"):
        print(
            f"ERROR: --mode baseline only defines Tier 1 and Tier 2 tests (got --tier {args.tier}).",
            file=sys.stderr,
        )
        return 2

    has_integ = any(
        t.mode == eff_mode
        and ((args.tier == "all" and t.tier in (3, 4)) or str(t.tier) == args.tier)
        for t in TESTS
    )
    if (
        eff_mode in ("m1_sidecar", "m1_rust", "m1_frontend")
        and milestones <= {"m0", "m1"}
        and args.tier in ("3", "4")
        and not has_integ
    ):
        print(
            f"ERROR: Mode {eff_mode} has no standalone Tier {args.tier} integration tests (use --mode full).",
            file=sys.stderr,
        )
        return 2

    if args.dry_run:
        results = _run_dry_run(eff_mode, milestones, args.tier)
    else:
        results = []
        t12_expr = _tier12_marker(args.tier)
        vitest_filter = _vitest_tier_args(args.tier)

        # Always verify deterministic fixture generator first
        with tempfile.TemporaryDirectory(prefix="ks_e2e_fx_") as tmp:
            fx = generate_all_fixtures(Path(tmp))
            assert len(fx) >= 20

        # 0. Contracts (Tier 1 & Tier 2)
        if args.tier in ("1", "2", "all"):
            contracts_expr = _contracts_marker_expr(eff_mode, milestones, args.tier)
            if contracts_expr:
                results.append(
                    _run_step(
                        "contracts",
                        _pytest_cmd([str(E2E_ROOT / "contracts")], contracts_expr),
                    )
                )

        # 1. Baseline M0 checks (Tier 1 & Tier 2)
        if "m0" in milestones and args.tier in ("1", "2", "all"):
            results.append(_run_step("desktop_typecheck", ["pnpm", "--filter", "@knowstar/desktop", "typecheck"]))
            results.append(_run_step("desktop_lint", ["pnpm", "--filter", "@knowstar/desktop", "lint"]))
            results.append(_run_step("desktop_unit_test", ["pnpm", "--filter", "@knowstar/desktop", "test"]))
            results.append(
                _run_step(
                    "frontend_e2e_baseline",
                    [
                        "pnpm",
                        "--dir",
                        str(DESKTOP_DIR),
                        "exec",
                        "vitest",
                        "run",
                        "--config",
                        "../../tests/e2e/vitest.e2e.config.ts",
                        *vitest_filter,
                    ],
                    extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                )
            )
            results.append(_run_step("rust_core_test", ["cargo", "test", "--manifest-path", str(SRC_TAURI_CARGO)]))
            results.append(_run_step("rust_core_clippy", ["cargo", "clippy", "--manifest-path", str(SRC_TAURI_CARGO), "--all-targets"]))
            results.append(_run_step("rust_e2e_m0", ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--test", "m0_e2e"]))
            results.append(_run_step("rust_e2e_clippy", ["cargo", "clippy", "--manifest-path", str(RUST_E2E_CARGO), "--all-targets", "--all-features"]))
            results.append(_run_step("sidecar_unit_test", ["uv", "--directory", str(SIDECAR_DIR), "run", "pytest"]))
            results.append(
                _run_step(
                    "sidecar_e2e_baseline",
                    _pytest_cmd([str(E2E_ROOT / "sidecar_e2e")], f"(baseline or m0) and {t12_expr}", include_build=args.include_build),
                )
            )

        # 2. M1 Sidecar / Rust / Frontend checks
        if "m1" in milestones and args.tier in ("1", "2", "all"):
            if eff_mode in ("m1_sidecar", "full"):
                results.append(
                    _run_step(
                        "sidecar_e2e_m1",
                        _pytest_cmd([str(E2E_ROOT / "sidecar_e2e")], f"(m1_sidecar or (m1 and sidecar)) and {t12_expr}"),
                    )
                )
            if eff_mode in ("m1_rust", "full"):
                rust_m1_cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m1", "--test", "m1_e2e"]
                if args.tier == "1":
                    rust_m1_cmd.append("t1_m1_")
                elif args.tier == "2":
                    rust_m1_cmd.append("t2_m1_")
                results.append(_run_step("rust_e2e_m1", rust_m1_cmd, extra_env={"RUST_TEST_THREADS": "2"}))
            if eff_mode in ("m1_frontend", "full"):
                results.append(
                    _run_step(
                        "frontend_e2e_m1",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.m1.config.ts",
                            *vitest_filter,
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )

        # 3. M2 & M3 Tier 1/2 checks (Rust, Sidecar, Vitest; guarded for incremental E2E-2/E2E-3 rollout)
        if args.tier in ("1", "2", "all"):
            if "m3b" in milestones:
                results.append(
                    _run_step(
                        "sidecar_e2e_m3b",
                        _pytest_cmd([str(E2E_ROOT / "sidecar_e2e")], f"m3b and sidecar and {t12_expr}"),
                    )
                )

            rust_targets = [
                ("m2a", "m2_a", "m2_gateway_e2e"),
                ("m2b", "m2_b", "m2_tasks_skills_e2e"),
                ("m2d", "m2_d", "m2_export_e2e"),
                ("m3a", "m3_a", "m3_preview_practice_e2e"),
                ("m3b", "m3_b", "m3_review_export_e2e"),
            ]
            for ms, feat, target in rust_targets:
                if ms in milestones and _rust_test_exists(f"{target}.rs"):
                    cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", feat, "--test", target]
                    if args.tier == "1":
                        cmd.append("t1_")
                    elif args.tier == "2":
                        cmd.append("t2_")
                    results.append(_run_step(f"rust_e2e_{ms}", cmd, extra_env={"RUST_TEST_THREADS": "2"}))

            if (milestones & {"m2a", "m2c", "m2d", "m2"}) and (E2E_ROOT / "vitest.m2.config.ts").is_file() and (E2E_ROOT / "frontend" / "m2_views.test.tsx").is_file():
                m2_vitest_args = _vitest_m2_args(milestones, args.tier)
                results.append(
                    _run_step(
                        "frontend_e2e_m2",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.m2.config.ts",
                            *m2_vitest_args,
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )
            if (milestones & M3_MILESTONES) and (E2E_ROOT / "vitest.m3.config.ts").is_file() and (E2E_ROOT / "frontend" / "m3_views.test.tsx").is_file():
                results.append(
                    _run_step(
                        "frontend_e2e_m3",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.m3.config.ts",
                            *vitest_filter,
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )

        # 4. Tier 3 & Tier 4 Cross-Layer Integration checks
        if args.tier in ("3", "4", "all"):
            integ_expr = _integ_tier_marker(args.tier)
            if "m1" in milestones:
                if eff_mode == "full":
                    results.append(
                        _run_step(
                            "integration_tier3_tier4",
                            _pytest_cmd([str(E2E_ROOT / "integration" / "test_cross_layer_workflows.py")], integ_expr),
                        )
                    )
                elif eff_mode in ("m1_sidecar", "m1_rust", "m1_frontend") and has_integ:
                    results.append(
                        _run_step(
                            f"integration_{eff_mode}_tier{args.tier}",
                            _pytest_cmd(
                                [str(E2E_ROOT / "integration" / "test_cross_layer_workflows.py")],
                                f"{eff_mode} and not full and {integ_expr}",
                            ),
                        )
                    )

            m2_sel = sorted(milestones & M2_MILESTONES)
            if m2_sel:
                m2_integ = E2E_ROOT / "integration" / "test_m2_workflows.py"
                if m2_integ.is_file():
                    results.append(
                        _run_step(
                            "integration_m2_tier3_tier4",
                            _pytest_cmd([str(m2_integ)], f"({' or '.join(m2_sel)}) and {integ_expr}"),
                        )
                    )
                if "m2" in milestones and _rust_test_exists("cross_layer_m2_m3_e2e.rs"):
                    cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m2", "--test", "cross_layer_m2_m3_e2e", "_m2_"]
                    results.append(_run_step("rust_e2e_m2_cross", cmd, extra_env={"RUST_TEST_THREADS": "2"}))

            m3_sel = sorted(milestones & M3_MILESTONES)
            if m3_sel:
                m3_integ = E2E_ROOT / "integration" / "test_m3_workflows.py"
                if m3_integ.is_file():
                    results.append(
                        _run_step(
                            "integration_m3_tier3_tier4",
                            _pytest_cmd([str(m3_integ)], f"({' or '.join(m3_sel)}) and {integ_expr}"),
                        )
                    )
                if "m3" in milestones and _rust_test_exists("cross_layer_m2_m3_e2e.rs"):
                    cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m3", "--test", "cross_layer_m2_m3_e2e", "_m3_"]
                    results.append(_run_step("rust_e2e_m3_cross", cmd, extra_env={"RUST_TEST_THREADS": "2"}))

        # 5. R2, M4, M5 & M6 Tier 1/2/Smoke checks (guarded until milestone implementations land)
        if "r2" in milestones and args.tier in ("1", "2", "all"):
            if "m0" not in milestones:
                results.append(_run_step("rust_e2e_clippy", ["cargo", "clippy", "--manifest-path", str(RUST_E2E_CARGO), "--all-targets", "--all-features"]))
            r2_sidecar = E2E_ROOT / "sidecar_e2e" / "test_sidecar_r2.py"
            if r2_sidecar.is_file():
                results.append(
                    _run_step(
                        "sidecar_e2e_r2",
                        _pytest_cmd([str(r2_sidecar)], f"r2 and sidecar and {t12_expr}"),
                    )
                )
            if _rust_test_exists("r2_backend_opt_e2e.rs"):
                cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", "r2", "--test", "r2_backend_opt_e2e"]
                if args.tier == "1":
                    cmd.append("t1_")
                elif args.tier == "2":
                    cmd.append("t2_")
                results.append(_run_step("rust_e2e_r2", cmd, extra_env={"RUST_TEST_THREADS": "2"}))
            if (E2E_ROOT / "vitest.r2.config.ts").is_file() and (E2E_ROOT / "frontend" / "r2_polish.test.tsx").is_file():
                results.append(
                    _run_step(
                        "frontend_e2e_r2",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.r2.config.ts",
                            *vitest_filter,
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )

        for ms, feat, rs_file, vitest_cfg, fe_file, integ_file in (
            ("m4", "m4", "m4_tutor_e2e", "vitest.m4.config.ts", "m4_views.test.tsx", "test_m4_workflows.py"),
            ("m5", "m5", "m5_skills_e2e", "vitest.m5.config.ts", "m5_views.test.tsx", "test_m5_workflows.py"),
        ):
            if ms in milestones:
                if args.tier in ("1", "2", "all"):
                    if _rust_test_exists(f"{rs_file}.rs"):
                        cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", feat, "--test", rs_file]
                        if args.tier == "1":
                            cmd.append("t1_")
                        elif args.tier == "2":
                            cmd.append("t2_")
                        results.append(_run_step(f"rust_e2e_{ms}", cmd, extra_env={"RUST_TEST_THREADS": "2"}))
                    if (E2E_ROOT / vitest_cfg).is_file() and (E2E_ROOT / "frontend" / fe_file).is_file():
                        results.append(
                            _run_step(
                                f"frontend_e2e_{ms}",
                                [
                                    "pnpm",
                                    "--dir",
                                    str(DESKTOP_DIR),
                                    "exec",
                                    "vitest",
                                    "run",
                                    "--config",
                                    f"../../tests/e2e/{vitest_cfg}",
                                    *vitest_filter,
                                ],
                                extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                            )
                        )
                if args.tier in ("3", "4", "all"):
                    ms_integ = E2E_ROOT / "integration" / integ_file
                    if ms_integ.is_file():
                        results.append(
                            _run_step(
                                f"integration_{ms}_tier3_tier4",
                                _pytest_cmd([str(ms_integ)], f"{ms} and {_integ_tier_marker(args.tier)}"),
                            )
                        )

        if "m6" in milestones:
            if args.tier in ("1", "2", "all") and _rust_test_exists("m6_release_e2e.rs"):
                cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--test", "m6_release_e2e"]
                if args.tier == "1":
                    cmd.append("t1_")
                elif args.tier == "2":
                    cmd.append("t2_")
                results.append(_run_step("rust_e2e_m6", cmd, extra_env={"RUST_TEST_THREADS": "2"}))

            if "m0" not in milestones and args.tier in ("1", "all"):
                results.append(
                    _run_step(
                        "frontend_e2e_m6",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.e2e.config.ts",
                            "-t",
                            "T1-M6-",
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )

            smoke_pytest = E2E_ROOT / "integration" / "test_desktop_smoke.py"
            if smoke_pytest.is_file():
                m6_tier_expr = (
                    "(tier1 or tier2 or tier3 or tier4)"
                    if args.tier == "all"
                    else f"tier{args.tier}"
                )
                results.append(
                    _run_step(
                        f"integration_desktop_smoke_tier{args.tier}",
                        _pytest_cmd(
                            [str(smoke_pytest)],
                            f"m6 and desktop_smoke and {m6_tier_expr}",
                            include_build=args.include_build,
                        ),
                    )
                )

        if args.desktop_smoke:
            smoke_cmd = [
                "uv",
                "run",
                "--project",
                str(SIDECAR_DIR),
                "python",
                str(E2E_ROOT / "desktop_smoke.py"),
                "--json",
            ]
            if not args.include_build:
                smoke_cmd.append("--skip-build")
            results.append(_run_step("desktop_smoke_harness", smoke_cmd))

        if "research" in milestones and args.tier in ("1", "2", "all"):
            if _rust_test_exists("research_e2e.rs"):
                cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--test", "research_e2e"]
                if args.tier == "1":
                    cmd.append("t1_")
                elif args.tier == "2":
                    cmd.append("t2_")
                results.append(_run_step("rust_e2e_research", cmd, extra_env={"RUST_TEST_THREADS": "2"}))
            if (E2E_ROOT / "vitest.research.config.ts").is_file() and (E2E_ROOT / "frontend" / "research_views.test.tsx").is_file():
                results.append(
                    _run_step(
                        "frontend_e2e_research",
                        [
                            "pnpm",
                            "--dir",
                            str(DESKTOP_DIR),
                            "exec",
                            "vitest",
                            "run",
                            "--config",
                            "../../tests/e2e/vitest.research.config.ts",
                            *vitest_filter,
                        ],
                        extra_env={"VITE_CONFIG_NATIVE_IGNORE_WARNING": "true"},
                    )
                )

    if not results:
        print("ERROR: Zero test steps executed for the requested mode/milestone/tier.", file=sys.stderr)
        return 1

    failed = [r for r in results if r.returncode != 0]
    print("\n" + "=" * 72)
    print(f"KnowStar E2E Summary (mode={eff_mode}, milestones={','.join(sorted(milestones))}, tier={args.tier}, dry_run={args.dry_run})")
    print(f"Manifest Coverage: {stats}")
    for r in results:
        print(f"  [{r.status.upper():6s}] {r.name} ({r.duration_sec}s)")
    print("=" * 72)

    if args.json_report:
        args.json_report.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "mode": eff_mode,
            "milestones": sorted(milestones),
            "tier": args.tier,
            "dry_run": args.dry_run,
            "manifest": stats,
            "passed": len(failed) == 0,
            "steps": [asdict(r) for r in results],
        }
        args.json_report.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
