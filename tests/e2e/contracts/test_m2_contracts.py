"""Static cross-stack contract tests for M2 (M2-A..M2-D).

All file reads occur inside test functions so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import re
import tomllib
from pathlib import Path

import pytest

try:
    from .test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
    )
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        REPO_ROOT,
        SRC_TAURI,
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
    )

M2B_COMMANDS = [
    "skill_list",
    "skill_estimate_cost",
    "task_start_skill",
    "task_list",
    "task_get",
    "task_resume",
    "task_retry_failed",
    "task_cancel",
    "knowledge_points_list",
    "artifacts_list",
    "artifact_get",
    "artifact_delete",
    "chunks_resolve",
]

M2D_COMMANDS = [
    "export_artifact",
    "export_check_tools",
    "export_download_tools",
    "export_cancel_download",
]

M2B_STRUCTS = [
    "TaskView",
    "TaskDetailView",
    "CostEstimate",
    "KnowledgePointView",
    "ArtifactSummary",
    "ArtifactDetail",
    "ResolvedChunk",
]

M2D_STRUCTS = [
    "ExportArtifactRequest",
    "ExportResult",
    "ExportToolsStatus",
]


def _read_all_rust(dir_path: Path) -> str:
    return "\n".join(p.read_text(encoding="utf-8") for p in sorted(dir_path.rglob("*.rs")))


def _find_builtin_skills() -> dict[str, Path]:
    skills_dir = REPO_ROOT / "skills" / "builtin"
    found: dict[str, Path] = {}
    if not skills_dir.is_dir():
        return found
    for yaml_path in sorted(skills_dir.rglob("skill.yaml")):
        text = yaml_path.read_text(encoding="utf-8")
        m = re.search(r'^\s*id\s*:\s*["\']?([a-zA-Z0-9._-]+)["\']?', text, re.MULTILINE)
        if m:
            found[m.group(1)] = yaml_path.parent
    return found


@pytest.mark.m2a
@pytest.mark.m2
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2a_provider_kind_gateway_traits_and_errors() -> None:
    """M2-01 / M2-02: Verify ProviderKind, LLM Transport/ChatProvider traits, Anthropic/Gemini, repair, and i18n errors."""
    providers_rs = (SRC_TAURI / "src" / "providers.rs").read_text(encoding="utf-8")
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")

    for kind in ("deepseek", "openai_compatible", "anthropic", "gemini", "local", "chatgpt"):
        assert f'"{kind}"' in providers_rs, f"Missing ProviderKind '{kind}' in providers.rs"
        assert f'"{kind}"' in ipc_ts, f"Missing ProviderKind '{kind}' in ipc.ts"

    llm_dir = SRC_TAURI / "src" / "llm"
    assert llm_dir.is_dir(), f"Missing Rust llm module directory: {llm_dir}"
    llm_src = _read_all_rust(llm_dir)
    for required in (
        "trait Transport",
        "trait ChatProvider",
        "DirectHttpTransport",
        "AnthropicProvider",
        "GeminiProvider",
        "MAX_REPAIR_RETRIES",
        "complete_json_with_repair",
    ):
        assert required in llm_src, f"Missing '{required}' in src-tauri/src/llm/"

    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")
    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)

    assert sorted(en_flat.keys()) == sorted(zh_flat.keys()), "Locale key parity mismatch"
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key]), (
            f"Placeholder mismatch for {key}"
        )

    for code in ("rate_limited", "json_invalid"):
        assert f'"{code}"' in error_rs, f"Error code '{code}' missing in error.rs"
        assert f"errors.{code}" in en_flat, f"Error translation 'errors.{code}' missing in en-US.json"
        assert f"errors.{code}" in zh_flat, f"Error translation 'errors.{code}' missing in zh-CN.json"


@pytest.mark.m2b
@pytest.mark.m2
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2b_migration_0003_m2_schema_and_uuidv7_soft_delete() -> None:
    """M2-03: Verify 0003_m2.sql schema, migration registration, and UUIDv7 + soft-delete columns."""
    mig_path = SRC_TAURI / "migrations" / "0003_m2.sql"
    assert mig_path.is_file(), f"Missing M2 migration: {mig_path}"
    sql = mig_path.read_text(encoding="utf-8")
    db_rs = (SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8")
    assert "0003_m2.sql" in db_rs or "version: 3" in db_rs or "(3," in db_rs, (
        "db.rs must register migration version 3 (0003_m2.sql)"
    )

    all_tables = (
        "knowledge_point",
        "knowledge_point_chunk",
        "knowledge_point_prereq",
        "skill",
        "task",
        "task_step",
        "artifact",
        "artifact_section",
    )
    for table in all_tables:
        assert re.search(rf"\bCREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+{table}\b", sql, re.IGNORECASE), (
            f"0003_m2.sql missing table {table}"
        )

    soft_delete_tables = ("knowledge_point", "skill", "task", "artifact")
    for table in soft_delete_tables:
        m = re.search(
            rf"CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+{table}\s*\((.*?)\);",
            sql,
            re.IGNORECASE | re.DOTALL,
        )
        assert m, f"Could not inspect table definition for {table}"
        body = m.group(1).lower()
        assert "id text primary key" in " ".join(body.split()), f"{table} missing id TEXT PRIMARY KEY"
        assert "created_at" in body and "updated_at" in body, f"{table} missing created_at/updated_at"
        assert "deleted_at" in body, f"{table} missing soft-delete deleted_at column"


@pytest.mark.m2b
@pytest.mark.m2
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2b_skills_templates_and_minijinja_dep() -> None:
    """M2-04 / M2-06: Verify minijinja dependency, shared detail partials, and built-in M2 skills."""
    cargo = tomllib.loads((SRC_TAURI / "Cargo.toml").read_text(encoding="utf-8"))
    deps = cargo.get("dependencies", {})
    assert "minijinja" in deps, "Cargo.toml missing minijinja dependency"

    detail_dir = REPO_ROOT / "skills" / "_shared" / "detail"
    for tier in ("brief", "standard", "deep"):
        for lang in ("zh-CN", "en-US"):
            partial = detail_dir / f"{tier}.{lang}.md"
            assert partial.is_file() and partial.stat().st_size > 0, f"Missing detail partial: {partial}"

    skills = _find_builtin_skills()
    for skill_id in ("ks.learn.extract-kp", "ks.learn.lecture-notes"):
        assert skill_id in skills, f"Missing built-in M2 skill: {skill_id}"
        sdir = skills[skill_id]
        prompts = list(sdir.rglob("*.md.j2"))
        assert any(".zh-CN." in p.name for p in prompts), f"{skill_id} missing zh-CN .md.j2 template"
        assert any(".en-US." in p.name for p in prompts), f"{skill_id} missing en-US .md.j2 template"


@pytest.mark.m2b
@pytest.mark.m2
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2b_ipc_commands_and_error_codes_parity() -> None:
    """M2-07 / M2-08: Verify 13 M2-B commands, struct field parity, and task_interrupted error code."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    src_dir = SRC_TAURI / "src"
    error_rs = (src_dir / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(src_dir)

    for cmd in M2B_COMMANDS:
        assert cmd in ts_cmds, f"M2-B command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M2-B command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"M2-B command missing #[tauri::command] fn: {cmd}"

    for struct_name in M2B_STRUCTS:
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(src_dir, struct_name)
        assert ts_fields == rs_fields, (
            f"M2-B struct parity mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    assert '"task_interrupted"' in error_rs, "Error code 'task_interrupted' missing in error.rs"
    en_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8")))
    assert "errors.task_interrupted" in en_flat, "errors.task_interrupted missing in en-US.json"
    assert "errors.task_interrupted" in zh_flat, "errors.task_interrupted missing in zh-CN.json"


@pytest.mark.m2c
@pytest.mark.m2
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2c_doc_renderer_and_citation_jump_contract() -> None:
    """M2-09 / M2-10: Verify DocRenderer, CitationLink, mermaid dep, and locale parity."""
    doc_renderer = DESKTOP_DIR / "src" / "components" / "DocRenderer.tsx"
    citation_link = DESKTOP_DIR / "src" / "components" / "CitationLink.tsx"
    assert doc_renderer.is_file(), f"Missing DocRenderer.tsx: {doc_renderer}"
    assert citation_link.is_file(), f"Missing CitationLink.tsx: {citation_link}"

    pkg = json.loads((DESKTOP_DIR / "package.json").read_text(encoding="utf-8"))
    deps = {**pkg.get("dependencies", {}), **pkg.get("devDependencies", {})}
    assert "mermaid" in deps, "apps/desktop/package.json missing mermaid dependency"

    doc_plugins = DESKTOP_DIR / "src" / "components" / "docPlugins.ts"
    renderer_txt = doc_renderer.read_text(encoding="utf-8")
    combined_txt = renderer_txt + (
        "\n" + doc_plugins.read_text(encoding="utf-8") if doc_plugins.is_file() else ""
    )
    for token in ("cite", "ks-question", "NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"):
        assert token in combined_txt, f"DocRenderer.tsx / docPlugins.ts missing support indicator for '{token}'"

    en_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8")))
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys())
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key])


@pytest.mark.m2d
@pytest.mark.m2
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_m2d_export_ipc_assets_and_license_compliance() -> None:
    """M2-12..M2-15: Verify export IPC commands/structs, error code, assets, fetch script, and license notice."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    export_tools_ipc_ts = (DESKTOP_DIR / "src" / "lib" / "exportToolsIpc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    src_dir = SRC_TAURI / "src"
    error_rs = (src_dir / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts + "\n" + export_tools_ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(src_dir)

    for cmd in M2D_COMMANDS:
        assert cmd in ts_cmds, f"M2-D command missing in ipc.ts/exportToolsIpc.ts: {cmd}"
        assert cmd in rust_registered, f"M2-D command missing in lib.rs: {cmd}"
        assert cmd in rust_declared, f"M2-D command missing #[tauri::command] fn: {cmd}"

    discovery_rs = (src_dir / "export" / "discovery.rs").read_text(encoding="utf-8")
    assert "resolve_pandoc_with_data_dir" in discovery_rs and "resolve_typst_with_data_dir" in discovery_rs

    for struct_name in M2D_STRUCTS:
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(src_dir, struct_name)
        assert ts_fields == rs_fields, (
            f"M2-D struct parity mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    assert '"export_tool_missing"' in error_rs, "Error code 'export_tool_missing' missing in error.rs"
    assert '"export_failed"' in error_rs, "Error code 'export_failed' missing in error.rs"
    en_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8")))
    for err_key in ("errors.export_tool_missing", "errors.export_failed"):
        assert err_key in en_flat, f"Missing {err_key} in en-US.json"
        assert err_key in zh_flat, f"Missing {err_key} in zh-CN.json"

    assets_dir = SRC_TAURI / "assets"
    assert (assets_dir / "reference.docx").is_file(), f"Missing reference.docx under {assets_dir}"
    typ_files = list(assets_dir.rglob("*.typ"))
    assert typ_files, f"Missing .typ Typst template under {assets_dir}"
    assert (assets_dir / "pandoc" / "knowstar-typst.lua").is_file(), (
        f"Missing pandoc Lua filter under {assets_dir / 'pandoc'}"
    )

    fetch_scripts = list((REPO_ROOT / "scripts").glob("fetch-export-bins.*"))
    assert fetch_scripts, "Missing scripts/fetch-export-bins.* script"

    license_notice = REPO_ROOT / "LICENSE-THIRD-PARTY.md"
    assert license_notice.is_file(), f"Missing {license_notice}"
    notice_txt = license_notice.read_text(encoding="utf-8").lower()
    assert "pandoc" in notice_txt and "typst" in notice_txt
    assert "noto" in notice_txt or "sil" in notice_txt or "ofl" in notice_txt
