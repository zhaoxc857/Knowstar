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


def test_single_instance_preflight_rejects_running_app_without_launching(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    running = [{"ProcessId": 13, "Name": "KnowStar.EXE", "CreationMs": 128}]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: running)
    with pytest.raises(RuntimeError, match="KnowStar"):
        desktop_smoke._before_desktop_launch()
    running[0]["Name"] = "ks-sidecar.exe"
    assert desktop_smoke._before_desktop_launch() == {(13, 128)}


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
    dist_exists = (desktop_smoke.DIST_DIR / "index.html").is_file()
    frontend_ready = dist_exists or desktop_smoke._port_open("127.0.0.1", 1420)
    return desktop_smoke.run_desktop_smoke(
        release=False,
        skip_build=exe.is_file() and frontend_ready and not force_build,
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
    assert res.dom_summary.get("hasResearchNavLink") is False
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


# ---------------------------------------------------------------------------
# Regression Tests: Windows PID Recycling & CreationMs Process Tracking
# ---------------------------------------------------------------------------


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_desktop_smoke_process_tracking_ignores_stale_ppid_and_recycled_pid(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root_pid = 63764
    root_ms = 2_000_000

    pre_spawn_table = [
        {
            "ProcessId": 31792,
            "ParentProcessId": root_pid,
            "Name": "Antigravity.exe",
            "CommandLine": "Antigravity.exe",
            "CreationMs": 1_500_000,
        },
        {
            "ProcessId": 64260,
            "ParentProcessId": 31792,
            "Name": "wpscloudsvr.exe",
            "CommandLine": "wpscloudsvr.exe",
            "CreationMs": 1_600_000,
        },
        {
            "ProcessId": 99001,
            "ParentProcessId": 4,
            "Name": "python.exe",
            "CommandLine": "python -m ks_sidecar --preexisting",
            "CreationMs": 1_700_000,
        },
    ]
    preexisting_procs = desktop_smoke._snapshot_preexisting_procs(pre_spawn_table)

    # Simulate spawned root_pid reusing stale ParentProcessId=63764 and spawning a genuine child tree
    live_table = pre_spawn_table + [
        {
            "ProcessId": root_pid,
            "ParentProcessId": 1000,
            "Name": "uv.exe",
            "CommandLine": "uv run python -m ks_sidecar",
            "CreationMs": root_ms,
        },
        {
            "ProcessId": 77001,
            "ParentProcessId": root_pid,
            "Name": "python.exe",
            "CommandLine": "python -m ks_sidecar",
            "CreationMs": root_ms + 50,
        },
        {
            "ProcessId": 77002,
            "ParentProcessId": 77001,
            "Name": "conhost.exe",
            "CommandLine": "conhost.exe",
            "CreationMs": root_ms + 80,
        },
    ]

    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: live_table)
    tracked = desktop_smoke._collect_descendant_pids(
        root_pid,
        preexisting_procs=preexisting_procs,
        min_creation_ms=root_ms - 5,
    )

    assert tracked == {
        (root_pid, root_ms),
        (77001, root_ms + 50),
        (77002, root_ms + 80),
    }
    assert (31792, 1_500_000) not in tracked
    assert (64260, 1_600_000) not in tracked

    # Also verify CreationMs ordering alone blocks a pre-existing stale-PPID process even without preexisting_procs
    tracked_no_snap = desktop_smoke._collect_descendant_pids(root_pid)
    assert tracked_no_snap == tracked

    # Post-teardown Case A: root + children exited cleanly, and Windows recycled child PID 77001
    # to an unrelated process with a newer CreationMs -> must NOT be flagged as an orphan.
    post_teardown_recycled = pre_spawn_table + [
        {
            "ProcessId": 77001,
            "ParentProcessId": 1000,
            "Name": "notepad.exe",
            "CommandLine": "notepad.exe",
            "CreationMs": root_ms + 5000,
        }
    ]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: post_teardown_recycled)
    assert (
        desktop_smoke._find_orphan_processes(
            tracked,
            include_knowstar=False,
            preexisting_procs=preexisting_procs,
            run_start_ms=root_ms,
        )
        == []
    )

    # Post-teardown Case B: genuine child (77001, root_ms + 50) survived teardown -> MUST be flagged.
    post_teardown_leaked_child = pre_spawn_table + [
        {
            "ProcessId": 77001,
            "ParentProcessId": root_pid,
            "Name": "python.exe",
            "CommandLine": "python -m ks_sidecar",
            "CreationMs": root_ms + 50,
        }
    ]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: post_teardown_leaked_child)
    orphans_b = desktop_smoke._find_orphan_processes(
        tracked,
        include_knowstar=False,
        preexisting_procs=preexisting_procs,
        run_start_ms=root_ms,
    )
    assert [int(p["ProcessId"]) for p in orphans_b] == [77001]

    # Post-teardown Case C: reparented sidecar spawned during this run whose parent exited and had PID recycled
    post_teardown_reparented = pre_spawn_table + [
        {
            "ProcessId": 88001,
            "ParentProcessId": 77001,
            "Name": "ks-sidecar.exe",
            "CommandLine": "ks-sidecar.exe",
            "CreationMs": root_ms + 120,
        },
        {
            "ProcessId": 77001,
            "ParentProcessId": 1000,
            "Name": "notepad.exe",
            "CommandLine": "notepad.exe",
            "CreationMs": root_ms + 5000,
        },
    ]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: post_teardown_reparented)
    orphans_c = desktop_smoke._find_orphan_processes(
        tracked,
        include_knowstar=False,
        preexisting_procs=preexisting_procs,
        run_start_ms=root_ms,
    )
    assert [int(p["ProcessId"]) for p in orphans_c] == [88001]


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_desktop_smoke_process_tracking_handles_recycled_child_pid_and_missing_creation_ms(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    root_pid = 51000
    root_ms = 3_000_000
    pre_spawn_table = [
        {
            "ProcessId": 52000,
            "ParentProcessId": 1000,
            "Name": "old_unrelated.exe",
            "CreationMs": 2_500_000,
        }
    ]
    preexisting_procs = desktop_smoke._snapshot_preexisting_procs(pre_spawn_table)

    # Genuine child gets PID 52000 after old_unrelated.exe exited, so same PID but newer CreationMs
    live_table = [
        {"ProcessId": root_pid, "ParentProcessId": 1000, "Name": "knowstar.exe", "CreationMs": root_ms},
        {"ProcessId": 52000, "ParentProcessId": root_pid, "Name": "ks-sidecar.exe", "CreationMs": root_ms + 40},
    ]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: live_table)
    tracked = desktop_smoke._collect_descendant_pids(
        root_pid,
        preexisting_procs=preexisting_procs,
        min_creation_ms=root_ms - 5,
    )
    assert tracked == {(root_pid, root_ms), (52000, root_ms + 40)}

    # Synthetic data lacking CreationMs remains backward-compatible
    no_ts_table = [
        {"ProcessId": 10, "ParentProcessId": 1, "Name": "knowstar.exe"},
        {"ProcessId": 20, "ParentProcessId": 10, "Name": "ks-sidecar.exe"},
    ]
    monkeypatch.setattr(desktop_smoke, "list_all_processes", lambda: no_ts_table)
    tracked_no_ts = desktop_smoke._collect_descendant_pids(10)
    assert tracked_no_ts == {(10, None), (20, None)}
    orphans_no_ts = desktop_smoke._find_orphan_processes(tracked_no_ts, include_knowstar=True)
    assert [int(p["ProcessId"]) for p in orphans_no_ts] == [10, 20]


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_smoke_paths_follow_custom_cargo_target_and_packaged_resources(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    import json
    import subprocess

    target = tmp_path / "custom target"

    def metadata(command, **kwargs):
        assert command[1] == "metadata"
        return subprocess.CompletedProcess(
            command, 0, stdout=json.dumps({"target_directory": str(target)})
        )

    monkeypatch.setattr(desktop_smoke.subprocess, "run", metadata)
    assert desktop_smoke._desktop_exe_path(False) == target / "debug" / "knowstar.exe"
    bundle = target / "release" / "sidecar"
    nested = bundle / "ks-sidecar" / "ks-sidecar.exe"
    nested.parent.mkdir(parents=True)
    nested.touch()
    assert desktop_smoke._release_sidecar_path() == nested
    direct = bundle / "ks-sidecar.exe"
    direct.touch()
    assert desktop_smoke._release_sidecar_path() == direct


@pytest.mark.m6
@pytest.mark.desktop_smoke
@pytest.mark.tier2
def test_smoke_temp_override_only_cleans_owned_subdirectory(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setenv("KNOWSTAR_SMOKE_TMP", str(tmp_path))
    original = tmp_path / "keep.txt"
    original.write_text("keep", encoding="utf8")
    created = desktop_smoke._make_smoke_tmp_dir()
    assert created.parent == tmp_path
    desktop_smoke._cleanup_tmp_dir(created)
    assert not created.exists() and original.read_text(encoding="utf8") == "keep"
