"""Unified Python 3.12 stdlib E2E orchestrator for KnowStar.

Supports:
  --mode baseline|m1_sidecar|m1_rust|m1_frontend|full
  --tier 1|2|3|4|all
  --dry-run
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
from typing import Dict, List, Optional

E2E_ROOT = Path(__file__).resolve().parent
REPO_ROOT = E2E_ROOT.parents[1]
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"
SRC_TAURI_CARGO = DESKTOP_DIR / "src-tauri" / "Cargo.toml"
SIDECAR_DIR = REPO_ROOT / "sidecar"
RUST_E2E_CARGO = E2E_ROOT / "rust_e2e" / "Cargo.toml"

if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from fixtures.generate_fixtures import generate_all_fixtures
from manifest import TESTS, validate_manifest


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


def _run_dry_run(mode: str, tier: str) -> List[StepResult]:
    results: List[StepResult] = []
    ok, errs, stats = validate_manifest(E2E_ROOT)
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

    # Syntax-check all Python files under tests/e2e/
    py_files = sorted(E2E_ROOT.rglob("*.py"))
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

    # Cargo check M0 rust_e2e crate
    results.append(
        _run_step(
            "rust_e2e_cargo_check",
            ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--tests", "--bins"],
        )
    )

    # Cargo check M1 rust_e2e tests & driver when mode includes M1 Rust
    if mode in ("m1_rust", "full"):
        results.append(
            _run_step(
                "rust_e2e_m1_cargo_check",
                ["cargo", "check", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m1", "--tests", "--bins"],
            )
        )

    # Print Tier 1-4 selection summary without masking unimplemented M1 tests as passes
    selected = [
        t
        for t in TESTS
        if (tier == "all" or str(t.tier) == tier)
        and (mode == "full" or t.mode == mode or (mode == "baseline" and t.mode == "baseline") or (mode != "baseline" and t.mode in ("baseline", mode)))
    ]
    pending_m1 = [t.test_id for t in selected if t.mode != "baseline"]
    print(
        f"\n[DRY-RUN] mode={mode}, tier={tier}: selected={len(selected)}/{len(TESTS)} cases "
        f"(baseline={len(selected) - len(pending_m1)}, m1_gated={len(pending_m1)})"
    )
    return results


def main() -> int:
    parser = argparse.ArgumentParser(description="KnowStar E2E Test Suite Runner")
    parser.add_argument(
        "--mode",
        choices=["baseline", "m1_sidecar", "m1_rust", "m1_frontend", "full"],
        default="baseline",
        help="Execution gate mode",
    )
    parser.add_argument(
        "--tier",
        choices=["1", "2", "3", "4", "all"],
        default="all",
        help="Test tier filter",
    )
    parser.add_argument("--dry-run", action="store_true", help="Validate manifest, fixtures, syntax, and cargo check without running full suites")
    parser.add_argument("--json-report", type=Path, default=None, help="Optional JSON summary output path")
    parser.add_argument("--include-build", action="store_true", help="Include PyInstaller sidecar bundle smoke test")
    args = parser.parse_args()

    # Always validate manifest invariants before running
    ok, errs, stats = validate_manifest(E2E_ROOT)
    if not ok:
        print("Manifest validation failed:", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1

    if args.mode == "baseline" and args.tier in ("3", "4"):
        print(
            f"ERROR: --mode baseline only defines Tier 1 and Tier 2 tests (got --tier {args.tier}).",
            file=sys.stderr,
        )
        return 2

    has_integ = any(
        t.mode == args.mode
        and ((args.tier == "all" and t.tier in (3, 4)) or str(t.tier) == args.tier)
        for t in TESTS
    )
    if args.mode in ("m1_sidecar", "m1_rust", "m1_frontend") and args.tier in ("3", "4") and not has_integ:
        print(
            f"ERROR: Mode {args.mode} has no standalone Tier {args.tier} integration tests (use --mode full).",
            file=sys.stderr,
        )
        return 2

    if args.dry_run:
        results = _run_dry_run(args.mode, args.tier)
    else:
        results = []
        t12_expr = _tier12_marker(args.tier)
        vitest_filter = _vitest_tier_args(args.tier)

        # Always verify deterministic fixture generator first
        with tempfile.TemporaryDirectory(prefix="ks_e2e_fx_") as tmp:
            fx = generate_all_fixtures(Path(tmp))
            assert len(fx) >= 20

        # 1. Baseline checks (Tier 1 & Tier 2 across all modes)
        if args.tier in ("1", "2", "all"):
            if args.tier in ("1", "all"):
                results.append(
                    _run_step(
                        "contracts_baseline",
                        _pytest_cmd([str(E2E_ROOT / "contracts")], "baseline and tier1"),
                    )
                )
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
            results.append(_run_step("sidecar_unit_test", ["uv", "--directory", str(SIDECAR_DIR), "run", "pytest"]))
            results.append(
                _run_step(
                    "sidecar_e2e_baseline",
                    _pytest_cmd([str(E2E_ROOT / "sidecar_e2e")], f"baseline and {t12_expr}", include_build=args.include_build),
                )
            )

        # 2. M1 Sidecar checks
        if args.mode in ("m1_sidecar", "full") and args.tier in ("1", "2", "all"):
            if args.tier in ("1", "all"):
                results.append(
                    _run_step(
                        "contracts_m1_sidecar",
                        _pytest_cmd([str(E2E_ROOT / "contracts")], "m1_sidecar and tier1"),
                    )
                )
            results.append(
                _run_step(
                    "sidecar_e2e_m1",
                    _pytest_cmd([str(E2E_ROOT / "sidecar_e2e")], f"m1_sidecar and {t12_expr}"),
                )
            )

        # 3. M1 Rust checks
        if args.mode in ("m1_rust", "full") and args.tier in ("1", "2", "all"):
            if args.tier in ("1", "all"):
                results.append(
                    _run_step(
                        "contracts_m1_rust",
                        _pytest_cmd([str(E2E_ROOT / "contracts")], "m1_rust and tier1"),
                    )
                )
            rust_m1_cmd = ["cargo", "test", "--manifest-path", str(RUST_E2E_CARGO), "--features", "m1", "--test", "m1_e2e"]
            if args.tier == "1":
                rust_m1_cmd.append("t1_m1_")
            elif args.tier == "2":
                rust_m1_cmd.append("t2_m1_")
            results.append(_run_step("rust_e2e_m1", rust_m1_cmd, extra_env={"RUST_TEST_THREADS": "2"}))

        # 4. M1 Frontend checks
        if args.mode in ("m1_frontend", "full") and args.tier in ("1", "2", "all"):
            if args.tier in ("1", "all"):
                results.append(
                    _run_step(
                        "contracts_m1_frontend",
                        _pytest_cmd([str(E2E_ROOT / "contracts")], "m1_frontend and tier1"),
                    )
                )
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

        # 5. Tier 3 & Tier 4 Cross-Layer Integration checks
        if args.mode == "full" and args.tier in ("3", "4", "all"):
            integ_expr = _integ_tier_marker(args.tier)
            results.append(
                _run_step(
                    "integration_tier3_tier4",
                    _pytest_cmd([str(E2E_ROOT / "integration")], integ_expr),
                )
            )
        elif args.mode in ("m1_sidecar", "m1_rust", "m1_frontend") and args.tier in ("3", "4", "all") and has_integ:
            integ_expr = _integ_tier_marker(args.tier)
            results.append(
                _run_step(
                    f"integration_{args.mode}_tier{args.tier}",
                    _pytest_cmd([str(E2E_ROOT / "integration")], f"{args.mode} and not full and {integ_expr}"),
                )
            )

    if not results:
        print("ERROR: Zero test steps executed for the requested mode/tier.", file=sys.stderr)
        return 1

    failed = [r for r in results if r.returncode != 0]
    print("\n" + "=" * 72)
    print(f"KnowStar E2E Summary (mode={args.mode}, tier={args.tier}, dry_run={args.dry_run})")
    print(f"Manifest Coverage: {stats}")
    for r in results:
        print(f"  [{r.status.upper():6s}] {r.name} ({r.duration_sec}s)")
    print("=" * 72)

    if args.json_report:
        args.json_report.parent.mkdir(parents=True, exist_ok=True)
        payload = {
            "mode": args.mode,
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
