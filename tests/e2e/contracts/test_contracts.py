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
    "chat_start",
    "chat_cancel",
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


def _extract_rust_registered_commands(lib_rs_text: str) -> set[str]:
    m = re.search(r"tauri::generate_handler!\s*\[(.*?)\]", lib_rs_text, re.DOTALL)
    assert m, "tauri::generate_handler![] macro not found in lib.rs"
    body = m.group(1)
    return set(re.findall(r"commands::([a-zA-Z0-9_]+)", body))


def _extract_rust_tauri_commands(commands_dir_or_file: Path) -> set[str]:
    files = [commands_dir_or_file] if commands_dir_or_file.is_file() else sorted(commands_dir_or_file.rglob("*.rs"))
    names: set[str] = set()
    pattern = re.compile(r"#\[tauri::command\]\s*(?:pub\s+)?(?:async\s+)?fn\s+([a-zA-Z0-9_]+)")
    for f in files:
        names.update(pattern.findall(f.read_text(encoding="utf-8")))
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
    assert "cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml" in ci_yml
    assert "cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets" in ci_yml
    assert "uv run pytest" in ci_yml and "uv run python build.py" in ci_yml

    rel_yml = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
    assert '"v*"' in rel_yml or "'v*'" in rel_yml or "v*" in rel_yml
    for runner in ("windows-latest", "macos-14", "macos-15-intel"):
        assert runner in rel_yml, f"Release matrix missing {runner}"
    assert "--config src-tauri/tauri.release.conf.json" in rel_yml
    assert "uv run python build.py" in rel_yml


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
    """Verify sidecar rpc.py registers parse, ocr, and embed methods and data error payload."""
    rpc_py = (SIDECAR_DIR / "ks_sidecar" / "rpc.py").read_text(encoding="utf-8")
    for method in ('"parse"', '"ocr"', '"embed"'):
        assert method in rpc_py, f"Sidecar RPC missing M1 method: {method}"
    assert "data" in rpc_py, "Sidecar _error_response must support optional `data` field for -32010"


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


def _extract_ts_interface_fields(ts_text: str, iface_name: str) -> set[str]:
    m = re.search(rf"export\s+interface\s+{re.escape(iface_name)}\s*\{{(.*?)\}}", ts_text, re.DOTALL)
    assert m, f"TS interface {iface_name} not found in ipc.ts"
    fields: set[str] = set()
    for line in m.group(1).splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("//"):
            continue
        fm = re.match(r"^([a-zA-Z0-9_]+)\??\s*:", stripped)
        if fm:
            fields.add(fm.group(1))
    return fields


def _extract_rust_struct_fields(rust_text: str, struct_name: str) -> set[str]:
    m = re.search(
        rf"#\[serde\(rename_all\s*=\s*\"camelCase\"\)\]\s*pub\s+struct\s+{re.escape(struct_name)}\s*\{{(.*?)\}}",
        rust_text,
        re.DOTALL,
    )
    assert m, f"Rust #[serde(rename_all = \"camelCase\")] pub struct {struct_name} not found"
    fields: set[str] = set()
    for line in m.group(1).splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("//") or stripped.startswith("#["):
            continue
        fm = re.match(r"^(?:pub\s+)?([a-zA-Z0-9_]+)\s*:", stripped)
        if fm:
            fields.add(_snake_to_camel(fm.group(1)))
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
