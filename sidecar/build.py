from __future__ import annotations

import subprocess
import sys
from pathlib import Path


def main() -> int:
    root = Path(__file__).resolve().parent
    entrypoint = root / "ks_sidecar" / "__main__.py"
    cmd = [
        sys.executable,
        "-m",
        "PyInstaller",
        "--noconfirm",
        "--clean",
        "--onedir",
        "--console",
        "--name",
        "ks-sidecar",
        "--paths",
        str(root),
        str(entrypoint),
    ]
    result = subprocess.run(cmd, cwd=root, check=False)
    return result.returncode


if __name__ == "__main__":
    raise SystemExit(main())
