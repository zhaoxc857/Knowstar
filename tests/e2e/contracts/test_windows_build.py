"""Check the paired NSIS build on every platform without running an installer."""
import hashlib
import runpy
import subprocess
from pathlib import Path

import pytest


@pytest.mark.contracts
def test_paired_windows_build_preserves_both_installers(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    project = Path(__file__).resolve().parents[3]
    script = runpy.run_path(str(project / "scripts" / "build_windows.py"))
    installer = tmp_path / "target/release/bundle/nsis/KnowStar_1.2.3_x64-setup.exe"
    installer.parent.mkdir(parents=True)
    commands = []
    packages = {"Full": b"Full with model", "Lite": b"Lite"}

    def pack(cmd, *, cwd, check):
        assert check and cwd == tmp_path
        commands.append(cmd)
        installer.write_bytes(packages["Full" if len(commands) == 1 else "Lite"])

    monkeypatch.setattr(subprocess, "run", pack)
    out = script["build_pair"](tmp_path, installer, "pnpm")
    assert commands[0] == ["pnpm", "run", "build:full"]
    assert commands[1][1:6] == ["--dir", "apps/desktop", "exec", "tauri", "bundle"]
    assert "src-tauri/tauri.release.conf.json" in commands[1]
    checksums = (out / "SHA256SUMS.txt").read_text().splitlines()
    assert len(checksums) == 2
    for variant, data in packages.items():
        name = f"KnowStar_1.2.3_{variant}_x64-setup.exe"
        assert (out / name).read_bytes() == data
        assert f"{hashlib.sha256(data).hexdigest()}  {name}" in checksums

    # If NSIS leaves the old file in place, keep the last complete pair intact.
    commands.clear()
    packages["Lite"] = packages["Full"]
    with pytest.raises(RuntimeError, match="Lite"):
        script["build_pair"](tmp_path, installer, "pnpm")
    assert list((tmp_path / "dist").iterdir()) == [out]
    assert (out / "SHA256SUMS.txt").read_text().splitlines() == checksums
