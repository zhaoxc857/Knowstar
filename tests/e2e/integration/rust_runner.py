"""Build each Cargo target once per pytest process, then run scenarios in fresh processes."""

from __future__ import annotations

import json
import os
import subprocess
from functools import cache
from pathlib import Path
from typing import Any, Dict, Optional

from sidecar_e2e.rpc_client import REPO_ROOT

RUST_MANIFEST = Path(__file__).resolve().parents[1] / "rust_e2e" / "Cargo.toml"


@cache
def _artifact(target: str) -> str:
    args = ["build", "--bin", target] if target == "ks_e2e_driver" else ["test", "--no-run", "--test", target]
    proc = subprocess.run(
        ["cargo", *args, "--manifest-path", str(RUST_MANIFEST), "--message-format=json-render-diagnostics"],
        cwd=REPO_ROOT, capture_output=True, encoding="utf-8", errors="replace",
    )
    assert proc.returncode == 0, f"Failed to build {target}:\n{proc.stderr}"
    for line in proc.stdout.splitlines():
        item = json.loads(line)
        if (item["reason"] == "compiler-artifact" and item["target"]["name"] == target
                and item.get("executable")):
            return item["executable"]
    raise AssertionError(f"Cargo did not produce an executable for {target}")


def run_rust_test(test_name: str) -> None:
    proc = subprocess.run(
        [_artifact("e2e"), "--exact", test_name],
        cwd=RUST_MANIFEST.parent, capture_output=True, encoding="utf-8", errors="replace",
    )
    assert proc.returncode == 0 and f"{test_name} ... ok" in proc.stdout, (
        f"Rust test {test_name} failed or did not run:\n{proc.stdout}\n{proc.stderr}"
    )


def env_without_soffice() -> Dict[str, str]:
    parts = [
        p
        for p in os.environ.get("PATH", "").split(os.pathsep)
        if not (Path(p) / "soffice").exists()
        and not (Path(p) / "soffice.exe").exists()
        and not (Path(p) / "soffice.cmd").exists()
    ]
    return {"PATH": os.pathsep.join(parts), "KS_DISABLE_SOFFICE": "1"}


def run_driver(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
    bridge_name: Optional[str] = None,
) -> Path:
    safe_tag = scenario.replace("-", "_").lower()
    data_dir = tmp_path / f"{safe_tag}_data"
    bridge_path = tmp_path / (bridge_name or f"{safe_tag}_bridge.json")
    cmd = [
        _artifact("ks_e2e_driver"),
        "--scenario",
        scenario,
        "--data-dir",
        str(data_dir),
        "--out",
        str(bridge_path),
    ]
    for k, v in fixtures.items():
        cmd.extend(["--fixture", f"{k}={v}"])

    env = os.environ.copy()
    if extra_env:
        env.update(extra_env)

    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    assert proc.returncode == 0, f"ks_e2e_driver `{scenario}` failed:\n{proc.stdout}\n{proc.stderr}"
    assert bridge_path.is_file(), f"Expected bridge JSON at {bridge_path}"
    return bridge_path


def run_driver_json(
    scenario: str,
    fixtures: Dict[str, str | Path],
    tmp_path: Path,
    extra_env: Optional[Dict[str, str]] = None,
    bridge_name: Optional[str] = None,
) -> tuple[Path, Dict[str, Any]]:
    bridge = run_driver(scenario, fixtures, tmp_path, extra_env, bridge_name)
    return bridge, json.loads(bridge.read_text(encoding="utf-8"))
