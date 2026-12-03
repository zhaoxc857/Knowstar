"""Live Windows Tauri + Python Sidecar Desktop E2E Smoke pytest suite (M6 Tiers 1-4)."""

from __future__ import annotations

import http.server
import os
from pathlib import Path
import sys
import tempfile
import threading

import pytest

E2E_ROOT = Path(__file__).resolve().parents[1]
if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

import desktop_smoke  # noqa: E402


@pytest.fixture(scope="module")
def live_desktop_smoke_result(request: pytest.FixtureRequest) -> desktop_smoke.DesktopSmokeResult:
    desktop_smoke.run_preflight()
    exe = desktop_smoke._desktop_exe_path(release=False)
    try:
        cli_include_build = bool(request.config.getoption("--include-build"))
    except ValueError:
        cli_include_build = False
    force_build = (
        cli_include_build
        or os.environ.get("KS_E2E_FORCE_BUILD") == "1"
        or os.environ.get("KS_E2E_INCLUDE_BUILD") == "1"
    )
    return desktop_smoke.run_desktop_smoke(
        release=False,
        skip_build=exe.is_file() and not force_build,
        timeout=90.0,
    )


# ---------------------------------------------------------------------------
# Tier 1: Live Sidecar, Tauri Boot, Toolchain/Models & DOM Readiness (5)
# ---------------------------------------------------------------------------


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier1
def test_t1_m6_01_sidecar_direct_ping_parse_shutdown() -> None:
    desktop_smoke.run_preflight()
    res = desktop_smoke.run_sidecar_smoke(release=False, check_r2_concurrency=False, timeout=60.0)
    assert res.ping.get("version")
    assert str(res.ping.get("python", "")).startswith("3.")
    assert res.parse_pages >= 2
    assert res.parse_sections >= 1
    assert res.shutdown_returncode == 0
    assert res.orphan_processes == []


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier1
def test_t1_m6_02_tauri_desktop_boot_webview_and_ipc_smoke(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert res.uia_window_title
    assert res.root_mounted is True
    assert res.runtime_exceptions == []
    assert res.console_errors == []
    assert res.app_info.get("version")
    assert res.app_info.get("dataDir")
    assert res.sidecar_ping.get("version")
    assert str(res.sidecar_ping.get("python", "")).startswith("3.")
    assert res.export_check_tools.get("typstAvailable") is True
    assert isinstance(res.export_check_tools.get("pandocAvailable"), bool)


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier1
def test_t1_m6_03_desktop_export_tools_and_models_ready(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    tools = res.export_check_tools
    assert tools.get("typstAvailable") is True
    assert tools.get("pandocAvailable") is True
    assert isinstance(tools.get("fontsAvailable"), bool)

    ping = res.sidecar_ping
    assert ping.get("version")
    if "bgeM3Ready" in ping:
        assert ping["bgeM3Ready"] is True
    if "rapidocrReady" in ping:
        assert ping["rapidocrReady"] is True
    assert desktop_smoke.MODELS_DIR.is_dir()


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier1
def test_t1_m6_04_desktop_webview_mount_and_zero_console_errors(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert res.root_mounted is True
    assert res.runtime_exceptions == []
    assert res.console_errors == []
    assert len(res.root_text_preview.strip()) > 0
    assert int(res.dom_summary.get("bodyTextLength") or 0) > 0


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier1
def test_t1_m6_05_desktop_bilingual_and_navigation_dom_ready(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert res.dom_summary.get("hasMainContent") is True
    assert int(res.dom_summary.get("navLinksCount") or 0) >= 4
    assert "KnowStar" in (res.dom_summary.get("title") or res.uia_window_title)


# ---------------------------------------------------------------------------
# Tier 2: Shutdown, Port Guard, Missing Binary, Temp Isolation & Concurrency (5)
# ---------------------------------------------------------------------------


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_t2_m6_01_desktop_clean_exit_zero_orphan_processes(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    assert live_desktop_smoke_result.graceful_exit is True
    assert live_desktop_smoke_result.exit_code == 0
    assert live_desktop_smoke_result.orphan_processes == []
    remaining_knowstar = [
        p
        for p in desktop_smoke.list_knowstar_related_processes()
        if str(p.get("Name", "")).lower() == "knowstar.exe"
    ]
    assert remaining_knowstar == []


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_t2_m6_02_smoke_rejects_foreign_port_1420_listener() -> None:
    class _ForeignHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:  # noqa: N802
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(b"<html><title>Unrelated App</title><body>Other</body></html>")

        def log_message(self, format: str, *args: object) -> None:  # noqa: A002
            return

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _ForeignHandler)
    port = int(server.server_address[1])
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with pytest.raises(desktop_smoke.SmokeError, match="non-KnowStar"):
            desktop_smoke._verify_knowstar_frontend_http(port)
    finally:
        server.shutdown()
        server.server_close()


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_t2_m6_03_smoke_missing_binary_raises_clean_error(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    missing_exe = tmp_path / "missing" / "knowstar.exe"
    monkeypatch.setattr(desktop_smoke, "_desktop_exe_path", lambda release=False: missing_exe)
    with pytest.raises(desktop_smoke.SmokeError, match="Target desktop executable not found"):
        desktop_smoke.run_desktop_smoke(release=False, skip_build=True, timeout=10.0)


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_t2_m6_04_smoke_temp_dir_isolated_from_repo(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("KNOWSTAR_SMOKE_TMP", raising=False)
    created = desktop_smoke._make_smoke_tmp_dir()
    try:
        assert created.is_dir()
        assert not created.is_relative_to(desktop_smoke.E2E_ROOT)
        assert created.is_relative_to(Path(tempfile.gettempdir()))
        assert list(desktop_smoke.E2E_ROOT.glob(".smoke_tmp*")) == []
    finally:
        desktop_smoke._cleanup_tmp_dir(created)
    assert not created.exists()


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_t2_m6_05_sidecar_concurrent_ping_during_parse_latency() -> None:
    desktop_smoke.run_preflight()
    res = desktop_smoke.run_sidecar_smoke(release=False, check_r2_concurrency=True, timeout=60.0)
    assert res.concurrency_checked is True
    assert res.concurrent_ping_sec is not None and res.concurrent_ping_sec < 2.0
    assert res.parse_pages >= 4
    assert res.shutdown_returncode == 0
    assert res.orphan_processes == []


# ---------------------------------------------------------------------------
# Tier 3 & Tier 4: Live Rust <-> Sidecar <-> WebView2 End-to-End Verification (3)
# ---------------------------------------------------------------------------


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier3
def test_t3_m6_01_rust_sidecar_and_webview_ipc_roundtrip(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert res.root_mounted is True
    assert res.app_info.get("version")
    data_dir = Path(res.app_info["dataDir"])
    assert res.data_dir_existed is True
    assert data_dir.name in ("knowstar_data", "dev.knowstar.app")
    if data_dir.name == "knowstar_data":
        assert not data_dir.exists()
    assert res.sidecar_ping.get("version")
    assert res.export_check_tools.get("typstAvailable") is True
    assert res.export_check_tools.get("pandocAvailable") is True


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier4
def test_t4_m6_01_live_desktop_end_to_end_boot_and_teardown(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert res.uia_window_title
    assert res.root_mounted is True
    assert res.runtime_exceptions == []
    assert res.console_errors == []
    assert res.graceful_exit is True
    assert res.exit_code == 0
    assert res.orphan_processes == []


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier4
def test_t4_m6_02_live_desktop_models_and_export_binaries_verified(
    live_desktop_smoke_result: desktop_smoke.DesktopSmokeResult,
) -> None:
    res = live_desktop_smoke_result
    assert desktop_smoke.MODELS_DIR.is_dir()
    assert res.sidecar_ping.get("version")
    assert res.export_check_tools.get("pandocAvailable") is True
    assert res.export_check_tools.get("typstAvailable") is True
    assert res.export_check_tools.get("pandocPath")
    assert res.export_check_tools.get("typstPath")
