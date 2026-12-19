"""Static cross-stack contract tests for M4-B, M5-B, and M6-B completion items.

All file reads occur inside test functions so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import re

import pytest

try:
    from .test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _resolve_commands_path,
        _strip_rust_comments,
    )
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _resolve_commands_path,
        _strip_rust_comments,
    )

TEMPLATE_SLUGS = (
    "flashcards",
    "quiz",
    "concept-map",
    "timeline",
    "step-derivation",
    "param-explorer",
    "comparison-table",
    "mindmap",
)

ALLOWED_XML_NAMESPACES = {
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/Math/MathML",
    "http://www.w3.org/1999/xlink",
    "http://www.w3.org/XML/1998/namespace",
}

M4B_COMMANDS = (
    "interactive_template_list",
    "interactive_template_save",
    "interactive_template_delete",
    "interactive_artifact_create",
    "interactive_artifact_repair",
    "tutor_save_to_note",
    "flashcard_create",
)

M5B_COMMANDS = (
    "skill_export_ksskill",
    "skill_import_ksskill",
)

M6B_COMMANDS = (
    "diagnostics_export_bundle",
    "app_check_update",
)


@pytest.mark.m4
@pytest.mark.contracts
@pytest.mark.tier1
def test_m4b_interactive_templates_staged_assets_and_parity() -> None:
    """Verify 8 staged HTML templates + schemas + sandbox-libs exist, are offline, and match dist/ if built."""
    pkg_dir = REPO_ROOT / "packages" / "interactive-templates"
    assets_dir = SRC_TAURI / "assets" / "interactive-templates"
    dist_dir = pkg_dir / "dist"
    schemas_dir = pkg_dir / "schemas"

    assert assets_dir.is_dir(), f"Missing staged interactive templates directory: {assets_dir}"
    staged_htmls = sorted(p.name for p in assets_dir.glob("*.html"))
    expected_htmls = sorted(f"{slug}.html" for slug in TEMPLATE_SLUGS)
    assert staged_htmls == expected_htmls, f"Staged HTML mismatch: {staged_htmls} vs {expected_htmls}"

    for runtime_asset in ("runtime.js", "runtime.css"):
        runtime_path = assets_dir / runtime_asset
        assert runtime_path.is_file() and runtime_path.stat().st_size > 0, (
            f"Missing staged unified runtime asset: {runtime_path}"
        )
        runtime_text = runtime_path.read_text(encoding="utf-8")
        urls = re.findall(r"https?://[^\s\"'`<>\\)]+", runtime_text, flags=re.IGNORECASE)
        disallowed = [u for u in urls if u not in ALLOWED_XML_NAMESPACES]
        assert disallowed == [], f"{runtime_asset} contains external URLs: {disallowed}"
        if runtime_asset == "runtime.js":
            assert "</script" not in runtime_text.lower(), "runtime.js must escape </script"
        else:
            assert "data:font/woff2;base64," in runtime_text, "runtime.css must inline KaTeX woff2 fonts"
            assert "</style" not in runtime_text.lower(), "runtime.css must escape </style"
        dist_runtime = dist_dir / runtime_asset
        if dist_runtime.is_file():
            assert dist_runtime.read_text(encoding="utf-8") == runtime_text, (
                f"Staged {runtime_asset} is out of sync with packages/interactive-templates/dist/{runtime_asset}"
            )

    for slug in TEMPLATE_SLUGS:
        schema_path = schemas_dir / f"{slug}.schema.json"
        assert schema_path.is_file(), f"Missing schema file: {schema_path}"
        json.loads(schema_path.read_text(encoding="utf-8"))

        html_path = assets_dir / f"{slug}.html"
        html = html_path.read_text(encoding="utf-8")
        assert '<script type="application/json" id="ks-data">' in html, (
            f"{slug}.html must contain #ks-data JSON script mount"
        )
        assert f'data-ks-template="{slug}"' in html, (
            f"{slug}.html must declare data-ks-template=\"{slug}\""
        )
        assert 'ks-lib://interactive-runtime' in html, (
            f"{slug}.html must reference shared ks-lib://interactive-runtime"
        )
        urls = re.findall(r"https?://[^\s\"'`<>\\)]+", html, flags=re.IGNORECASE)
        disallowed = [u for u in urls if u not in ALLOWED_XML_NAMESPACES]
        assert disallowed == [], f"{slug}.html contains external URLs: {disallowed}"

        dist_html = dist_dir / f"{slug}.html"
        if dist_html.is_file():
            assert dist_html.read_text(encoding="utf-8") == html, (
                f"Staged {slug}.html is out of sync with packages/interactive-templates/dist/{slug}.html"
            )

    libs_dir = SRC_TAURI / "assets" / "sandbox-libs"
    for lib_file in ("katex.js", "katex.css", "chart.js", "d3.js", "mermaid.js", "matter.js"):
        p = libs_dir / lib_file
        assert p.is_file() and p.stat().st_size > 0, f"Missing sandbox lib asset: {p}"

    katex_css = (libs_dir / "katex.css").read_text(encoding="utf-8")
    assert not re.search(r"url\(\s*['\"]?fonts/", katex_css, flags=re.IGNORECASE), (
        "katex.css must inline or strip relative fonts/ URLs so CSP font-src data: never errors"
    )


@pytest.mark.m4
@pytest.mark.contracts
@pytest.mark.tier1
def test_m4b_sandbox_csp_and_capabilities_isolation() -> None:
    """Verify tauri.conf.json CSP allows ks-sandbox frame-src, capabilities grants zero sandbox IPC, and SandboxFrame is strict."""
    conf = json.loads((SRC_TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
    csp = conf["app"]["security"]["csp"]
    assert "default-src 'self'" in csp
    assert "frame-src" in csp
    assert "ks-sandbox:" in csp
    assert "http://ks-sandbox.localhost" in csp

    cap_raw = (SRC_TAURI / "capabilities" / "default.json").read_text(encoding="utf-8")
    cap = json.loads(cap_raw)
    assert cap["windows"] == ["main"]
    assert "ks-sandbox" not in cap_raw.lower(), (
        "capabilities/default.json must NEVER grant any permissions or remote access to ks-sandbox"
    )

    sandbox_frame = (DESKTOP_DIR / "src" / "components" / "SandboxFrame.tsx").read_text(encoding="utf-8")
    assert 'sandbox="allow-scripts"' in sandbox_frame
    for forbidden in (
        "allow-same-origin",
        "allow-top-navigation",
        "allow-popups",
        "allow-forms",
        "allow-modals",
        "srcdoc",
    ):
        assert forbidden not in sandbox_frame, (
            f"SandboxFrame.tsx must NEVER use {forbidden}"
        )

    lib_rs_clean = _strip_rust_comments((SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8"))
    assert 'register_uri_scheme_protocol("ks-sandbox"' in lib_rs_clean, (
        "lib.rs must register the custom ks-sandbox URI scheme protocol"
    )


@pytest.mark.m4
@pytest.mark.m5
@pytest.mark.m6
@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m4b_m5b_m6b_migration_ipc_and_dto_parity() -> None:
    """Verify migration 0008, 3-way IPC parity, DTO fields, error codes, updater safety, and CI readiness."""
    mig_path = SRC_TAURI / "migrations" / "0008_interactive_and_skills.sql"
    assert mig_path.is_file(), f"Missing migration 0008: {mig_path}"
    sql_norm = " ".join(mig_path.read_text(encoding="utf-8").lower().split())
    assert "create table if not exists interactive_template" in sql_norm
    assert "alter table tutor_message add column auto_selected_skills_json" in sql_norm

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0008_interactive_and_skills.sql" in db_rs and (
        re.search(r"version:\s*8\b", db_rs) or "(8," in db_rs
    )

    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_rs_path = _resolve_commands_path()

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_rs_path)

    for cmd in (*M4B_COMMANDS, *M5B_COMMANDS, *M6B_COMMANDS):
        assert cmd in ts_cmds, f"Command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"Command missing in lib.rs: {cmd}"
        assert cmd in rust_declared, f"Command missing in commands.rs: {cmd}"

    # Verify DTO parity across Rust & TS
    dto_sources = [
        (SRC_TAURI / "src" / "interactive" / "types.rs", (
            "InteractiveTemplateView",
            "InteractiveTemplateDetail",
            "SaveInteractiveTemplateInput",
            "CreateInteractiveArtifactInput",
            "SandboxRuntimeError",
            "InteractiveRepairResult",
        )),
        (SRC_TAURI / "src" / "tutor" / "types.rs", (
            "TutorSendInput",
            "LlmDonePayload",
            "TutorMessage",
        )),
        (SRC_TAURI / "src" / "tutor" / "repo.rs", ("TutorSaveToNoteInput",)),
        (SRC_TAURI / "src" / "learning" / "review.rs", ("CreateFlashcardInput",)),
        (SRC_TAURI / "src" / "skills" / "package.rs", (
            "SkillPackageExportResult",
            "SkillPackageImportResult",
        )),
        (SRC_TAURI / "src" / "diagnostics.rs", ("DiagnosticsExportResult",)),
        (SRC_TAURI / "src" / "updater.rs", ("UpdateCheckResult",)),
        (SRC_TAURI / "src" / "settings.rs", ("AppSettings",)),
    ]
    for rust_file, struct_names in dto_sources:
        for sname in struct_names:
            ts_fields = _extract_ts_interface_fields(ipc_ts, sname)
            rs_fields = _extract_rust_struct_fields(rust_file, sname)
            assert ts_fields == rs_fields, (
                f"DTO field mismatch for {sname}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
            )

    # Error codes & locale parity
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")
    en_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8")))
    for code in ("template_not_found", "sandbox_invalid", "repair_limit_exceeded", "package_invalid"):
        assert f'"{code}"' in error_rs, f"error.rs missing {code}"
        assert f"errors.{code}" in en_flat, f"en-US.json missing errors.{code}"
        assert f"errors.{code}" in zh_flat, f"zh-CN.json missing errors.{code}"

    # ExportFormat::Html <-> TS ExportFormat "html" parity
    export_mod_rs = _strip_rust_comments((SRC_TAURI / "src" / "export" / "mod.rs").read_text(encoding="utf-8"))
    assert re.search(r"pub\s+enum\s+ExportFormat\s*\{[^}]*\bHtml\b", export_mod_rs, re.DOTALL), (
        "ExportFormat::Html missing in src/export/mod.rs"
    )
    assert re.search(r'export\s+type\s+ExportFormat\s*=[^;]*?"html"', ipc_ts, re.DOTALL), (
        'ExportFormat "html" missing in src/lib/ipc.ts'
    )

    # Updater safety in tauri.conf.json & CI rust job readiness
    conf = json.loads((SRC_TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
    assert conf["bundle"].get("createUpdaterArtifacts") is False
    assert "updater" not in conf.get("plugins", {}), (
        "tauri.conf.json must omit plugins.updater by default so unconfigured local builds never fail"
    )
    ci_yml = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    assert "cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml" in ci_yml
