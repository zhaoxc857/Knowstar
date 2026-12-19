from __future__ import annotations

import argparse
import os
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
        try:
            os.chmod(path, 0o700)
            func(path)
        except OSError:
            pass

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
        "--stage-tauri",
        action="store_true",
        help="Copy dist/ks-sidecar into apps/desktop/src-tauri/sidecar/ks-sidecar.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = _parse_args(argv)
    root = Path(__file__).resolve().parent
    _rmtree_with_retry(root / "build" / "ks-sidecar")
    _rmtree_with_retry(root / "dist" / "ks-sidecar")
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

    dist_dir = root / "dist" / "ks-sidecar"
    _codesign_macos_bundle(dist_dir)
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
