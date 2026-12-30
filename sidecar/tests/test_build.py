"""Exercise the build CLI without freezing the full Python runtime in each test."""
import os
import shutil
import subprocess
import sys
from pathlib import Path


def test_local_reuse_requires_current_inputs_and_an_intact_bundle(tmp_path: Path) -> None:
    root = Path(__file__).resolve().parents[1]
    for name in ("build.py", "ks-sidecar.spec", "pyproject.toml", "uv.lock"):
        shutil.copyfile(root / name, tmp_path / name)
    source = tmp_path / "ks_sidecar" / "__main__.py"
    source.parent.mkdir()
    source.write_text("first")
    # Stand in for the external packager. The real CLI makes all cache decisions.
    (tmp_path / "PyInstaller.py").write_text(
        """from pathlib import Path
import os
folder = Path("dist/ks-sidecar")
folder.mkdir(parents=True)
exe = folder / ("ks-sidecar.exe" if os.name == "nt" else "ks-sidecar")
exe.write_bytes(Path("ks_sidecar/__main__.py").read_bytes())
(folder / "_internal").mkdir()
(folder / "_internal/runtime").write_bytes(b"valid")
""",
        encoding="utf-8",
    )

    def build(*options: str) -> None:
        subprocess.run(
            [sys.executable, "build.py", *options], cwd=tmp_path, check=True,
            env={**os.environ, "MACOS_CODESIGN_IDENTITY": ""},
        )

    folder = tmp_path / "dist/ks-sidecar"
    exe = folder / ("ks-sidecar.exe" if os.name == "nt" else "ks-sidecar")
    runtime = folder / "_internal/runtime"
    build("--reuse")
    os.utime(exe, (1_700_000_000, 1_700_000_000))
    cache = source.parent / "__pycache__"
    cache.mkdir()
    (cache / "local.pyc").touch()
    build("--reuse")
    assert exe.stat().st_mtime == 1_700_000_000
    unexpected = folder / "__pycache__" / "unexpected.pyc"
    unexpected.parent.mkdir()
    unexpected.touch()
    build("--reuse")
    assert not unexpected.exists()
    source.write_text("other")
    build("--reuse")
    assert exe.read_text() == "other"
    runtime.write_bytes(b"wrong")
    build("--reuse")
    assert runtime.read_bytes() == b"valid"
    runtime.unlink()
    (folder / "unexpected").touch()
    build("--reuse")
    assert runtime.is_file() and not (folder / "unexpected").exists()
    with (tmp_path / "uv.lock").open("a") as lock:
        lock.write("\n# changed\n")
    os.utime(exe, (1_700_000_000, 1_700_000_000))
    build("--reuse")
    assert exe.stat().st_mtime != 1_700_000_000
    os.utime(exe, (1_700_000_000, 1_700_000_000))
    build()
    assert exe.stat().st_mtime != 1_700_000_000
