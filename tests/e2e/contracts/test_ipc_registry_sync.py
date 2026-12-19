"""Contract test enforcing automated Rust <-> TS IPC command registry sync.

Runs `scripts/sync_ipc_types.py --check` so every CI/contract run guarantees:
  1. Zero unregistered Rust `#[tauri::command]` functions.
  2. Zero phantom `lib.rs` handler entries or phantom `invoke("...")` TS wrappers.
  3. `apps/desktop/src/lib/generated/commandRegistry.ts` is strictly up-to-date.
"""

from __future__ import annotations

import importlib.util
import subprocess
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[3]
SYNC_SCRIPT = REPO_ROOT / "scripts" / "sync_ipc_types.py"
GENERATED_REGISTRY = (
    REPO_ROOT / "apps" / "desktop" / "src" / "lib" / "generated" / "commandRegistry.ts"
)


def _load_sync_module():
    spec = importlib.util.spec_from_file_location("sync_ipc_types", SYNC_SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_ipc_registry_sync_check() -> None:
    """Verify `scripts/sync_ipc_types.py --check` passes with 100% Rust <-> TS command parity."""
    assert SYNC_SCRIPT.is_file(), f"Missing IPC sync script: {SYNC_SCRIPT}"
    assert GENERATED_REGISTRY.is_file(), f"Missing generated command registry: {GENERATED_REGISTRY}"

    proc = subprocess.run(
        [sys.executable, str(SYNC_SCRIPT), "--check"],
        cwd=REPO_ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, (
        f"scripts/sync_ipc_types.py --check failed (exit {proc.returncode}):\n"
        f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
    )

    registry_text = GENERATED_REGISTRY.read_text(encoding="utf-8")
    assert "export const TAURI_COMMANDS = [" in registry_text
    assert "export type TauriCommandName = (typeof TAURI_COMMANDS)[number];" in registry_text
    assert "TAURI_COMMAND_META" not in registry_text

    ipc_ts_text = (REPO_ROOT / "apps" / "desktop" / "src" / "lib" / "ipc.ts").read_text(
        encoding="utf-8"
    )
    assert "TauriCommandName" in ipc_ts_text


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_ipc_registry_validator_detects_drift() -> None:
    """Verify sync_ipc_types.validate_parity catches unregistered, phantom, and duplicate commands."""
    mod = _load_sync_module()
    sig_ok = mod.CommandSignature(
        name="cmd_ok",
        source="apps/desktop/src-tauri/src/commands/system.rs",
        is_async=False,
        rust_params=("id",),
        ipc_params=("id",),
        rust_return_type="AppResult<()>",
    )
    sig_unreg = mod.CommandSignature(
        name="cmd_unregistered",
        source="apps/desktop/src-tauri/src/commands/system.rs",
        is_async=True,
        rust_params=(),
        ipc_params=(),
        rust_return_type="AppResult<()>",
    )

    assert mod.validate_parity({"cmd_ok": sig_ok}, [], {"cmd_ok"}, {"cmd_ok"}) == []

    errs = mod.validate_parity(
        {"cmd_ok": sig_ok, "cmd_unregistered": sig_unreg},
        ["cmd_dup (a.rs vs b.rs)"],
        {"cmd_ok", "cmd_phantom_lib"},
        {"cmd_ok", "cmd_phantom_ts"},
    )
    joined = "\n".join(errs)
    assert "cmd_dup" in joined
    assert "cmd_unregistered" in joined
    assert "cmd_phantom_lib" in joined
    assert "cmd_phantom_ts" in joined
