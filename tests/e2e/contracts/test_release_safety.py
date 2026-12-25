"""Exercise the release helper against a disposable local Git remote."""

import json
from pathlib import Path
import shutil
import subprocess
import sys


def test_release_preserves_pending_work_and_tags_only_synced_versions(tmp_path: Path) -> None:
    source = Path(__file__).resolve().parents[3]
    root = tmp_path / "checkout"
    remote = tmp_path / "remote.git"
    root.mkdir()

    def git(*args: str) -> str:
        return subprocess.check_output(["git", *args], cwd=root, text=True).strip()

    git("init", "--bare", str(remote))
    git("init", "-b", "main")
    git("config", "user.name", "Release test")
    git("config", "user.email", "test@example.invalid")
    git("config", "commit.gpgsign", "false")
    git("config", "tag.gpgsign", "false")
    git("remote", "add", "origin", str(remote))
    script = root / "scripts/release.py"
    script.parent.mkdir()
    shutil.copyfile(source / "scripts/release.py", script)
    desktop = root / "apps/desktop"
    tauri = desktop / "src-tauri"
    tauri.mkdir(parents=True)
    for p in (desktop / "package.json", tauri / "tauri.conf.json"):
        p.write_text('{"version":"0.1.0"}', encoding="utf-8")
    for p, section in ((tauri / "Cargo.toml", "[package]"), (root / "Cargo.lock", "[[package]]")):
        p.write_text(f'{section}\nname = "knowstar"\nversion = "0.1.0"\n', encoding="utf-8")
    git("add", "scripts", "apps", "Cargo.lock")
    git("commit", "-m", "Initialize test project")
    pending = root / "notes.txt"
    pending.write_text("do not publish", encoding="utf-8")
    git("add", "notes.txt")
    command = [sys.executable, str(script), "--version", "0.2.0"]
    blocked = subprocess.run(command, cwd=root, capture_output=True, text=True)
    assert blocked.returncode != 0 and "notes.txt" in blocked.stderr
    assert git("ls-remote", "origin") == ""
    assert git("diff") == ""
    assert git("diff", "--cached", "--name-only") == "notes.txt"
    git("restore", "--staged", "notes.txt")
    pending.unlink()
    for options in ([], ["--dispatch"]):
        preview = subprocess.check_output([*command, "--dry-run", *options], cwd=root, text=True)
        assert "Preview complete" in preview
        assert "pushed successfully" not in preview and "Dispatched" not in preview
        assert git("ls-remote", "origin") == "" and git("tag") == ""
        assert git("status", "--porcelain") == ""
    subprocess.run(command, cwd=root, check=True)
    assert git("rev-parse", "HEAD") == git("rev-parse", "v0.2.0^{commit}")
    assert git("ls-remote", "origin", "refs/tags/v0.2.0^{}").split()[0] == git("rev-parse", "HEAD")
    assert git("status", "--porcelain") == ""
    for p in (desktop / "package.json", tauri / "tauri.conf.json"):
        assert json.loads(p.read_text(encoding="utf-8"))["version"] == "0.2.0"
    for p in (root / "Cargo.lock", tauri / "Cargo.toml"):
        assert 'version = "0.2.0"' in p.read_text(encoding="utf-8")
