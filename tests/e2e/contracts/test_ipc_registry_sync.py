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

    assert "export type TauriCommandCall" in registry_text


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


@pytest.mark.contracts
@pytest.mark.tier1
def test_command_schema_tracks_wire_names_types_and_serde_defaults(tmp_path: Path) -> None:
    mod = _load_sync_module()
    src = tmp_path / "src"
    src.mkdir()
    rust = src / "lib.rs"
    rust.write_text(
        """
        #[serde(rename_all = "camelCase")]
        pub struct Input {
            pub item_id: String,
            #[serde(default)]
            pub overwrite: bool,
            pub labels: Option<Vec<String>>,
        }
        #[tauri::command]
        pub async fn save(state: State<'_, Arc<AppState>>, user_id: i64, input: Input,
            flags: Option<HashMap<String, bool>>, on_event: tauri::ipc::Channel<Progress>) {}
        #[tauri::command(rename_all = "snake_case")]
        fn load(app: tauri::AppHandle, item_id: Option<String>) {}
        """,
        encoding="utf-8",
    )
    commands, duplicates = mod.scan_rust_commands(src, tmp_path)
    assert not duplicates
    assert commands["save"].ipc_params == ("userId", "input", "flags", "onEvent")
    assert commands["load"].ipc_params == ("item_id",)
    schema = mod.render_command_registry_ts(commands, src)
    assert "userId: number" in schema
    assert "item_id?: string | null" in schema
    assert "itemId: string" in schema
    assert "overwrite?: boolean;" in schema
    assert "labels?: Array<string> | null" in schema
    assert "flags?: Record<string, boolean> | null" in schema
    assert "onEvent: Channel<" in schema
    assert "AppState" not in schema
    # A changed DTO with exactly the same command names must stale the registry.
    rust.write_text(rust.read_text(encoding="utf-8").replace("item_id: String", "item_id: bool"), encoding="utf-8")
    changed, _ = mod.scan_rust_commands(src, tmp_path)
    assert "itemId: boolean" in mod.render_command_registry_ts(changed, src)


@pytest.mark.contracts
@pytest.mark.tier1
def test_unknown_input_is_not_silently_dropped_or_widened(tmp_path: Path) -> None:
    mod = _load_sync_module()
    (tmp_path / "lib.rs").write_text(
        "#[tauri::command] fn edit(input: WindowOptions) {}", encoding="utf-8"
    )
    with pytest.raises(ValueError, match="WindowOptions"):
        commands, _ = mod.scan_rust_commands(tmp_path, tmp_path)
        mod.render_command_registry_ts(commands, tmp_path)
