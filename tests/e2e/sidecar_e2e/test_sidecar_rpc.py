"""Opaque-box stdio JSON-RPC 2.0 protocol tests for ks_sidecar (M0-12 baseline)."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import pytest

from sidecar_e2e.rpc_client import SIDECAR_DIR, SidecarClient


@pytest.mark.baseline
@pytest.mark.tier1
def test_m0_12_sidecar_ping_and_graceful_shutdown(sidecar: SidecarClient) -> None:
    """T1-M0-12: ping returns version + python; shutdown returns {ok: true} and exits 0."""
    ping_resp = sidecar.call("ping")
    assert ping_resp["jsonrpc"] == "2.0"
    assert "result" in ping_resp
    assert isinstance(ping_resp["result"]["version"], str) and ping_resp["result"]["version"]
    assert ping_resp["result"]["python"].startswith("3.12")

    rc = sidecar.shutdown()
    assert rc == 0


@pytest.mark.baseline
@pytest.mark.tier2
def test_m0_12_unknown_method_and_invalid_json_recovery(sidecar: SidecarClient) -> None:
    """T2-M0-05 (protocol): -32700 on invalid JSON, -32601 on unknown method, -32600 on invalid request, process stays alive."""
    sidecar.send_raw("{broken json")
    err_parse = sidecar.read_message()
    assert err_parse["error"]["code"] == -32700

    unknown_resp = sidecar.call("nonexistent_rpc_method")
    assert unknown_resp["error"]["code"] == -32601

    sidecar.send_raw('{"jsonrpc":"1.0","id":99,"method":"ping"}')
    err_ver = sidecar.read_message()
    assert err_ver["id"] == 99
    assert err_ver["error"]["code"] == -32600

    sidecar.send_raw('{"jsonrpc":"2.0","id":100,"method":"ping","params":["bad"]}')
    err_params = sidecar.read_message()
    assert err_params["id"] == 100
    assert err_params["error"]["code"] == -32600

    # Must still respond cleanly after malformed inputs
    ping_after = sidecar.call("ping")
    assert "result" in ping_after
    assert sidecar.shutdown() == 0


@pytest.mark.baseline
@pytest.mark.tier2
def test_m0_12_notification_produces_no_response_and_utf8_resilience(sidecar: SidecarClient) -> None:
    """Notifications (omitting `id`) produce no stdout line; UTF-8 CJK payloads don't break framing."""
    # Notification with unknown method -> no stdout line
    sidecar.notify("unknown_notification", {"note": "中文测试载荷 🚀"})
    # Follow immediately with a numbered ping -> first message read must be the ping response!
    resp = sidecar.call("ping", {"label": "中文参数"})
    assert "result" in resp
    assert resp["result"]["version"]

    # Empty whitespace lines must also be ignored silently
    sidecar.send_raw("   ")
    resp2 = sidecar.call("ping")
    assert "result" in resp2
    assert sidecar.shutdown() == 0


@pytest.mark.baseline
@pytest.mark.tier1
def test_m0_12_pyinstaller_bundle_smoke(include_build: bool) -> None:
    """Optional (--include-build) PyInstaller --onedir bundle build & stdio smoke test."""
    if not include_build:
        pytest.skip("Pass --include-build (or KS_E2E_INCLUDE_BUILD=1) to run PyInstaller bundle smoke")

    proc = subprocess.run(
        ["uv", "run", "--project", str(SIDECAR_DIR), "python", "build.py"],
        cwd=str(SIDECAR_DIR),
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, f"build.py failed:\n{proc.stdout}\n{proc.stderr}"

    exe_name = "ks-sidecar.exe" if os.name == "nt" else "ks-sidecar"
    exe = SIDECAR_DIR / "dist" / "ks-sidecar" / exe_name
    assert exe.is_file(), f"Bundled executable not found at {exe}"

    with SidecarClient(command=[str(exe)], cwd=exe.parent) as bundled:
        resp = bundled.call("ping", timeout=30.0)
        assert "result" in resp and resp["result"]["version"]
        assert bundled.shutdown() == 0
