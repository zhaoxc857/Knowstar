from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import os
import platform
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


MACHO_MAGICS = (
    b"\xfe\xed\xfa\xce",
    b"\xce\xfa\xed\xfe",
    b"\xfe\xed\xfa\xcf",
    b"\xcf\xfa\xed\xfe",
    b"\xca\xfe\xba\xbe",
    b"\xbe\xba\xfe\xca",
)


def _is_macho_file(path: Path) -> bool:
    try:
        with path.open("rb") as fh:
            header = fh.read(4)
        return len(header) == 4 and header in MACHO_MAGICS
    except OSError:
        return False


def _codesign_macos_bundle(bundle_dir: Path) -> None:
    identity = os.environ.get("MACOS_CODESIGN_IDENTITY", "").strip()
    if sys.platform != "darwin":
        if identity:
            print("[build.py] Skipping macOS codesign on non-darwin host")
        return
    if not identity:
        print("[build.py] MACOS_CODESIGN_IDENTITY not set; skipping macOS sidecar codesigning")
        return
    if not bundle_dir.is_dir():
        return

    sign_targets: list[Path] = []
    for path in bundle_dir.rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        if path.suffix.lower() in {".so", ".dylib"} or _is_macho_file(path):
            sign_targets.append(path)

    # Inside-out signing: sign deepest nested binaries/libraries first.
    sign_targets.sort(key=lambda p: (-len(p.parts), str(p)))
    print(f"[build.py] Codesigning {len(sign_targets)} Mach-O artifact(s) in {bundle_dir}")
    for target in sign_targets:
        subprocess.run(
            [
                "codesign",
                "--force",
                "--sign",
                identity,
                "--options",
                "runtime",
                "--timestamp",
                str(target),
            ],
            check=True,
        )


def _rmtree_with_retry(target: Path, attempts: int = 8, delay_sec: float = 0.4) -> None:
    if not target.exists():
        return

    def _on_exc(func: Any, path: str, _exc: BaseException) -> None:
        # A still-locked file must trigger the retry loop. Never stamp a
        # rebuild that left part of the previous bundle in place.
        os.chmod(path, 0o700)
        func(path)

    last_exc: BaseException | None = None
    for attempt in range(attempts):
        if not target.exists():
            return
        try:
            shutil.rmtree(target, onexc=_on_exc)
            return
        except OSError as exc:
            last_exc = exc
            if attempt + 1 < attempts:
                time.sleep(delay_sec * (attempt + 1))
    if target.exists() and last_exc is not None:
        raise last_exc


def _parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Build the frozen ks-sidecar PyInstaller onedir bundle."
    )
    parser.add_argument(
        "--reuse",
        action="store_true",
        help="Reuse a verified, unchanged local bundle. Omit for a clean release build.",
    )
    parser.add_argument(
        "--stage-tauri",
        action="store_true",
        help="Copy dist/ks-sidecar into apps/desktop/src-tauri/sidecar/ks-sidecar.",
    )
    return parser.parse_args(argv)


def _fingerprint(root: Path, paths: list[Path]) -> dict[str, str]:
    files: dict[str, str] = {}
    for path in paths:
        if not path.is_file():
            continue
        with path.open("rb") as stream:
            files[path.relative_to(root).as_posix()] = hashlib.file_digest(stream, "sha256").hexdigest()
    return files


def _inputs(root: Path) -> dict[str, Any]:
    sources = [root / name for name in ("build.py", "ks-sidecar.spec", "pyproject.toml", "uv.lock")]
    sources.extend(
        path for path in (root / "ks_sidecar").rglob("*")
        if "__pycache__" not in path.relative_to(root).parts
    )
    return {
        "runtime": [sys.executable, sys.version, sys.platform, platform.machine()],
        "packages": sorted(f"{d.name}=={d.version}" for d in importlib.metadata.distributions()),
        "sources": _fingerprint(root, sources),
    }


def _can_reuse(stamp: Path, inputs: dict[str, Any], bundle: Path) -> bool:
    try:
        saved = json.loads(stamp.read_text(encoding="utf-8"))
        return (
            isinstance(saved, dict)
            and saved.get("inputs") == inputs
            and bool(saved.get("files"))
            and saved["files"] == _fingerprint(bundle, list(bundle.rglob("*")))
        )
    except (OSError, ValueError):
        return False


def main(argv: list[str] | None = None) -> int:
    args = _parse_args(argv)
    root = Path(__file__).resolve().parent
    dist_dir = root / "dist" / "ks-sidecar"
    stamp = root / "build" / "ks-sidecar.json"
    # Signed and explicitly staged builds always use the clean path.
    reuse = args.reuse and not args.stage_tauri and not os.getenv("MACOS_CODESIGN_IDENTITY")
    inputs = _inputs(root) if reuse else {}
    if reuse and _can_reuse(stamp, inputs, dist_dir):
        print("[build.py] Verified unchanged ks-sidecar bundle, reusing it.")
        return 0
    stamp.unlink(missing_ok=True)
    _rmtree_with_retry(root / "build" / "ks-sidecar")
    _rmtree_with_retry(dist_dir)
    spec_file = root / "ks-sidecar.spec"
    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        str(spec_file),
    ]
    result = subprocess.run(cmd, cwd=root, check=False)
    if result.returncode != 0:
        return result.returncode

    exe = dist_dir / ("ks-sidecar.exe" if os.name == "nt" else "ks-sidecar")
    if not exe.is_file() or not (dist_dir / "_internal").is_dir():
        raise RuntimeError(f"Incomplete sidecar build in {dist_dir}")
    _codesign_macos_bundle(dist_dir)
    if reuse:
        files = _fingerprint(dist_dir, list(dist_dir.rglob("*")))
        stamp.parent.mkdir(exist_ok=True)
        stamp.write_text(json.dumps({"inputs": inputs, "files": files}), encoding="utf-8")
    if args.stage_tauri:
        tauri_sidecar_dir = root.parent / "apps" / "desktop" / "src-tauri" / "sidecar"
        tauri_sidecar_dir.mkdir(parents=True, exist_ok=True)
        staged_dir = tauri_sidecar_dir / "ks-sidecar"
        _rmtree_with_retry(staged_dir)
        if dist_dir.is_dir():
            shutil.copytree(dist_dir, staged_dir, symlinks=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
