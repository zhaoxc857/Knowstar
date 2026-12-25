#!/usr/bin/env python3
"""
Tag-based release helper for KnowStar (`pnpm release`).

Release builds are triggered strictly by pushing a `v*` tag (defaults to Lite
installers) or by dispatching `.github/workflows/release.yml` via GitHub CLI
with `--bundle-mode lite|full|both`.

Usage examples:
  pnpm release                                         # bump patch, commit, push main + vX.Y.Z tag (Lite)
  python scripts/release.py --tag v0.4.0               # sync to 0.4.0, commit, push main + v0.4.0 tag (Lite)
  python scripts/release.py --tag v0.4.0 --bundle-mode both  # push main + dispatch release.yml (Lite + Full)
  python scripts/release.py --bump minor --bundle-mode full  # bump minor, push main + dispatch release.yml (Full)
  python scripts/release.py --no-bump --dry-run        # preview release steps without modifying git or remote
"""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
DESKTOP_PKG = REPO_ROOT / "apps" / "desktop" / "package.json"
TAURI_CONF = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json"
CARGO_TOML = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "Cargo.toml"
CARGO_LOCK = REPO_ROOT / "Cargo.lock"
VERSION_FILES = (DESKTOP_PKG, TAURI_CONF, CARGO_TOML, CARGO_LOCK)
RELEASE_WORKFLOW = "release.yml"
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:[.-][0-9A-Za-z.-]+)?$")


def read_current_version() -> str:
    conf = json.loads(TAURI_CONF.read_text(encoding="utf-8"))
    return str(conf["version"]).strip()


def normalize_tag_and_version(raw: str) -> tuple[str, str]:
    cleaned = raw.strip()
    version = cleaned[1:] if cleaned.startswith("v") else cleaned
    if not SEMVER_RE.match(version):
        raise ValueError(f"Unsupported semantic version / tag format: {raw!r} (expected e.g. v0.3.1)")
    return f"v{version}", version


def latest_semver_tag() -> tuple[int, int, int] | None:
    res = run_git(["tag", "-l", "v*"], check=False)
    if res.returncode != 0:
        return None
    best: tuple[int, int, int] | None = None
    for line in res.stdout.splitlines():
        m = re.match(r"^v(\d+)\.(\d+)\.(\d+)$", line.strip())
        if not m:
            continue
        ver = (int(m.group(1)), int(m.group(2)), int(m.group(3)))
        if best is None or ver > best:
            best = ver
    return best


def bump_semver(version: str, part: str) -> str:
    m = re.match(r"^(\d+)\.(\d+)\.(\d+)$", version)
    if not m:
        raise ValueError(f"Unsupported semantic version format for bump: {version}")
    base = (int(m.group(1)), int(m.group(2)), int(m.group(3)))
    latest_tag = latest_semver_tag()
    if latest_tag is not None and latest_tag > base:
        base = latest_tag
    major, minor, patch = base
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
    updated_lock, count = re.subn(
        r'(?m)^(name = "knowstar"\nversion = )"[^"]+"',
        rf'\1"{new_version}"',
        CARGO_LOCK.read_text(encoding="utf-8"),
    )
    if count != 1:
        raise RuntimeError(f"Failed to locate knowstar in {CARGO_LOCK}")
    CARGO_TOML.write_text(updated_cargo, encoding="utf-8")
    CARGO_LOCK.write_text(updated_lock, encoding="utf-8")


def run_git(args: list[str], check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", *args],
        cwd=REPO_ROOT,
        text=True,
        capture_output=True,
        check=check,
    )


def git_push_ref(refspec: str, *, dry_run: bool = False) -> None:
    if dry_run:
        print(f"[release][dry-run] Would run: git push origin {refspec}")
        return
    res = run_git(["push", "origin", refspec], check=False)
    if res.returncode != 0:
        sys.stderr.write(res.stderr or res.stdout)
        raise RuntimeError(f"git push origin {refspec} failed")


def ensure_annotated_tag(tag_name: str, *, dry_run: bool = False) -> None:
    exists = run_git(["rev-parse", "--verify", f"refs/tags/{tag_name}"], check=False).returncode == 0
    if exists:
        tag_sha = run_git(["rev-list", "-n", "1", tag_name]).stdout.strip()
        head_sha = run_git(["rev-parse", "HEAD"]).stdout.strip()
        if tag_sha != head_sha:
            raise RuntimeError(
                f"Tag {tag_name} already exists locally on {tag_sha[:8]} (HEAD is {head_sha[:8]}). "
                "Use a newer --tag or delete/move the existing tag explicitly."
            )
        print(f"[release] Reusing existing local tag {tag_name} at HEAD ({head_sha[:8]}).")
        return

    if dry_run:
        print(f"[release][dry-run] Would create annotated tag: git tag -a {tag_name} -m 'KnowStar {tag_name}'")
        return

    print(f"[release] Creating annotated tag {tag_name}...")
    res = run_git(["tag", "-a", tag_name, "-m", f"KnowStar {tag_name}"], check=False)
    if res.returncode != 0:
        sys.stderr.write(res.stderr or res.stdout)
        raise RuntimeError(f"Failed to create git tag {tag_name}")


def dispatch_release_workflow(tag_name: str, bundle_mode: str, *, ref: str = "main", dry_run: bool = False) -> None:
    cmd = [
        "gh",
        "workflow",
        "run",
        RELEASE_WORKFLOW,
        "--ref",
        ref,
        "-f",
        f"tag={tag_name}",
        "-f",
        f"bundle_mode={bundle_mode}",
    ]
    if dry_run:
        print(f"[release][dry-run] Would run: {' '.join(cmd)}")
        return

    if shutil.which("gh") is None:
        raise RuntimeError(
            "GitHub CLI (`gh`) is required to dispatch release.yml with --bundle-mode "
            f"'{bundle_mode}'. Install `gh` and run:\n  {' '.join(cmd)}"
        )

    print(f"[release] Dispatching GitHub Actions workflow: {' '.join(cmd)}")
    res = subprocess.run(cmd, cwd=REPO_ROOT, text=True, capture_output=True, check=False)
    if res.returncode != 0:
        sys.stderr.write(res.stderr or res.stdout)
        raise RuntimeError(f"Failed to dispatch {RELEASE_WORKFLOW} via gh CLI")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Synchronize KnowStar version and trigger a tag-based or workflow_dispatch GitHub Release."
    )
    parser.add_argument("--tag", default=None, help="Explicit release tag (e.g. v0.4.0 or 0.4.0)")
    parser.add_argument("--version", default=None, help="Alias for --tag (explicit X.Y.Z version to set)")
    parser.add_argument("--bump", choices=["patch", "minor", "major"], default="patch")
    parser.add_argument("--no-bump", action="store_true", help="Keep current tauri.conf.json version")
    parser.add_argument(
        "--bundle-mode",
        choices=["lite", "full", "both"],
        default="lite",
        help="Installer bundle mode (default: lite; full/both dispatches release.yml via gh CLI)",
    )
    parser.add_argument(
        "--dispatch",
        action="store_true",
        help="Trigger release.yml via `gh workflow run` instead of pushing a v* tag directly",
    )
    parser.add_argument("--branch", default="main", help="Target branch to push before releasing (default: main)")
    parser.add_argument("-m", "--message", default=None, help="Commit message for the version update")
    parser.add_argument("--dry-run", action="store_true", help="Print planned actions without changing files or git")
    args = parser.parse_args(argv)

    if args.tag and args.version:
        tag_a, ver_a = normalize_tag_and_version(args.tag)
        tag_b, ver_b = normalize_tag_and_version(args.version)
        if tag_a != tag_b:
            parser.error(f"--tag ({tag_a}) and --version ({ver_b}) conflict")
        tag_name, target_version = tag_a, ver_a
    elif args.tag:
        tag_name, target_version = normalize_tag_and_version(args.tag)
    elif args.version:
        tag_name, target_version = normalize_tag_and_version(args.version)
    else:
        current = read_current_version()
        target_version = current if args.no_bump else bump_semver(current, args.bump)
        tag_name = f"v{target_version}"

    if run_git(["branch", "--show-current"]).stdout.strip() != args.branch:
        parser.error(f"Check out the release branch {args.branch} before releasing")
    pending = run_git(["status", "--porcelain"]).stdout
    if pending:
        if not args.dry_run:
            parser.error(f"Commit or set aside pending changes before releasing:\n{pending}")
        print(f"[release][dry-run] Pending changes would block release:\n{pending}")
    current = read_current_version()
    if target_version != current:
        if args.dry_run:
            print(f"[release][dry-run] Would bump version: {current} -> {target_version}")
        else:
            print(f"[release] Bumping version: {current} -> {target_version}")
            sync_version_files(target_version)

        msg = args.message or f"chore(release): prepare KnowStar {tag_name}"
        if args.dry_run:
            print(f"[release][dry-run] Would commit version files: {msg}")
        else:
            print(f"[release] Committing version files: {msg}")
            paths = [str(path.relative_to(REPO_ROOT)) for path in VERSION_FILES]
            commit_res = run_git(["commit", "-m", msg, "--only", "--", *paths], check=False)
            if commit_res.returncode != 0:
                sys.stderr.write(commit_res.stderr or commit_res.stdout)
                return commit_res.returncode

    if not args.dry_run:
        print(f"[release] Pushing {args.branch} to origin...")
    git_push_ref(args.branch, dry_run=args.dry_run)

    use_dispatch = args.dispatch or args.bundle_mode != "lite"
    if use_dispatch:
        # Avoid pushing the tag locally before workflow_dispatch, because pushing v* would also
        # fire a separate tag-push Lite workflow run; release.yml prepare job creates the tag.
        dispatch_release_workflow(tag_name, args.bundle_mode, ref=args.branch, dry_run=args.dry_run)
        if not args.dry_run:
            print(f"[release] Dispatched {RELEASE_WORKFLOW} for {tag_name} (bundle_mode={args.bundle_mode}).")
    else:
        ensure_annotated_tag(tag_name, dry_run=args.dry_run)
        git_push_ref(tag_name, dry_run=args.dry_run)
        if not args.dry_run:
            print(f"[release] Tag {tag_name} pushed successfully!")

    if args.dry_run:
        print("[release][dry-run] Preview complete. No files, commits, tags or remote refs changed.")
        return 0

    print("  Actions : https://github.com/zhaoxc857/Knowstar/actions")
    print("  Releases: https://github.com/zhaoxc857/Knowstar/releases")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
