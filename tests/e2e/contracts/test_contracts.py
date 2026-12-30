"""Static cross-stack contract and repository governance E2E tests.

Covers M0-01, M0-03, M0-04, M0-11, M0-12, M0-13 (baseline) and M1-07, M1-08, M1-10, M1-12
(gated behind m1_sidecar / m1_rust / m1_frontend markers).
Uses Python 3.12 stdlib only (no PyYAML dependency required).
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[3]
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"
SRC_TAURI = DESKTOP_DIR / "src-tauri"
SIDECAR_DIR = REPO_ROOT / "sidecar"

def test_single_instance_guard_applies_to_installed_and_test_builds() -> None:
    startup = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    blocker = "KNOWSTAR_DISABLE_SINGLE_INSTANCE"
    assert blocker not in startup
    assert startup.index("tauri_plugin_single_instance::init(") < startup.index(".setup(")
    for script in ["tests/e2e/desktop_smoke.py", "scripts/check_windows_installer.py"]:
        assert blocker not in (REPO_ROOT / script).read_text(encoding="utf-8")


M0_COMMANDS = [
    "app_info",
    "settings_get",
    "settings_set",
    "providers_list",
    "provider_upsert",
    "provider_delete",
    "provider_test",
    "provider_fetch_models",
    "provider_set_model_caps",
    "sidecar_ping",
]

M1_COMMANDS = [
    "course_list",
    "course_create",
    "course_update",
    "course_delete",
    "course_promote",
    "material_import",
    "material_list",
    "material_get",
    "material_delete",
    "material_move_to_course",
    "material_read_bytes",
    "material_read_slide_image",
    "rag_search",
    "plan_list",
    "plan_upsert",
    "plan_delete",
]

M0_ERROR_CODES = [
    "provider_not_found",
    "no_api_key",
    "role_not_configured",
    "auth",
    "http",
    "network",
    "sidecar_unavailable",
    "db",
    "keyring",
    "invalid_input",
    "cancelled",
    "unknown",
]

M1_ERROR_CODES = [
    "file_not_found",
    "unsupported_format",
    "legacy_format_needs_libreoffice",
    "parse_failed",
    "ocr_failed",
    "embed_failed",
    "course_not_found",
    "material_not_found",
    "plan_not_found",
]


def _flatten_keys(obj: dict, prefix: str = "") -> dict[str, str]:
    out: dict[str, str] = {}
    for k, v in obj.items():
        full = f"{prefix}.{k}" if prefix else k
        if isinstance(v, dict):
            out.update(_flatten_keys(v, full))
        else:
            out[full] = str(v)
    return out


def _extract_placeholders(text: str) -> list[str]:
    return sorted(re.findall(r"\{\{(\w+)\}\}", text))


_CHAR_LITERAL_RE = re.compile(r"b?'(?:[^'\\\n]|\\(?:[^\n]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'")
_RAW_STR_RE = re.compile(r'(?:b|c)?r(#*)"')


def _strip_rust_comments(text: str, *, blank_strings: bool = False) -> str:
    """Strip Rust // and nested /* ... */ comments while respecting string and char literals."""
    out: list[str] = []
    n = len(text)
    pos = 0
    while pos < n:
        ch = text[pos]
        if ch == "/" and pos + 1 < n and text[pos + 1] == "/":
            end = text.find("\n", pos)
            if end == -1:
                out.append(" " * (n - pos))
                break
            out.append(" " * (end - pos))
            pos = end
            continue
        if ch == "/" and pos + 1 < n and text[pos + 1] == "*":
            depth = 1
            pos += 2
            out.append("  ")
            while pos < n and depth > 0:
                if text[pos] == "/" and pos + 1 < n and text[pos + 1] == "*":
                    depth += 1
                    out.append("  ")
                    pos += 2
                elif text[pos] == "*" and pos + 1 < n and text[pos + 1] == "/":
                    depth -= 1
                    out.append("  ")
                    pos += 2
                else:
                    out.append("\n" if text[pos] == "\n" else " ")
                    pos += 1
            continue
        if ch in ("r", "b", "c") and (pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] == "_")):
            rm = _RAW_STR_RE.match(text, pos)
            if rm:
                hashes = rm.group(1)
                close_delim = '"' + hashes
                close_idx = text.find(close_delim, rm.end())
                end_pos = n if close_idx == -1 else close_idx + len(close_delim)
                if blank_strings:
                    inner = text[rm.end() : (n if close_idx == -1 else close_idx)]
                    out.append(text[pos : rm.end()])
                    out.append("".join("\n" if c == "\n" else " " for c in inner))
                    if close_idx != -1:
                        out.append(close_delim)
                else:
                    out.append(text[pos:end_pos])
                pos = end_pos
                continue
            if ch in ("b", "c") and pos + 1 < n and text[pos + 1] == '"':
                out.append(ch)
                pos += 1
                ch = '"'
        if ch == '"':
            start = pos
            pos += 1
            while pos < n:
                if text[pos] == "\\":
                    pos = min(pos + 2, n)
                elif text[pos] == '"':
                    pos += 1
                    break
                else:
                    pos += 1
            if blank_strings:
                inner = text[start + 1 : pos - 1] if text[pos - 1 : pos] == '"' else text[start + 1 : pos]
                out.append('"')
                out.append("".join("\n" if c == "\n" else " " for c in inner))
                if text[pos - 1 : pos] == '"':
                    out.append('"')
            else:
                out.append(text[start:pos])
            continue
        if ch == "'" or (ch == "b" and pos + 1 < n and text[pos + 1] == "'" and (pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] == "_"))):
            cm = _CHAR_LITERAL_RE.match(text, pos)
            if cm:
                if blank_strings:
                    lit = cm.group(0)
                    if lit.startswith("b'"):
                        out.append("b'" + " " * (len(lit) - 3) + "'")
                    else:
                        out.append("'" + " " * (len(lit) - 2) + "'")
                else:
                    out.append(cm.group(0))
                pos = cm.end()
                continue
        out.append(ch)
        pos += 1
    return "".join(out)


def _strip_ts_comments(text: str, *, blank_strings: bool = False) -> str:
    """Strip TS // and /* ... */ comments while respecting single/double/template strings."""
    out: list[str] = []
    n = len(text)
    pos = 0
    while pos < n:
        ch = text[pos]
        if ch == "/" and pos + 1 < n and text[pos + 1] == "/":
            end = text.find("\n", pos)
            if end == -1:
                out.append(" " * (n - pos))
                break
            out.append(" " * (end - pos))
            pos = end
            continue
        if ch == "/" and pos + 1 < n and text[pos + 1] == "*":
            end = text.find("*/", pos + 2)
            end_pos = n if end == -1 else end + 2
            out.append("".join("\n" if c == "\n" else " " for c in text[pos:end_pos]))
            pos = end_pos
            continue
        if ch in ('"', "'", "`"):
            quote = ch
            start = pos
            pos += 1
            while pos < n:
                if text[pos] == "\\":
                    pos = min(pos + 2, n)
                elif text[pos] == quote:
                    pos += 1
                    break
                else:
                    pos += 1
            if blank_strings:
                inner = text[start + 1 : pos - 1] if text[pos - 1 : pos] == quote else text[start + 1 : pos]
                out.append(quote)
                out.append("".join("\n" if c == "\n" else " " for c in inner))
                if text[pos - 1 : pos] == quote:
                    out.append(quote)
            else:
                out.append(text[start:pos])
            continue
        out.append(ch)
        pos += 1
    return "".join(out)


def _bracket_delta_outside_literals(line_no_comments: str) -> int:
    """Return net [ minus ] count on a comment-stripped Rust line, ignoring string/char literals."""
    blanked = _strip_rust_comments(line_no_comments, blank_strings=True)
    return blanked.count("[") - blanked.count("]")


def _extract_rust_registered_commands(lib_rs_text: str) -> set[str]:
    cleaned = _strip_rust_comments(lib_rs_text, blank_strings=True)
    m = re.search(r"tauri::generate_handler!\s*\[", cleaned)
    assert m, "tauri::generate_handler![] macro not found in lib.rs"
    start = m.end()
    depth = 1
    pos = start
    while pos < len(cleaned) and depth > 0:
        ch = cleaned[pos]
        if ch == "[":
            depth += 1
        elif ch == "]":
            depth -= 1
        pos += 1
    assert depth == 0, "Unterminated tauri::generate_handler![] macro in lib.rs"
    body = cleaned[start : pos - 1]
    return set(re.findall(r"(?:[a-zA-Z0-9_]+::\s*)+([a-zA-Z0-9_]+)", body))


def _resolve_commands_path() -> Path:
    single = SRC_TAURI / "src" / "commands.rs"
    return single if single.is_file() else SRC_TAURI / "src" / "commands"


def _read_rust_path_text(path: Path) -> str:
    if path.is_file():
        return path.read_text(encoding="utf-8")
    return "\n".join(f.read_text(encoding="utf-8") for f in sorted(path.rglob("*.rs")))


def _extract_rust_tauri_commands(commands_dir_or_file: Path) -> set[str]:
    if not commands_dir_or_file.exists() and commands_dir_or_file.name == "commands.rs":
        commands_dir_or_file = commands_dir_or_file.with_suffix("")
    files = [commands_dir_or_file] if commands_dir_or_file.is_file() else sorted(commands_dir_or_file.rglob("*.rs"))
    names: set[str] = set()
    pattern = re.compile(
        r"#\[tauri::command(?:\([^)]*\))?\](?:\s*#\[[^\]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-zA-Z0-9_]+)"
    )
    for f in files:
        cleaned = _strip_rust_comments(f.read_text(encoding="utf-8"), blank_strings=False)
        names.update(pattern.findall(cleaned))
    return names


def _extract_ts_invoked_commands(ipc_ts_text: str) -> set[str]:
    return set(re.findall(r'invoke(?:<[^>]+>)?\(\s*"([a-zA-Z0-9_]+)"', ipc_ts_text))


# ---------------------------------------------------------------------------
# M0 Baseline Governance & Contract Tests
# ---------------------------------------------------------------------------


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_01_workspace_docs_and_governance() -> None:
    """T1-M0-01: Verify AGPL-3.0 license, workspace files, bilingual READMEs, CONTRIBUTING, and templates."""
    pkg = json.loads((REPO_ROOT / "package.json").read_text(encoding="utf-8"))
    assert pkg["name"] == "knowstar-monorepo"
    assert pkg["private"] is True
    assert pkg["license"] == "AGPL-3.0-only"
    for script in ("dev", "build", "lint", "typecheck", "test"):
        assert script in pkg["scripts"], f"Missing root script: {script}"

    ws = (REPO_ROOT / "pnpm-workspace.yaml").read_text(encoding="utf-8")
    assert "apps/*" in ws and "packages/*" in ws

    license_txt = (REPO_ROOT / "LICENSE").read_text(encoding="utf-8")
    assert "GNU AFFERO GENERAL PUBLIC LICENSE" in license_txt
    assert "Version 3" in license_txt

    for doc in ("README.md", "README.en.md", "CONTRIBUTING.md"):
        p = REPO_ROOT / doc
        assert p.is_file() and p.stat().st_size > 100, f"Missing or empty governance doc: {doc}"

    readme_zh = (REPO_ROOT / "README.md").read_text(encoding="utf-8")
    readme_en = (REPO_ROOT / "README.en.md").read_text(encoding="utf-8")
    assert "AGPL-3.0" in readme_zh and "AGPL-3.0" in readme_en

    gitignore = (REPO_ROOT / ".gitignore").read_text(encoding="utf-8")
    for pattern in ("node_modules", "target/", ".venv/", "sidecar/build/", "sidecar/dist/"):
        assert pattern in gitignore, f"Expected .gitignore pattern missing: {pattern}"


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_03_bilingual_locale_parity_and_m0_error_codes() -> None:
    """T1-M0-03 (static): Verify zh-CN and en-US key parity, placeholder parity, and all 12 M0 error codes."""
    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))

    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys())

    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key]), (
            f"Placeholder mismatch for key {key}"
        )

    for code in M0_ERROR_CODES:
        assert f"errors.{code}" in en_flat, f"Missing M0 error key in en-US.json: {code}"
        assert f"errors.{code}" in zh_flat, f"Missing M0 error key in zh-CN.json: {code}"


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_04_typed_ipc_and_rust_command_parity() -> None:
    """T1-M0-04: Verify all 12 M0 commands align across ipc.ts, commands.rs, lib.rs, and error.rs."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_path = SRC_TAURI / "src" / "commands.rs"
    if not commands_path.exists():
        commands_path = SRC_TAURI / "src" / "commands"
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_path)

    for cmd in M0_COMMANDS:
        assert cmd in ts_cmds, f"M0 command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M0 command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"M0 command missing #[tauri::command] fn: {cmd}"

    for code in M0_ERROR_CODES:
        assert f'"{code}"' in error_rs, f"M0 error code missing in error.rs: {code}"


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_11_tauri_config_capabilities_and_icons() -> None:
    """T1-M0-11: Validate tauri.conf.json, tauri.release.conf.json, capabilities/default.json, and icons."""
    conf = json.loads((SRC_TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
    assert conf["productName"] == "KnowStar"
    assert conf["identifier"] == "dev.knowstar.app"
    assert set(conf["bundle"]["targets"]) >= {"nsis", "dmg", "app"}
    assert conf["bundle"]["licenseFile"] == "../../../LICENSE"
    assert set(conf["bundle"]["windows"]["nsis"]["languages"]) >= {"SimpChinese", "English"}
    csp = conf["app"]["security"]["csp"]
    assert "default-src 'self'" in csp

    for icon_rel in conf["bundle"]["icon"]:
        icon_path = SRC_TAURI / icon_rel
        assert icon_path.is_file() and icon_path.stat().st_size > 0, f"Missing/empty icon: {icon_rel}"

    rel_conf = json.loads((SRC_TAURI / "tauri.release.conf.json").read_text(encoding="utf-8"))
    resources = rel_conf["bundle"]["resources"]
    assert "../../../sidecar/dist/ks-sidecar/" in resources
    assert resources["../../../sidecar/dist/ks-sidecar/"] == "sidecar/"

    cap = json.loads((SRC_TAURI / "capabilities" / "default.json").read_text(encoding="utf-8"))
    assert "main" in cap["windows"]
    for perm in ("core:default", "opener:default", "log:default"):
        assert perm in cap["permissions"]


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_12_python_sidecar_package_and_build_spec() -> None:
    """T1-M0-12 (static): Verify sidecar pyproject.toml, rpc.py methods, and build.py --onedir."""
    pyproject = tomllib.loads((SIDECAR_DIR / "pyproject.toml").read_text(encoding="utf-8"))
    assert pyproject["project"]["name"] == "ks-sidecar"
    assert ">=3.12" in pyproject["project"]["requires-python"]

    rpc_py = (SIDECAR_DIR / "ks_sidecar" / "rpc.py").read_text(encoding="utf-8")
    assert '"ping"' in rpc_py and '"shutdown"' in rpc_py

    build_py = (SIDECAR_DIR / "build.py").read_text(encoding="utf-8")
    assert "ks-sidecar" in build_py
    if "--onedir" not in build_py:
        spec_path = SIDECAR_DIR / "ks-sidecar.spec"
        assert "ks-sidecar.spec" in build_py and spec_path.is_file(), (
            "build.py must either pass --onedir or invoke ks-sidecar.spec"
        )
        spec_txt = spec_path.read_text(encoding="utf-8")
        assert "exclude_binaries=True" in spec_txt
        assert "COLLECT(" in spec_txt
        assert "name='ks-sidecar'" in spec_txt or 'name="ks-sidecar"' in spec_txt


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_m0_13_ci_and_release_workflows() -> None:
    """T1-M0-13: Validate .github/workflows/ci.yml and release.yml structure and commands."""
    ci_yml = (REPO_ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    assert re.search(r"^\s*frontend:", ci_yml, re.MULTILINE)
    assert re.search(r"^\s*rust:", ci_yml, re.MULTILINE)
    assert re.search(r"^\s*sidecar:", ci_yml, re.MULTILINE)
    assert "pnpm lint" in ci_yml and "pnpm typecheck" in ci_yml and "pnpm test" in ci_yml
    assert "cargo test --workspace --locked" in ci_yml
    assert "cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets" in ci_yml
    assert "uv run pytest" in ci_yml and "uv run python build.py" in ci_yml

    rel_yml = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
    assert '"v*"' in rel_yml or "'v*'" in rel_yml or "v*" in rel_yml
    assert "runs-on: windows-2022" in ci_yml
    for workflow in (ci_yml, rel_yml):
        assert "python scripts/check_windows_installer.py" in workflow
    for runner in ("windows-2022", "macos-15", "macos-15-intel"):
        assert runner in rel_yml, f"Release matrix missing {runner}"
    assert "--config src-tauri/tauri.release.conf.json" in rel_yml
    assert "uv run python build.py" in rel_yml
    for workflow in (ci_yml, rel_yml):
        gate = workflow.index("cargo test --workspace --locked")
        assert workflow.index("uv sync --project sidecar --frozen") < gate
        assert workflow.index("uv run python scripts/fetch-export-bins.py") < gate
        assert "uv run python tests/e2e/manifest.py" in workflow


# ---------------------------------------------------------------------------
# M1 Contract Tests (Gated by m1_* markers — never faked as pass at M0)
# ---------------------------------------------------------------------------


@pytest.mark.m1_sidecar
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_07_gitignore_excludes_model_weights() -> None:
    """M1-07 (governance): Ensure large model weights (bge-m3, RapidOCR) are excluded from Git."""
    gitignore = (REPO_ROOT / ".gitignore").read_text(encoding="utf-8")
    for required in ("sidecar/models/", "*.onnx", "*.bin", "*.safetensors"):
        assert required in gitignore, f"Missing model-weight exclusion in .gitignore: {required}"


@pytest.mark.m1_sidecar
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_02_04_07_sidecar_rpc_exports_m1_methods() -> None:
    """Verify slimmed sidecar rpc.py registers PDF parse + embed while OCR, non-PDF parsers, and model downloader live in pure Rust."""
    rpc_py = (SIDECAR_DIR / "ks_sidecar" / "rpc.py").read_text(encoding="utf-8")
    for method in ('"ping"', '"shutdown"', '"parse"', '"embed"'):
        assert method in rpc_py, f"Sidecar RPC missing retained method: {method}"
    for migrated in ('"ocr"', '"rerank"', '"export_anki"', '"download_models"', '"prepare_image"'):
        assert migrated not in rpc_py, f"Migrated method {migrated} must not remain in sidecar rpc.py"
    assert "data" in rpc_py, "Sidecar _error_response must support optional `data` field for structured errors"

    ocr_rs = (SRC_TAURI / "src" / "ocr" / "mod.rs").read_text(encoding="utf-8")
    assert "recognize_image_for_state" in ocr_rs and "inject_pdf_ocr_pages" in ocr_rs
    parsers_rs = (SRC_TAURI / "src" / "parsers" / "mod.rs").read_text(encoding="utf-8")
    assert "parse_non_pdf_document" in parsers_rs and "prepare_vision_image" in parsers_rs

    tauri_conf = json.loads((SRC_TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
    assert tauri_conf["bundle"]["windows"]["nsis"]["compression"] == "lzma"
    rel_conf = json.loads((SRC_TAURI / "tauri.release.conf.json").read_text(encoding="utf-8"))
    assert rel_conf["bundle"]["resources"]["binaries/*"] is None
    full_conf = json.loads((SRC_TAURI / "tauri.full.conf.json").read_text(encoding="utf-8"))
    assert full_conf["bundle"]["resources"]["binaries/*"] == "binaries/"


@pytest.mark.m1_rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_08_migration_0002_schema_present() -> None:
    """M1-08 (static): Verify 0002_m1.sql defines required tables and virtual tables."""
    mig_path = SRC_TAURI / "migrations" / "0002_m1.sql"
    assert mig_path.is_file(), f"Missing M1 migration: {mig_path}"
    sql = mig_path.read_text(encoding="utf-8")
    for entity in ("course", "material", "section", "chunk", "chunk_fts", "chunk_vec", "study_plan", "plan_material"):
        assert re.search(rf"\b{entity}\b", sql, re.IGNORECASE), f"0002_m1.sql missing table {entity}"
    assert "fts5" in sql.lower() and "trigram" in sql.lower()
    assert "vec0" in sql.lower() and "1024" in sql


@pytest.mark.m1_rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_10_rust_commands_and_error_codes_parity() -> None:
    """T1-M1-10-5 (Rust): Verify all 16 M1 commands and 9 M1 error codes exist in Rust backend."""
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_path = SRC_TAURI / "src" / "commands.rs"
    if not commands_path.exists():
        commands_path = SRC_TAURI / "src" / "commands"
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")

    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_path)

    for cmd in M1_COMMANDS:
        assert cmd in rust_registered, f"M1 command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"M1 command missing #[tauri::command] fn: {cmd}"

    for code in M1_ERROR_CODES:
        assert f'"{code}"' in error_rs, f"M1 error code missing in error.rs: {code}"


@pytest.mark.m1_frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_10_12_frontend_ipc_and_i18n_parity() -> None:
    """T1-M1-10-5 / T1-M1-12-6: Verify all 16 M1 IPC wrappers and 9 M1 error translations in TS + locales."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    for cmd in M1_COMMANDS:
        assert cmd in ts_cmds, f"M1 command missing in ipc.ts: {cmd}"

    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys())
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key])

    for code in M1_ERROR_CODES:
        assert f"errors.{code}" in en_flat, f"Missing M1 error translation in en-US.json: {code}"
        assert f"errors.{code}" in zh_flat, f"Missing M1 error translation in zh-CN.json: {code}"


def _snake_to_camel(name: str) -> str:
    parts = name.split("_")
    return parts[0] + "".join(p[:1].upper() + p[1:] for p in parts[1:])


def _split_top_level_commas(clause: str) -> list[str]:
    parts: list[str] = []
    angle_d = 0
    paren_d = 0
    brack_d = 0
    brace_d = 0
    start = 0
    for idx, ch in enumerate(clause):
        if ch == "<":
            angle_d += 1
        elif ch == ">" and not (idx > 0 and clause[idx - 1] == "="):
            if angle_d > 0:
                angle_d -= 1
        elif ch == "(":
            paren_d += 1
        elif ch == ")" and paren_d > 0:
            paren_d -= 1
        elif ch == "[":
            brack_d += 1
        elif ch == "]" and brack_d > 0:
            brack_d -= 1
        elif ch == "{":
            brace_d += 1
        elif ch == "}" and brace_d > 0:
            brace_d -= 1
        elif ch == "," and angle_d == 0 and paren_d == 0 and brack_d == 0 and brace_d == 0:
            parts.append(clause[start:idx])
            start = idx + 1
    parts.append(clause[start:])
    return parts


def _extract_ts_interface_fields(
    ts_text: str,
    iface_name: str,
    _visited: frozenset[str] | None = None,
) -> set[str]:
    visited = _visited or frozenset()
    if iface_name in visited:
        return set()
    cleaned = _strip_ts_comments(ts_text, blank_strings=False)
    blanked = _strip_ts_comments(cleaned, blank_strings=True)

    m_head = re.search(
        rf"\bexport\s+interface\s+{re.escape(iface_name)}\b",
        blanked,
    )
    assert m_head, f"TS interface {iface_name} not found in ipc.ts"

    pos = m_head.end()
    n = len(blanked)
    while pos < n and blanked[pos].isspace():
        pos += 1

    if pos < n and blanked[pos] == "<":
        angle_depth = 0
        while pos < n:
            ch = blanked[pos]
            if ch == "<":
                angle_depth += 1
            elif ch == ">" and not (pos > 0 and blanked[pos - 1] == "="):
                angle_depth -= 1
                if angle_depth == 0:
                    pos += 1
                    break
            pos += 1
        assert angle_depth == 0, f"Unterminated generic parameters in TS interface {iface_name}"
        while pos < n and blanked[pos].isspace():
            pos += 1

    extends_clause = ""
    ext_m = re.match(r"extends\b", blanked[pos:])
    if ext_m:
        pos += ext_m.end()
        ext_start = pos
        angle_d = 0
        paren_d = 0
        brack_d = 0
        while pos < n:
            ch = blanked[pos]
            if ch == "<":
                angle_d += 1
            elif ch == ">" and not (pos > 0 and blanked[pos - 1] == "="):
                if angle_d > 0:
                    angle_d -= 1
            elif ch == "(":
                paren_d += 1
            elif ch == ")" and paren_d > 0:
                paren_d -= 1
            elif ch == "[":
                brack_d += 1
            elif ch == "]" and brack_d > 0:
                brack_d -= 1
            elif ch == "{" and angle_d == 0 and paren_d == 0 and brack_d == 0:
                break
            pos += 1
        extends_clause = cleaned[ext_start:pos]

    assert pos < n and blanked[pos] == "{", f"TS interface {iface_name} missing opening brace"
    start = pos + 1

    fields: set[str] = set()
    if extends_clause:
        next_visited = visited | {iface_name}
        for raw_base in _split_top_level_commas(extends_clause):
            base_name = re.sub(r"<.*>$", "", raw_base.strip(), flags=re.DOTALL).strip()
            if base_name and re.search(rf"\bexport\s+interface\s+{re.escape(base_name)}\b", blanked):
                fields.update(_extract_ts_interface_fields(cleaned, base_name, next_visited))

    depth = 1
    pos = start
    while pos < n and depth > 0:
        if blanked[pos] == "{":
            depth += 1
        elif blanked[pos] == "}":
            depth -= 1
        pos += 1
    assert depth == 0, f"Unterminated TS interface {iface_name}"
    body = cleaned[start : pos - 1]
    body_blanked = blanked[start : pos - 1]

    brace_depth = 0
    for line, line_blanked in zip(body.splitlines(), body_blanked.splitlines()):
        rem = line
        rem_blanked = line_blanked
        while rem:
            if brace_depth > 0:
                close_idx = None
                for idx, c in enumerate(rem_blanked):
                    if c == "{":
                        brace_depth += 1
                    elif c == "}":
                        brace_depth -= 1
                        if brace_depth == 0:
                            close_idx = idx
                            break
                if close_idx is None:
                    rem = ""
                    rem_blanked = ""
                    break
                rem = rem[close_idx + 1 :]
                rem_blanked = rem_blanked[close_idx + 1 :]
                continue

            lead = len(rem) - len(rem.lstrip(" \t;,"))
            if lead:
                rem = rem[lead:]
                rem_blanked = rem_blanked[lead:]
            if not rem:
                break

            fm = re.match(r"^(?:readonly\s+)?([a-zA-Z0-9_]+)\??\s*:", rem)
            if fm:
                fields.add(fm.group(1))

            angle_d = 0
            paren_d = 0
            brack_d = 0
            split_idx = None
            for idx, c in enumerate(rem_blanked):
                if c == "{":
                    brace_depth += 1
                elif c == "}":
                    if brace_depth > 0:
                        brace_depth -= 1
                elif brace_depth == 0:
                    if c == "<":
                        angle_d += 1
                    elif c == ">" and not (idx > 0 and rem_blanked[idx - 1] == "="):
                        if angle_d > 0:
                            angle_d -= 1
                    elif c == "(":
                        paren_d += 1
                    elif c == ")" and paren_d > 0:
                        paren_d -= 1
                    elif c == "[":
                        brack_d += 1
                    elif c == "]" and brack_d > 0:
                        brack_d -= 1
                    elif c in (";", ",") and angle_d == 0 and paren_d == 0 and brack_d == 0:
                        split_idx = idx
                        break
            if split_idx is not None:
                rem = rem[split_idx + 1 :]
                rem_blanked = rem_blanked[split_idx + 1 :]
            else:
                break
    return fields


def _extract_inner_struct_name(type_expr: str) -> str | None:
    expr = type_expr.strip().rstrip(",").strip()
    while expr.startswith("Option<") and expr.endswith(">"):
        expr = expr[len("Option<") : -1].strip()
    while expr.startswith("Box<") and expr.endswith(">"):
        expr = expr[len("Box<") : -1].strip()
    expr = re.sub(r"<.*>$", "", expr).strip()
    if "::" in expr:
        expr = expr.split("::")[-1].strip()
    return expr if re.match(r"^[A-Za-z_][A-Za-z0-9_]*$", expr) else None


def _collect_preceding_rust_attrs(text: str, blanked: str, struct_start: int) -> str:
    pos = struct_start
    chunks: list[str] = []
    while pos > 0:
        while pos > 0 and blanked[pos - 1].isspace():
            pos -= 1
        if pos == 0 or blanked[pos - 1] != "]":
            break
        end = pos
        depth = 0
        pos -= 1
        while pos >= 0:
            if blanked[pos] == "]":
                depth += 1
            elif blanked[pos] == "[":
                depth -= 1
                if depth == 0:
                    break
            pos -= 1
        if depth != 0:
            break
        if pos > 0 and blanked[pos - 1] == "#" and not (pos >= 2 and blanked[pos - 2] == "!"):
            attr_start = pos - 1
            chunks.append(text[attr_start:end])
            pos = attr_start
        else:
            break
    chunks.reverse()
    return "\n".join(chunks)


def _find_top_level_comma(text_blanked: str, start_idx: int) -> int | None:
    angle_d = 0
    paren_d = 0
    brack_d = 0
    brace_d = 0
    for idx in range(start_idx, len(text_blanked)):
        ch = text_blanked[idx]
        if ch == "<":
            angle_d += 1
        elif ch == ">" and not (idx > 0 and text_blanked[idx - 1] == "="):
            if angle_d > 0:
                angle_d -= 1
        elif ch == "(":
            paren_d += 1
        elif ch == ")" and paren_d > 0:
            paren_d -= 1
        elif ch == "[":
            brack_d += 1
        elif ch == "]" and brack_d > 0:
            brack_d -= 1
        elif ch == "{":
            brace_d += 1
        elif ch == "}" and brace_d > 0:
            brace_d -= 1
        elif ch == "," and angle_d == 0 and paren_d == 0 and brack_d == 0 and brace_d == 0:
            return idx
    return None


def _extract_rust_struct_fields_from_texts(
    texts: list[str],
    blanked_texts: list[str],
    struct_name: str,
    *,
    require_camel_case: bool = True,
    _visited: frozenset[str] | None = None,
) -> set[str] | None:
    visited = _visited or frozenset()
    if struct_name in visited:
        return set()

    struct_re = re.compile(
        rf"(?<![A-Za-z0-9_])((?:pub(?:\([^)]*\))?\s+)?struct\s+{re.escape(struct_name)}\b[^{{;]*\{{)",
        re.DOTALL,
    )

    for text, blanked in zip(texts, blanked_texts):
        for m in struct_re.finditer(blanked):
            decl = m.group(1)
            attrs = _collect_preceding_rust_attrs(text, blanked, m.start(1))
            if require_camel_case:
                if not re.match(r"^pub\s+struct\b", decl):
                    continue
                if not re.search(r'rename_all\s*=\s*"camelCase"', attrs):
                    continue
                camel_case = True
            else:
                camel_case = bool(re.search(r'rename_all\s*=\s*"camelCase"', attrs))

            start = m.end()
            depth = 1
            pos = start
            while pos < len(blanked) and depth > 0:
                ch = blanked[pos]
                if ch == "{":
                    depth += 1
                elif ch == "}":
                    depth -= 1
                pos += 1
            assert depth == 0, f"Unterminated Rust struct {struct_name}"
            body = text[start : pos - 1]
            body_blanked = blanked[start : pos - 1]

            fields: set[str] = set()
            pending_attrs: list[str] = []
            pending_attrs_blanked: list[str] = []
            attr_bracket_depth = 0

            for line, line_blanked in zip(body.splitlines(), body_blanked.splitlines()):
                rem = line.strip()
                if not rem:
                    continue
                rem_blanked = line_blanked.strip()

                while rem:
                    if attr_bracket_depth > 0:
                        close_idx = None
                        for idx, c in enumerate(rem_blanked):
                            if c == "[":
                                attr_bracket_depth += 1
                            elif c == "]":
                                attr_bracket_depth -= 1
                                if attr_bracket_depth == 0:
                                    close_idx = idx
                                    break
                        if close_idx is None:
                            pending_attrs.append(rem)
                            pending_attrs_blanked.append(rem_blanked)
                            rem = ""
                            rem_blanked = ""
                            break
                        pending_attrs.append(rem[: close_idx + 1])
                        pending_attrs_blanked.append(rem_blanked[: close_idx + 1])
                        rem = rem[close_idx + 1 :].lstrip()
                        rem_blanked = rem_blanked[close_idx + 1 :].lstrip()
                        continue

                    if rem.startswith("#["):
                        consumed_inline = False
                        while rem.startswith("#["):
                            d = 0
                            end_idx = None
                            for idx, c in enumerate(rem_blanked):
                                if c == "[":
                                    d += 1
                                elif c == "]":
                                    d -= 1
                                    if d == 0:
                                        end_idx = idx
                                        break
                            if end_idx is None:
                                pending_attrs.append(rem)
                                pending_attrs_blanked.append(rem_blanked)
                                attr_bracket_depth = rem_blanked.count("[") - rem_blanked.count("]")
                                consumed_inline = True
                                break
                            pending_attrs.append(rem[: end_idx + 1])
                            pending_attrs_blanked.append(rem_blanked[: end_idx + 1])
                            rem = rem[end_idx + 1 :].lstrip()
                            rem_blanked = rem_blanked[end_idx + 1 :].lstrip()
                        if consumed_inline or not rem:
                            break

                    fm = re.match(r"^(?:pub(?:\([^)]*\))?\s+)?([a-zA-Z0-9_]+)\s*:", rem)
                    if fm:
                        attr_blob = " ".join(pending_attrs)
                        attr_blob_blanked = " ".join(pending_attrs_blanked)
                        pending_attrs.clear()
                        pending_attrs_blanked.clear()
                        comma_idx = _find_top_level_comma(rem_blanked, fm.end())
                        if not re.search(r"\bskip(?:_serializing)?\b", attr_blob_blanked):
                            if re.search(r"\bflatten\b", attr_blob_blanked):
                                type_expr = rem[fm.end() : comma_idx] if comma_idx is not None else rem[fm.end() :]
                                inner_name = _extract_inner_struct_name(type_expr)
                                if inner_name:
                                    inner_fields = _extract_rust_struct_fields_from_texts(
                                        texts,
                                        blanked_texts,
                                        inner_name,
                                        require_camel_case=False,
                                        _visited=visited | {struct_name},
                                    )
                                    if inner_fields is not None:
                                        fields.update(inner_fields)
                            else:
                                rm = re.search(r'rename\s*=\s*"([^"]+)"', attr_blob)
                                if rm:
                                    fields.add(rm.group(1))
                                else:
                                    fname = fm.group(1)
                                    fields.add(_snake_to_camel(fname) if camel_case else fname)
                        if comma_idx is not None:
                            rem = rem[comma_idx + 1 :].lstrip()
                            rem_blanked = rem_blanked[comma_idx + 1 :].lstrip()
                        else:
                            break
                    else:
                        pending_attrs.clear()
                        pending_attrs_blanked.clear()
                        break
            return fields

    return None


def _extract_rust_struct_fields(rust_source: str | Path, struct_name: str) -> set[str]:
    if isinstance(rust_source, Path):
        files = [rust_source] if rust_source.is_file() else sorted(rust_source.rglob("*.rs"))
        raw_texts = [f.read_text(encoding="utf-8") for f in files]
    else:
        raw_texts = [rust_source]

    texts = [_strip_rust_comments(t, blank_strings=False) for t in raw_texts]
    blanked_texts = [_strip_rust_comments(t, blank_strings=True) for t in texts]
    fields = _extract_rust_struct_fields_from_texts(
        texts,
        blanked_texts,
        struct_name,
        require_camel_case=True,
    )
    if fields is None:
        raise AssertionError(f'Rust #[serde(rename_all = "camelCase")] pub struct {struct_name} not found')
    return fields


def _extract_ts_import_event_variants(ts_text: str) -> dict[str, set[str]]:
    m = re.search(r"export\s+type\s+ImportEvent\s*=(.*?)\n\s*\n", ts_text, re.DOTALL)
    assert m, "TS ImportEvent union not found in ipc.ts"
    variants: dict[str, set[str]] = {}
    for block in re.finditer(r"\{\s*type:\s*\"([a-z]+)\"(.*?)\}", m.group(1), re.DOTALL):
        vtype = block.group(1)
        keys = set(re.findall(r";\s*([a-zA-Z0-9_]+)\s*:", block.group(2)))
        variants[vtype] = keys
    return variants


def _extract_rust_import_event_variants(rust_text: str) -> dict[str, set[str]]:
    m = re.search(
        r"#\[serde\(tag\s*=\s*\"type\",\s*rename_all\s*=\s*\"lowercase\",\s*rename_all_fields\s*=\s*\"camelCase\"\)\]\s*pub\s+enum\s+ImportEvent\s*\{(.*?)\n\}",
        rust_text,
        re.DOTALL,
    )
    assert m, "Rust ImportEvent enum with expected serde tag/rename attributes not found"
    variants: dict[str, set[str]] = {}
    for block in re.finditer(r"([A-Z][a-zA-Z0-9]*)\s*\{(.*?)\}", m.group(1), re.DOTALL):
        vtype = block.group(1).lower()
        keys = {_snake_to_camel(f) for f in re.findall(r"([a-z0-9_]+)\s*:", block.group(2))}
        variants[vtype] = keys
    return variants


@pytest.mark.m1_rust
@pytest.mark.m1_frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m1_10_struct_and_event_field_parity() -> None:
    """T1-M1-10-5 / T1-M1-12-6: Verify camelCase struct & ImportEvent field parity between ipc.ts and Rust."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    materials_rs = (SRC_TAURI / "src" / "materials" / "mod.rs").read_text(encoding="utf-8")
    search_rs = (SRC_TAURI / "src" / "rag" / "search.rs").read_text(encoding="utf-8")

    for struct_name in ("Course", "Material", "SectionNode", "SlideImage", "MaterialDetail", "StudyPlanInput", "StudyPlan"):
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(materials_rs, struct_name)
        assert ts_fields == rs_fields, f"Field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"

    ts_hit_fields = _extract_ts_interface_fields(ipc_ts, "SearchHit")
    rs_hit_fields = _extract_rust_struct_fields(search_rs, "SearchHit")
    assert ts_hit_fields == rs_hit_fields, f"Field mismatch for SearchHit: ts={sorted(ts_hit_fields)} vs rs={sorted(rs_hit_fields)}"

    ts_ev = _extract_ts_import_event_variants(ipc_ts)
    rs_ev = _extract_rust_import_event_variants(materials_rs)
    assert ts_ev == rs_ev, f"ImportEvent mismatch: ts={ts_ev} vs rs={rs_ev}"


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_all_tauri_commands_parity_across_rust_and_ts() -> None:
    """Full-crate IPC parity: every #[tauri::command] under src-tauri/src matches lib.rs generate_handler! and src/lib/*.ts invoke()."""
    lib_dir = DESKTOP_DIR / "src" / "lib"
    ts_sources = [
        _strip_ts_comments(p.read_text(encoding="utf-8"))
        for p in sorted(lib_dir.glob("*.ts"))
        if not p.name.endswith((".test.ts", ".spec.ts", ".d.ts"))
    ]
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")

    ts_cmds: set[str] = set()
    for ts_text in ts_sources:
        ts_cmds.update(_extract_ts_invoked_commands(ts_text))
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(SRC_TAURI / "src")

    assert len(rust_declared) >= 140, f"Expected at least 140 Tauri commands, found {len(rust_declared)}"
    assert rust_declared == rust_registered, (
        f"Rust #[tauri::command] vs lib.rs mismatch: "
        f"only_in_declared={sorted(rust_declared - rust_registered)}, "
        f"only_in_lib={sorted(rust_registered - rust_declared)}"
    )
    assert rust_registered == ts_cmds, (
        f"lib.rs vs src/lib/*.ts mismatch: "
        f"only_in_rust={sorted(rust_registered - ts_cmds)}, "
        f"only_in_ts={sorted(ts_cmds - rust_registered)}"
    )


EXPECTED_AGENT_IDS = {
    "feynman-examiner",
    "misconception-diagnostician",
    "socratic-coach",
    "workspace-agent",
}


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_wave1_to_3_migrations_agents_and_v2_ipc_parity() -> None:
    """Verify the three teaching agents and the proposal-only workspace agent."""
    mig_10 = SRC_TAURI / "migrations" / "0010_agent_runtime_and_mastery.sql"
    mig_11 = SRC_TAURI / "migrations" / "0011_research_workbench.sql"
    mig_12 = SRC_TAURI / "migrations" / "0012_agent_memory_and_research_lifecycle.sql"
    assert mig_10.is_file(), f"Missing migration 0010: {mig_10}"
    assert mig_11.is_file(), f"Missing migration 0011: {mig_11}"
    assert mig_12.is_file(), f"Missing migration 0012: {mig_12}"

    sql_10 = " ".join(mig_10.read_text(encoding="utf-8").lower().split())
    assert "awaiting_approval" in sql_10
    assert "create table if not exists learning_evidence" in sql_10
    assert "flawed_rule" in sql_10 and "invariant_rule" in sql_10 and "verified_by_attempt_id" in sql_10

    sql_11 = " ".join(mig_11.read_text(encoding="utf-8").lower().split())
    for tbl in (
        "research_charter",
        "research_screening",
        "paper_evidence",
        "result_fact",
        "manuscript_section",
        "claim_audit",
    ):
        assert f"create table if not exists {tbl}" in sql_11, f"0011 missing table {tbl}"

    sql_12 = " ".join(mig_12.read_text(encoding="utf-8").lower().split())
    for tbl in (
        "agent_memories",
        "research_dataset_spec",
        "research_experiment_plan",
    ):
        assert f"create table if not exists {tbl}" in sql_12, f"0012 missing table {tbl}"
    assert "epistemic_mode" in sql_12, "0012 missing research_charter.epistemic_mode column"
    for idx_name in (
        "idx_agent_memories_scope",
        "idx_research_dataset_spec_project",
        "idx_research_experiment_plan_project",
        "idx_chunk_material_ord",
        "idx_artifact_course_active_created",
        "idx_artifact_material_active_created",
        "idx_rpp_project_role",
    ):
        assert idx_name in sql_12, f"0012 missing index {idx_name}"

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0010_agent_runtime_and_mastery.sql" in db_rs and (
        re.search(r"version:\s*10\b", db_rs) or "(10," in db_rs
    ), "db.rs must register migration version 10 (0010_agent_runtime_and_mastery.sql)"
    assert "0011_research_workbench.sql" in db_rs and (
        re.search(r"version:\s*11\b", db_rs) or "(11," in db_rs
    ), "db.rs must register migration version 11 (0011_research_workbench.sql)"
    assert "0012_agent_memory_and_research_lifecycle.sql" in db_rs and (
        re.search(r"version:\s*12\b", db_rs) or "(12," in db_rs
    ), "db.rs must register migration version 12 (0012_agent_memory_and_research_lifecycle.sql)"

    agents_dir = REPO_ROOT / "agents"
    assert agents_dir.is_dir(), f"Missing agents directory: {agents_dir}"
    disk_agents = {p.name for p in agents_dir.iterdir() if p.is_dir()}
    assert disk_agents == EXPECTED_AGENT_IDS, (
        f"agents/* mismatch: got={sorted(disk_agents)} expected={sorted(EXPECTED_AGENT_IDS)}"
    )
    for agent_id in sorted(EXPECTED_AGENT_IDS):
        yaml_path = agents_dir / agent_id / "agent.yaml"
        assert yaml_path.is_file(), f"Missing agent.yaml: {yaml_path}"
        yaml_txt = yaml_path.read_text(encoding="utf-8")
        assert re.search(rf"^id:\s*{re.escape(agent_id)}\s*$", yaml_txt, re.MULTILINE), (
            f"agent.yaml id mismatch in {yaml_path}"
        )
        for lang in ("zh-CN", "en-US"):
            prompt_path = agents_dir / agent_id / "prompts" / f"{lang}.md.j2"
            assert prompt_path.is_file(), f"Missing prompt template: {prompt_path}"

    agent_reg_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "agents" / "registry.rs").read_text(encoding="utf-8")
    )
    registered_agents = set(re.findall(r'id:\s*"([^"]+)"', agent_reg_rs))
    assert registered_agents == EXPECTED_AGENT_IDS, (
        f"agents/registry.rs mismatch: got={sorted(registered_agents)} expected={sorted(EXPECTED_AGENT_IDS)}"
    )
    workspace = (agents_dir / "workspace-agent" / "agent.yaml").read_text(encoding="utf-8")
    assert re.findall(r"^\s*-\s+(\S+)\s*$", workspace, re.MULTILINE) == ["workspace_propose"]
    assert re.search(r"^\s*max_tool_calls:\s*1\s*$", workspace, re.MULTILINE)
    assert "0025_workspace_agent.sql" in db_rs
    assert re.search(r"version:\s*25\b", db_rs)

    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    rust_registered = _extract_rust_registered_commands(lib_rs)

    agent_ts = _strip_ts_comments((DESKTOP_DIR / "src" / "lib" / "agentIpc.ts").read_text(encoding="utf-8"))
    agent_ts_cmds = _extract_ts_invoked_commands(agent_ts)
    agent_rs_cmds = _extract_rust_tauri_commands(SRC_TAURI / "src" / "tutor" / "agent_commands.rs")
    assert len(agent_rs_cmds) >= 6
    for expected_agent_cmd in (
        "agent_memories_list",
        "agent_memory_upsert",
        "agent_memory_delete",
        "agent_memories_clear",
    ):
        assert expected_agent_cmd in agent_ts_cmds, f"agentIpc.ts missing {expected_agent_cmd}"
    assert agent_ts_cmds == agent_rs_cmds
    assert agent_rs_cmds <= rust_registered
    assert not any(cmd.startswith("research_") for cmd in rust_registered)
    for removed in ("features/research", "lib/researchIpc.ts", "lib/researchWorkbenchIpc.ts"):
        path = DESKTOP_DIR / "src" / removed
        assert not path.is_file() and not any(p.is_file() for p in path.rglob("*"))



@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_p0_2_pdf_annotations_migration_csp_and_ipc_parity() -> None:
    """Verify P0-2 migration 0013, ks-material URI scheme + CSP, and material_annotation IPC parity."""
    mig_13 = SRC_TAURI / "migrations" / "0013_material_annotations.sql"
    assert mig_13.is_file(), f"Missing migration 0013: {mig_13}"
    sql_13 = " ".join(mig_13.read_text(encoding="utf-8").lower().split())
    assert "create table if not exists material_annotation" in sql_13
    assert "idx_material_annotation_mat_page" in sql_13

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0013_material_annotations.sql" in db_rs and (
        re.search(r"version:\s*13\b", db_rs) or "(13," in db_rs
    ), "db.rs must register migration version 13 (0013_material_annotations.sql)"

    conf = json.loads((SRC_TAURI / "tauri.conf.json").read_text(encoding="utf-8"))
    csp = conf["app"]["security"]["csp"]
    assert "ks-material:" in csp and "http://ks-material.localhost" in csp, (
        "tauri.conf.json CSP connect-src must allow ks-material: and http://ks-material.localhost"
    )

    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    assert 'register_uri_scheme_protocol("ks-material"' in lib_rs
    rust_registered = _extract_rust_registered_commands(lib_rs)

    ann_ts_path = DESKTOP_DIR / "src" / "lib" / "materialAnnotationsIpc.ts"
    ann_rs_path = SRC_TAURI / "src" / "materials" / "annotations.rs"
    assert ann_ts_path.is_file(), f"Missing {ann_ts_path}"
    assert ann_rs_path.is_file(), f"Missing {ann_rs_path}"

    ann_ts = _strip_ts_comments(ann_ts_path.read_text(encoding="utf-8"))
    ann_ts_cmds = _extract_ts_invoked_commands(ann_ts)
    ann_rs_cmds = _extract_rust_tauri_commands(ann_rs_path)
    expected_ann_cmds = {
        "material_annotations_list",
        "material_annotation_create",
        "material_annotation_update",
        "material_annotation_delete",
    }
    assert ann_ts_cmds == expected_ann_cmds
    assert ann_rs_cmds == expected_ann_cmds
    assert ann_rs_cmds <= rust_registered

    ann_rs_text = ann_rs_path.read_text(encoding="utf-8")
    for struct_name in (
        "MaterialAnnotation",
        "MaterialAnnotationCreateInput",
        "MaterialAnnotationUpdateInput",
    ):
        ts_fields = _extract_ts_interface_fields(ann_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(ann_rs_text, struct_name)
        assert ts_fields == rs_fields, (
            f"Field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_p0_3_home_dashboard_summary_ipc_parity() -> None:
    """Verify P0-3 home_dashboard_summary command and struct field parity across Rust and TS."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_rs = _resolve_commands_path()
    home_summary_rs = (SRC_TAURI / "src" / "home_summary.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(_strip_ts_comments(ipc_ts))
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_rs)

    assert "home_dashboard_summary" in ts_cmds
    assert "home_dashboard_summary" in rust_registered
    assert "home_dashboard_summary" in rust_declared

    for struct_name in ("HomeDashboardSummary",):
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(home_summary_rs, struct_name)
        assert ts_fields == rs_fields, (
            f"Field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )


@pytest.mark.baseline
@pytest.mark.contracts
@pytest.mark.tier1
def test_p1_4_backup_and_remote_sync_ipc_parity() -> None:
    """Verify P1-4 encrypted backup & remote sync commands, struct field parity, and locale keys."""
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    rust_registered = _extract_rust_registered_commands(lib_rs)

    backup_ts_path = DESKTOP_DIR / "src" / "lib" / "backupSyncIpc.ts"
    backup_rs_dir = SRC_TAURI / "src" / "backup"
    assert backup_ts_path.is_file(), f"Missing {backup_ts_path}"
    assert backup_rs_dir.is_dir(), f"Missing {backup_rs_dir}"

    backup_ts = _strip_ts_comments(backup_ts_path.read_text(encoding="utf-8"))
    backup_ts_cmds = _extract_ts_invoked_commands(backup_ts)
    backup_rs_cmds = _extract_rust_tauri_commands(backup_rs_dir)

    expected_backup_cmds = {
        "backup_export_snapshot",
        "backup_inspect_snapshot",
        "backup_restore_snapshot",
        "sync_config_get",
        "sync_config_set",
        "sync_test_connection",
        "sync_push_snapshot",
        "sync_pull_snapshot",
    }
    assert backup_ts_cmds == expected_backup_cmds
    assert backup_rs_cmds == expected_backup_cmds
    assert backup_rs_cmds <= rust_registered

    for struct_name in (
        "BackupFileEntry",
        "BackupManifest",
        "BackupExportResult",
        "BackupRestoreResult",
        "RemoteSyncConfigView",
        "RemoteSyncConfigInput",
        "RemoteSyncTestResult",
        "RemoteSyncTransferResult",
    ):
        ts_fields = _extract_ts_interface_fields(backup_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(backup_rs_dir, struct_name)
        assert ts_fields == rs_fields, (
            f"Field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    assert "backupSync" in en["settings"]["tabs"]
    assert "backupSync" in zh["settings"]["tabs"]
    assert "backupSync" in en["settings"]
    assert "backupSync" in zh["settings"]
