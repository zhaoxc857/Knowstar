#!/usr/bin/env python3
"""
Cross-platform fetcher for KnowStar M2-D export binaries (Typst v0.15.1 & Pandoc 3.10.1).
Places target-triple suffixed binaries into apps/desktop/src-tauri/binaries/.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

TYPST_VERSION = "0.15.1"
PANDOC_VERSION = "3.10.1"


def detect_target_triple() -> tuple[str, str, str]:
    sys_name = platform.system().lower()
    machine = platform.machine().lower()
    is_arm = machine in {"arm64", "aarch64"}

    if sys_name == "windows":
        arch = "aarch64" if is_arm else "x86_64"
        return f"{arch}-pc-windows-msvc", "windows", ".exe"
    if sys_name == "darwin":
        arch = "aarch64" if is_arm else "x86_64"
        return f"{arch}-apple-darwin", "darwin", ""
    if sys_name == "linux":
        arch = "aarch64" if is_arm else "x86_64"
        return f"{arch}-unknown-linux-gnu", "linux", ""
    raise RuntimeError(f"Unsupported OS/architecture: {sys_name}/{machine}")


def is_valid_binary(path: Path) -> bool:
    if not path.is_file():
        return False
    try:
        proc = subprocess.run(
            [str(path), "--version"],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            timeout=10,
            check=False,
        )
        return proc.returncode == 0
    except OSError:
        return False


def download_file(url: str, dest: Path) -> str:
    print(f"Downloading {url} ...")
    req = urllib.request.Request(url, headers={"User-Agent": "KnowStar-FetchBins/1.0"})
    sha = hashlib.sha256()
    with urllib.request.urlopen(req, timeout=120) as resp, dest.open("wb") as fh:
        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            fh.write(chunk)
            sha.update(chunk)
    digest = sha.hexdigest()
    print(f"SHA256 ({dest.name}): {digest}")
    return digest


def extract_binary(archive: Path, binary_name: str, extract_dir: Path) -> Path:
    if archive.name.endswith(".zip"):
        with zipfile.ZipFile(archive) as zf:
            zf.extractall(extract_dir)
    elif archive.name.endswith(".tar.xz") or archive.name.endswith(".tar.gz"):
        with tarfile.open(archive) as tf:
            tf.extractall(extract_dir, filter="data")
    else:
        raise RuntimeError(f"Unsupported archive format: {archive.name}")

    for candidate in extract_dir.rglob(binary_name):
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(f"Could not find {binary_name} inside {archive.name}")


def install_binary(src: Path, dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dest)
    if os.name != "nt":
        mode = dest.stat().st_mode
        dest.chmod(mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    out = subprocess.check_output([str(dest), "--version"], text=True, timeout=10)
    first_line = out.splitlines()[0] if out else ""
    print(f"Installed {first_line} -> {dest}")


def typst_asset(triple: str, os_kind: str) -> str:
    if os_kind == "windows":
        return f"typst-{triple}.zip"
    if os_kind == "darwin":
        return f"typst-{triple}.tar.xz"
    return f"typst-{triple.replace('gnu', 'musl')}.tar.xz"


def pandoc_asset(triple: str, os_kind: str) -> tuple[str, str]:
    if os_kind == "windows":
        return f"pandoc-{PANDOC_VERSION}-windows-x86_64.zip", "x86_64-pc-windows-msvc"
    if os_kind == "darwin":
        arch_tag = "arm64" if triple.startswith("aarch64") else "x86_64"
        return f"pandoc-{PANDOC_VERSION}-{arch_tag}-macOS.zip", triple
    arch_tag = "arm64" if triple.startswith("aarch64") else "amd64"
    return f"pandoc-{PANDOC_VERSION}-linux-{arch_tag}.tar.gz", triple


def main() -> int:
    parser = argparse.ArgumentParser(description="Fetch Typst and Pandoc binaries for KnowStar.")
    parser.add_argument("--only", choices=["all", "typst", "pandoc"], default="all")
    parser.add_argument("--force", action="store_true")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parent.parent
    bin_dir = repo_root / "apps" / "desktop" / "src-tauri" / "binaries"
    bin_dir.mkdir(parents=True, exist_ok=True)

    triple, os_kind, ext = detect_target_triple()

    with tempfile.TemporaryDirectory(prefix="knowstar-bins-") as tmp:
        tmp_path = Path(tmp)

        if args.only in ("all", "typst"):
            dest = bin_dir / f"typst-{triple}{ext}"
            if not args.force and is_valid_binary(dest):
                print(f"Typst already present and valid at {dest}")
            else:
                asset = typst_asset(triple, os_kind)
                url = f"https://github.com/typst/typst/releases/download/v{TYPST_VERSION}/{asset}"
                archive = tmp_path / asset
                download_file(url, archive)
                found = extract_binary(archive, f"typst{ext}", tmp_path / "typst")
                install_binary(found, dest)

        if args.only in ("all", "pandoc"):
            asset, target_triple = pandoc_asset(triple, os_kind)
            dest = bin_dir / f"pandoc-{target_triple}{ext}"
            if not args.force and is_valid_binary(dest):
                print(f"Pandoc already present and valid at {dest}")
            else:
                url = f"https://github.com/jgm/pandoc/releases/download/{PANDOC_VERSION}/{asset}"
                archive = tmp_path / asset
                download_file(url, archive)
                found = extract_binary(archive, f"pandoc{ext}", tmp_path / "pandoc")
                install_binary(found, dest)

    return 0


if __name__ == "__main__":
    sys.exit(main())
