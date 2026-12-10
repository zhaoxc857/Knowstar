#!/usr/bin/env python3
"""
Synchronized iteration push & release helper for KnowStar (`pnpm release`).

Usage examples:
  pnpm release                                  # bump patch version, commit, push main -> triggers GitHub Release
  python scripts/release.py --bump minor -m "feat: new iteration"
  python scripts/release.py --version 0.4.0 -m "feat: v0.4.0 milestone"
  python scripts/release.py --no-bump -m "fix: hotfix"
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DESKTOP_PKG = REPO_ROOT / "apps" / "desktop" / "package.json"
TAURI_CONF = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json"
CARGO_TOML = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "Cargo.toml"


def read_current_version() -> str:
    conf = json.loads(TAURI_CONF.read_text(encoding="utf-8"))
    return str(conf["version"]).strip()


def bump_semver(version: str, part: str) -> str:
    m = re.match(r"^(\d+)\.(\d+)\.(\d+)$", version)
    if not m:
        raise ValueError(f"Unsupported semantic version format: {version}")
    major, minor, patch = int(m.group(1)), int(m.group(2)), int(m.group(3))
    if part == "major":
        return f"{major + 1}.0.0"
    if part == "minor":
        return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def sync_version_files(new_version: str) -> None:
    for json_path in (DESKTOP_PKG, TAURI_CONF):
        data = json.loads(json_path.read_text(encoding="utf-8"))
        data["version"] = new_version
        json_path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    cargo_txt = CARGO_TOML.read_text(encoding="utf-8")
    updated_cargo, count = re.subn(
        r'(?m)^(\[package\][\s\S]*?^version\s*=\s*)"[^"]+"',
        rf'\1"{new_version}"',
        cargo_txt,
        count=1,
    )
    if count != 1:
        raise RuntimeError(f"Failed to update version in {CARGO_TOML}")
    CARGO_TOML.write_text(updated_cargo, encoding="utf-8")


def run_git(args: list[str], check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=check,
    )


def push_main() -> None:
    res = run_git(["-c", "http.sslBackend=openssl", "push", "origin", "main"], check=False)
    if res.returncode != 0:
        res = run_git(["-c", "http.schannelCheckRevoke=false", "push", "origin", "main"], check=False)
    if res.returncode != 0:
        sys.stderr.write(res.stderr or res.stdout)
        raise RuntimeError("git push origin main failed")


def main() -> int:
    parser = argparse.ArgumentParser(description="Synchronize KnowStar version, push main, and trigger GitHub Release.")
    parser.add_argument("--bump", choices=["patch", "minor", "major"], default="patch")
    parser.add_argument("--no-bump", action="store_true", help="Keep current tauri.conf.json base version (CI auto-increments tag if needed)")
    parser.add_argument("--version", default=None, help="Explicit X.Y.Z version to set")
    parser.add_argument("-m", "--message", default=None, help="Commit message for pending workspace changes")
    args = parser.parse_args()

    current = read_current_version()
    if args.version:
        target_version = args.version.lstrip("v").strip()
    elif args.no_bump:
        target_version = current
    else:
        target_version = bump_semver(current, args.bump)

    if target_version != current:
        print(f"[release] Bumping version: {current} -> {target_version}")
        sync_version_files(target_version)

    status = run_git(["status", "--porcelain"]).stdout.strip()
    if status:
        msg = args.message or f"chore(release): prepare KnowStar v{target_version}"
        print(f"[release] Staging and committing workspace changes: {msg}")
        run_git(["add", "-A"])
        commit_res = run_git(["commit", "-m", msg], check=False)
        if commit_res.returncode != 0:
            sys.stderr.write(commit_res.stderr or commit_res.stdout)
            return commit_res.returncode

    print("[release] Pushing main to origin (GitHub Actions Release pipeline will auto-tag & publish installers)...")
    push_main()
    print(f"[release] Pushed successfully! Track build & installers at:")
    print("  Actions : https://github.com/zhaoxc857/Knowstar/actions")
    print("  Releases: https://github.com/zhaoxc857/Knowstar/releases")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
