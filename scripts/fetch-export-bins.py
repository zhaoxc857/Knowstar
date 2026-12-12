#!/usr/bin/env python3
"""
Cross-platform fetcher for KnowStar M2-D export binaries (Typst v0.15.1 & Pandoc 3.10.1).
Places target-triple suffixed binaries into apps/desktop/src-tauri/binaries/.
"""

from __future__ import annotations

import argparse
import hashlib
import inspect
import os
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

TYPST_VERSION = "0.15.1"
PANDOC_VERSION = "3.10.1"

PINNED_SHA256: dict[str, str] = {
    "typst-x86_64-pc-windows-msvc.zip": "19ce3551153c2fe7ee9fa2f95208310c8f4d3209fedb699e0333faf8913f6736",
    "typst-aarch64-pc-windows-msvc.zip": "4ab28e1b71ec3184d38d580ab797f499b6770d952b6b19167be5cea5c2662e14",
    "pandoc-3.10.1-windows-x86_64.zip": "4725a1883e2171c2e181e6fd45003acb59ca4e9cbe031fdd3b79ef0d697d36aa",
}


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


def download_file(
    url: str,
    dest: Path,
    max_attempts: int = 4,
    base_delay: float = 2.0,
) -> str:
    last_err: Exception | None = None
    for attempt in range(1, max_attempts + 1):
        try:
            if dest.exists():
                dest.unlink()
            print(f"Downloading {url} (attempt {attempt}/{max_attempts}) ...")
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
        except (urllib.error.URLError, OSError, TimeoutError) as exc:
            last_err = exc
            if attempt >= max_attempts:
                break
            delay = base_delay * (2 ** (attempt - 1))
            print(
                f"Warning: download attempt {attempt}/{max_attempts} failed ({exc}); retrying in {delay:.1f}s ...",
                file=sys.stderr,
            )
            time.sleep(delay)
    raise RuntimeError(f"Failed to download {url} after {max_attempts} attempts: {last_err}")


def verify_sha256(
    asset_name: str,
    actual_sha256: str,
    explicit_sha256: str = "",
    strict: bool = False,
    skip: bool = False,
) -> None:
    if skip:
        print(f"Warning: skipping SHA256 verification for {asset_name} (--skip-sha256).", file=sys.stderr)
        return

    expected = (explicit_sha256 or PINNED_SHA256.get(asset_name, "")).strip().lower()
    actual = actual_sha256.strip().lower()
    if expected:
        if actual != expected:
            raise RuntimeError(
                f"SHA256 mismatch for {asset_name}: expected {expected}, got {actual}"
            )
        print(f"Verified SHA256 ({asset_name}): OK")
    elif strict:
        raise RuntimeError(
            f"No pinned or explicit SHA256 available for {asset_name}; pass --typst-sha256 / --pandoc-sha256."
        )
    else:
        print(
            f"Warning: no pinned SHA256 recorded for {asset_name}; skipping strict hash check.",
            file=sys.stderr,
        )


def _resolve_safe_member_dest(extract_root: Path, member_name: str) -> Path:
    normalized = member_name.replace("\\", "/")
    if not normalized or normalized.startswith("/") or (len(normalized) >= 2 and normalized[1] == ":"):
        raise RuntimeError(f"Unsafe rooted archive member blocked: {member_name!r}")
    parts = PurePosixPath(normalized).parts
    if ".." in parts:
        raise RuntimeError(f"Unsafe Zip-Slip archive member blocked: {member_name!r}")

    root_resolved = extract_root.resolve()
    dest_resolved = (root_resolved / Path(*parts)).resolve()
    try:
        common = os.path.commonpath([str(root_resolved), str(dest_resolved)])
    except ValueError as exc:
        raise RuntimeError(f"Archive member crosses drive/root boundary: {member_name!r}") from exc
    if common != str(root_resolved):
        raise RuntimeError(f"Archive member escapes extraction directory: {member_name!r}")
    return dest_resolved


def _safe_extract_zip(archive: Path, extract_dir: Path) -> None:
    extract_dir.mkdir(parents=True, exist_ok=True)
    root_resolved = extract_dir.resolve()
    with zipfile.ZipFile(archive) as zf:
        planned: list[tuple[zipfile.ZipInfo, Path]] = []
        for info in zf.infolist():
            if not info.filename or info.filename.strip("/") == "":
                continue
            dest = _resolve_safe_member_dest(extract_dir, info.filename)
            unix_mode = (info.external_attr >> 16) & 0o170000
            if unix_mode == stat.S_IFLNK:
                # Official macOS Pandoc ZIPs include auxiliary intra-archive symlinks
                # (e.g. `bin/pandoc-lua -> pandoc`). Reject escaping/rooted targets
                # and skip safe internal symlinks since only the target binary is installed.
                link_raw = zf.read(info).decode("utf-8", errors="replace").strip()
                link_norm = link_raw.replace("\\", "/")
                if (
                    not link_norm
                    or link_norm.startswith("/")
                    or (len(link_norm) >= 2 and link_norm[1] == ":")
                ):
                    raise RuntimeError(
                        f"Unsafe symlink entry in ZIP archive blocked: {info.filename!r} -> {link_raw!r}"
                    )
                link_target = (dest.parent / PurePosixPath(link_norm)).resolve()
                try:
                    common = os.path.commonpath([str(root_resolved), str(link_target)])
                except ValueError as exc:
                    raise RuntimeError(
                        f"Unsafe symlink entry in ZIP archive blocked: {info.filename!r} -> {link_raw!r}"
                    ) from exc
                if common != str(root_resolved):
                    raise RuntimeError(
                        f"Unsafe symlink entry in ZIP archive blocked: {info.filename!r} -> {link_raw!r}"
                    )
                continue
            planned.append((info, dest))

        for info, dest in planned:
            if info.is_dir() or info.filename.endswith("/"):
                dest.mkdir(parents=True, exist_ok=True)
                continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            with zf.open(info, "r") as src, dest.open("wb") as dst:
                shutil.copyfileobj(src, dst)
            unix_perm = (info.external_attr >> 16) & 0o777
            if os.name != "nt" and unix_perm:
                dest.chmod(unix_perm)


def _safe_extract_tar(archive: Path, extract_dir: Path) -> None:
    extract_dir.mkdir(parents=True, exist_ok=True)
    root_resolved = extract_dir.resolve()
    with tarfile.open(archive) as tf:
        members = tf.getmembers()
        planned: list[tuple[tarfile.TarInfo, Path]] = []
        for member in members:
            if not member.name or member.name in {".", "./"}:
                continue
            dest = _resolve_safe_member_dest(extract_dir, member.name)
            if member.isdev() or member.ischr() or member.isblk() or member.isfifo():
                raise RuntimeError(f"Unsafe special device/FIFO member in TAR blocked: {member.name!r}")
            if member.issym():
                link_target = (dest.parent / member.linkname).resolve()
                if os.path.commonpath([str(root_resolved), str(link_target)]) != str(root_resolved):
                    raise RuntimeError(
                        f"Unsafe symlink target escaping extraction root blocked: {member.name!r} -> {member.linkname!r}"
                    )
            elif member.islnk():
                _resolve_safe_member_dest(extract_dir, member.linkname)
            planned.append((member, dest))

        supports_filter = "filter" in inspect.signature(tf.extractall).parameters
        if supports_filter:
            tf.extractall(extract_dir, members=[m for m, _ in planned], filter="data")
        else:
            for member, dest in planned:
                if member.isdir():
                    dest.mkdir(parents=True, exist_ok=True)
                elif member.isfile():
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    extracted = tf.extractfile(member)
                    if extracted is None:
                        continue
                    with extracted, dest.open("wb") as dst:
                        shutil.copyfileobj(extracted, dst)
                    if os.name != "nt" and (member.mode & 0o111):
                        dest.chmod(dest.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def extract_binary(archive: Path, binary_name: str, extract_dir: Path) -> Path:
    if archive.name.endswith(".zip"):
        _safe_extract_zip(archive, extract_dir)
    elif archive.name.endswith(".tar.xz") or archive.name.endswith(".tar.gz"):
        _safe_extract_tar(archive, extract_dir)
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
    parser.add_argument(
        "--verify-sha256",
        action="store_true",
        help="Fail closed if an archive does not have a pinned or explicit SHA256 checksum.",
    )
    parser.add_argument(
        "--skip-sha256",
        action="store_true",
        help="Explicitly skip SHA256 checksum verification.",
    )
    parser.add_argument(
        "--typst-sha256",
        default=os.environ.get("KNOWSTAR_TYPST_SHA256", ""),
        help="Optional explicit SHA256 checksum for the Typst archive.",
    )
    parser.add_argument(
        "--pandoc-sha256",
        default=os.environ.get("KNOWSTAR_PANDOC_SHA256", ""),
        help="Optional explicit SHA256 checksum for the Pandoc archive.",
    )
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
                digest = download_file(url, archive)
                verify_sha256(
                    asset,
                    digest,
                    explicit_sha256=args.typst_sha256,
                    strict=args.verify_sha256,
                    skip=args.skip_sha256,
                )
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
                digest = download_file(url, archive)
                verify_sha256(
                    asset,
                    digest,
                    explicit_sha256=args.pandoc_sha256,
                    strict=args.verify_sha256,
                    skip=args.skip_sha256,
                )
                found = extract_binary(archive, f"pandoc{ext}", tmp_path / "pandoc")
                install_binary(found, dest)

    return 0


if __name__ == "__main__":
    sys.exit(main())
