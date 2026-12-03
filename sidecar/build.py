from __future__ import annotations

import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any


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


def main() -> int:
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
    tauri_sidecar_dir = root.parent / "apps" / "desktop" / "src-tauri" / "sidecar"
    tauri_sidecar_dir.mkdir(parents=True, exist_ok=True)
    staged_dir = tauri_sidecar_dir / "ks-sidecar"
    _rmtree_with_retry(staged_dir)
    if dist_dir.is_dir():
        shutil.copytree(dist_dir, staged_dir)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
