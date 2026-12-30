"""Build one signed Lite updater index from the complete GitHub draft."""
import base64
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from tempfile import TemporaryDirectory

PACKAGES = {
    "windows-x86_64": ("nsis", "x64-setup.exe"),
    "darwin-x86_64": ("app", "x64.app.tar.gz"),
    "darwin-aarch64": ("app", "aarch64.app.tar.gz"),
    "linux-x86_64": ("deb", "amd64.deb"),
}


def build(folder: Path, tag: str, repository: str, public_key: str) -> dict:
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("Expected a stable vX.Y.Z tag")
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repository):
        raise ValueError("Invalid GitHub repository")
    version = tag[1:]
    platforms = {}
    with TemporaryDirectory() as scratch:
        key = Path(scratch) / "updater.pub"
        sig = Path(scratch) / "installer.minisig"
        key.write_bytes(base64.b64decode(public_key.strip(), validate=True))
        for platform, (kind, suffix) in PACKAGES.items():
            package = folder / f"KnowStar_{version}_{suffix}"
            if not package.stat().st_size:
                raise ValueError(f"Empty update asset {package.name}")
            encoded = package.with_name(package.name + ".sig").read_text(encoding="ascii").strip()
            sig.write_bytes(base64.b64decode(encoded, validate=True))
            subprocess.run(
                ["minisign", "-V", "-p", str(key), "-m", str(package), "-x", str(sig)],
                check=True,
            )
            # Tauri's signed version is a tab-delimited field in the trusted comment.
            comment = sig.read_text(encoding="utf-8").splitlines()[2]
            versions = [field[8:] for field in comment.split("\t") if field.startswith("version:")]
            if not comment.startswith("trusted comment: ") or versions != [version]:
                raise ValueError(f"Missing or incorrect signed version for {package.name}")
            entry = {
                "url": f"https://github.com/{repository}/releases/download/{tag}/{package.name}",
                "signature": encoded,
            }
            platforms[platform] = platforms[f"{platform}-{kind}"] = entry
    return {
        "version": version,
        "pub_date": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "platforms": platforms,
    }


if __name__ == "__main__":
    root = Path(sys.argv[1])
    manifest = build(root, sys.argv[2], os.environ["GITHUB_REPOSITORY"], os.environ["TAURI_UPDATER_PUBKEY"])
    (root / "latest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
