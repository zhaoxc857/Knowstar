"""Phase B M6 Live Windows Tauri + Sidecar Desktop Smoke E2E manifest entries (13 entries)."""

from __future__ import annotations

from typing import List

try:
    from .manifest import TestEntry
except ImportError:
    from manifest import TestEntry


M6_TESTS: List[TestEntry] = [
    # Tier 1 (5)
    TestEntry(
        "T1-M6-01",
        "M6-01",
        1,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t1_m6_01_sidecar_direct_ping_parse_shutdown",
        "Real Python sidecar direct ping, PDF parse, clean shutdown, and zero orphans",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-02",
        "M6-01",
        1,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t1_m6_02_tauri_desktop_boot_webview_and_ipc_smoke",
        "Real Tauri knowstar.exe boot, UIA window, WebView2 #root mount, and live IPC smoke",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-03",
        "M6-01",
        1,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t1_m6_03_desktop_export_tools_and_models_ready",
        "Live desktop verifies export tools (Typst/Pandoc) and bge-m3/OCR models readiness",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-04",
        "M6-01",
        1,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t1_m6_04_desktop_webview_mount_and_zero_console_errors",
        "Live WebView2 mounts #root cleanly with zero console errors or runtime exceptions",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-05",
        "M6-01",
        1,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t1_m6_05_desktop_bilingual_and_navigation_dom_ready",
        "Live desktop DOM renders bilingual navigation and routes cleanly",
        milestone="m6",
    ),
    # Tier 2 (5)
    TestEntry(
        "T2-M6-01",
        "M6-01",
        2,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t2_m6_01_desktop_clean_exit_zero_orphan_processes",
        "Real Tauri desktop clean WM_CLOSE shutdown leaves zero orphan processes",
        milestone="m6",
    ),
    TestEntry(
        "T2-M6-02",
        "M6-01",
        2,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t2_m6_02_smoke_rejects_foreign_port_1420_listener",
        "Desktop smoke preflight rejects foreign port 1420 listener cleanly",
        milestone="m6",
    ),
    TestEntry(
        "T2-M6-03",
        "M6-01",
        2,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t2_m6_03_smoke_missing_binary_raises_clean_error",
        "Missing knowstar/sidecar binary raises structured error without hanging",
        milestone="m6",
    ),
    TestEntry(
        "T2-M6-04",
        "M6-01",
        2,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t2_m6_04_smoke_temp_dir_isolated_from_repo",
        "Desktop smoke isolates data/WebView2 temp dirs outside repo and cleans up",
        milestone="m6",
    ),
    TestEntry(
        "T2-M6-05",
        "M6-01",
        2,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t2_m6_05_sidecar_concurrent_ping_during_parse_latency",
        "Real sidecar maintains <1s ping latency while parsing PDF concurrently",
        milestone="m6",
    ),
    # Tier 3 (1)
    TestEntry(
        "T3-M6-01",
        "M6-01",
        3,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t3_m6_01_rust_sidecar_and_webview_ipc_roundtrip",
        "Live Rust + Python Sidecar + WebView2 cross-layer IPC roundtrip",
        milestone="m6",
    ),
    # Tier 4 (2)
    TestEntry(
        "T4-M6-01",
        "M6-01",
        4,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t4_m6_01_live_desktop_end_to_end_boot_and_teardown",
        "Live Windows desktop end-to-end boot, full IPC readiness, and clean teardown",
        milestone="m6",
    ),
    TestEntry(
        "T4-M6-02",
        "M6-01",
        4,
        "full",
        "integration/test_desktop_smoke.py",
        "test_t4_m6_02_live_desktop_models_and_export_binaries_verified",
        "Live Windows desktop bundle verifies models dir and export binaries cleanly",
        milestone="m6",
    ),
    # -----------------------------------------------------------------------
    # M6-B: Onboarding, Diagnostics Bundle, Redaction & Updater Fallback
    # -----------------------------------------------------------------------
    TestEntry(
        "T1-M6-06",
        "M6-01",
        1,
        "frontend",
        "frontend/m0_baseline.test.tsx",
        "T1-M6-06:",
        "OnboardingModal 3-step flow, reopen from GeneralSettings, diagnostics export, and updater fallback",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-07",
        "M6-01",
        1,
        "rust",
        "rust_e2e/tests/m6_release_e2e.rs",
        "t1_m6b_01_diagnostics_redaction_rotation_zip_and_updater_fallback",
        "Panic/log secret redaction, 20MB rotation, diagnostics zip, onboarding_completed, and updater fallback",
        milestone="m6",
    ),
    TestEntry(
        "T1-M6-08",
        "M6-01",
        1,
        "contracts",
        "contracts/test_m4b_m5b_m6b_contracts.py",
        "test_m4b_m5b_m6b_migration_ipc_and_dto_parity",
        "Migration 0008, 12 new IPC commands, DTO parity, error codes, and updater safety contracts",
        milestone="m6",
    ),
]
