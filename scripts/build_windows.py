"""Produce both local Windows previews with one native build."""

import hashlib
import json
import platform
import shutil
import subprocess
import sys
import tempfile
from datetime import datetime
from pathlib import Path


def build_pair(root: Path, installer: Path, pnpm: str) -> Path:
    # Only the bundle resources differ. Keep Full before NSIS reuses its name.
    subprocess.run([pnpm, "run", "build:full"], cwd=root, check=True)
    product, suffix = installer.name.rsplit("_", 1)
    dist = root / "dist"
    dist.mkdir(exist_ok=True)
    target = dist / f"{product}-preview-{datetime.now():%Y%m%d-%H%M%S}"
    with tempfile.TemporaryDirectory(dir=dist) as staging:
        stage = Path(staging)
        full = stage / f"{product}_Full_{suffix}"
        lite = stage / f"{product}_Lite_{suffix}"
        shutil.copyfile(installer, full)
        subprocess.run(
            [pnpm, "--dir", "apps/desktop", "exec", "tauri", "bundle",
             "--bundles", "nsis", "--config", "src-tauri/tauri.release.conf.json"],
            cwd=root,
            check=True,
        )
        shutil.copyfile(installer, lite)
        hashes = {}
        for path in (full, lite):
            with path.open("rb") as stream:
                hashes[path.name] = hashlib.file_digest(stream, "sha256").hexdigest()
        if hashes[full.name] == hashes[lite.name] or not 0 < lite.stat().st_size < full.stat().st_size:
            raise RuntimeError("Expected a distinct, smaller Lite installer")
        (stage / "SHA256SUMS.txt").write_text(
            "".join(f"{digest}  {name}\n" for name, digest in hashes.items()),
            encoding="utf-8",
            newline="\n",
        )
        stage.rename(target)
    return target


if __name__ == "__main__":
    if sys.platform != "win32":
        raise SystemExit("This command builds Windows NSIS installers.")
    root = Path(__file__).resolve().parents[1]
    config = json.loads((root / "apps/desktop/src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    metadata = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version=1"], cwd=root)
    bundles = Path(json.loads(metadata)["target_directory"]) / "release/bundle/nsis"
    arch = "arm64" if platform.machine().lower() in ("arm64", "aarch64") else "x64"
    installer = bundles / f"{config['productName']}_{config['version']}_{arch}-setup.exe"
    print(f"Windows builds saved in {build_pair(root, installer, shutil.which('pnpm') or 'pnpm')}")
