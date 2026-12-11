"""Static cross-stack contract tests for R2 optimizations (binary PDF IPC, backend locale, i18n keys).

All file reads occur inside test functions so `pytest --collect-only` performs zero I/O.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest

try:
    from .test_contracts import (
        DESKTOP_DIR,
        SRC_TAURI,
        _extract_rust_struct_fields,
        _extract_ts_interface_fields,
        _flatten_keys,
        _strip_rust_comments,
        _strip_ts_comments,
    )
except ImportError:
    from test_contracts import (
        DESKTOP_DIR,
        SRC_TAURI,
        _extract_rust_struct_fields,
        _extract_ts_interface_fields,
        _flatten_keys,
        _strip_rust_comments,
        _strip_ts_comments,
    )


def _read_commands_source() -> str:
    commands_path = SRC_TAURI / "src" / "commands.rs"
    if commands_path.is_file():
        return _strip_rust_comments(commands_path.read_text(encoding="utf-8"))
    commands_dir = SRC_TAURI / "src" / "commands"
    parts = [f.read_text(encoding="utf-8") for f in sorted(commands_dir.rglob("*.rs"))]
    return _strip_rust_comments("\n".join(parts))


def _extract_ts_arrow_member(ts_source: str, member_name: str) -> tuple[str, str]:
    """Extract (return_annotation, arrow_body) for a property on `api = { ... }` safely across multi-line bodies."""
    m = re.search(
        rf"\b{re.escape(member_name)}\s*:\s*\(([^)]*)\)\s*(?::\s*([^=\n]+?))?\s*=>",
        ts_source,
        re.DOTALL,
    )
    assert m, f"{member_name} wrapper not found in ipc.ts"
    ret_ann = (m.group(2) or "").strip()

    pos = m.end()
    n = len(ts_source)
    paren = 0
    brace = 0
    bracket = 0
    in_quote: str | None = None
    escaped = False

    while pos < n:
        ch = ts_source[pos]
        if in_quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == in_quote:
                in_quote = None
            pos += 1
            continue

        if ch in ("'", '"', "`"):
            in_quote = ch
        elif ch == "(":
            paren += 1
        elif ch == ")" and paren > 0:
            paren -= 1
        elif ch == "{":
            brace += 1
        elif ch == "}":
            if brace == 0 and paren == 0 and bracket == 0:
                break
            if brace > 0:
                brace -= 1
        elif ch == "[":
            bracket += 1
        elif ch == "]" and bracket > 0:
            bracket -= 1
        elif ch == "," and paren == 0 and brace == 0 and bracket == 0:
            break
        pos += 1

    return ret_ann, ts_source[m.end() : pos].strip()


def _extract_ts_function_body(ts_source: str, fn_name: str) -> str:
    """Extract brace-balanced body for `function <fn_name>(...) { ... }` respecting strings."""
    m = re.search(
        rf"(?:export\s+)?function\s+{re.escape(fn_name)}\s*\([^)]*\)(?:\s*:\s*[^\{{\n]+)?\s*\{{",
        ts_source,
        re.DOTALL,
    )
    assert m, f"TS function {fn_name} not found"

    pos = m.end()
    n = len(ts_source)
    brace = 1
    in_quote: str | None = None
    escaped = False

    while pos < n and brace > 0:
        ch = ts_source[pos]
        if in_quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == in_quote:
                in_quote = None
            pos += 1
            continue

        if ch in ("'", '"', "`"):
            in_quote = ch
        elif ch == "{":
            brace += 1
        elif ch == "}":
            brace -= 1
        pos += 1

    assert brace == 0, f"Unterminated TS function body for {fn_name}"
    return ts_source[m.end() : pos - 1]


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_r2_03_1_binary_pdf_ipc_contract() -> None:
    """T1-R2-03-1: material_read_bytes keeps { id } arg, returns tauri::ipc::Response in Rust, and ArrayBuffer/Uint8Array in ipc.ts."""
    commands_rs = _read_commands_source()
    m_rust = re.search(
        r"#\[tauri::command[^\]]*\]\s*pub\s+(?:async\s+)?fn\s+material_read_bytes\s*\(([^)]*)\)\s*->\s*([^\{]+)\{",
        commands_rs,
        re.DOTALL,
    )
    assert m_rust, "material_read_bytes command not found in commands.rs"
    rust_params, rust_ret = m_rust.group(1), m_rust.group(2)
    assert re.search(r"\bid\s*:\s*String\b", rust_params), (
        f"material_read_bytes must keep `id: String` parameter, got: {rust_params.strip()}"
    )
    assert "tauri::ipc::Response" in rust_ret or "ipc::Response" in rust_ret, (
        f"material_read_bytes must return tauri::ipc::Response, got: {rust_ret.strip()}"
    )

    ipc_ts = _strip_ts_comments((DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8"))
    ret_ann, ts_body = _extract_ts_arrow_member(ipc_ts, "materialReadBytes")

    m_inv = re.search(
        r'\binvoke\s*<\s*([A-Za-z0-9_]+)\s*>\s*\(\s*"material_read_bytes"',
        ts_body,
        re.DOTALL,
    )
    assert m_inv, f"materialReadBytes must invoke<T>(\"material_read_bytes\", ...), got: {ts_body}"
    inv_type = m_inv.group(1)

    if inv_type == "ArrayBuffer":
        has_binary_channel = True
    else:
        pdf_ts = _strip_ts_comments((DESKTOP_DIR / "src" / "lib" / "pdf.ts").read_text(encoding="utf-8"))
        combined_ts = ipc_ts + "\n" + pdf_ts
        m_type = re.search(rf"(?:export\s+)?type\s+{re.escape(inv_type)}\s*=\s*([^;\n]+)", combined_ts)
        assert m_type and "ArrayBuffer" in m_type.group(1), (
            f"materialReadBytes invoke type {inv_type!r} must be ArrayBuffer or a union including ArrayBuffer, "
            f"got: {m_type.group(1) if m_type else None}"
        )
        m_helper = re.search(r"\.then\s*\(\s*([A-Za-z0-9_]+)\s*\)", ts_body)
        if m_helper:
            helper_name = m_helper.group(1)
            fn_body = _extract_ts_function_body(combined_ts, helper_name)
            assert "ArrayBuffer" in fn_body and "Uint8Array" in fn_body, (
                f"Helper {helper_name!r} in materialReadBytes must convert ArrayBuffer to Uint8Array"
            )
        else:
            assert "new Uint8Array" in ts_body, (
                f"materialReadBytes must convert {inv_type} to Uint8Array, got: {ts_body}"
            )
        has_binary_channel = True

    assert has_binary_channel
    assert "Promise<Uint8Array>" in ret_ann or "Uint8Array" in ts_body, (
        f"materialReadBytes must return Promise<Uint8Array> / wrap Uint8Array, got ret={ret_ann!r}, body={ts_body}"
    )
    assert re.search(r'"material_read_bytes"\s*,\s*\{\s*id(?:\s*:\s*[a-zA-Z0-9_]+)?\s*,?\s*\}', ts_body, re.DOTALL), (
        f"materialReadBytes must pass {{ id }} argument to material_read_bytes, got: {ts_body}"
    )


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_r2_07_1_backend_locale_contract_parity() -> None:
    """T1-R2-07-1: scheduler.rs & mindmap.rs support locale-aware rendering with commands.rs / ipc.ts parity."""
    commands_rs = _read_commands_source()
    scheduler_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "learning" / "scheduler.rs").read_text(encoding="utf-8")
    )
    mindmap_rs = _strip_rust_comments(
        (SRC_TAURI / "src" / "export" / "mindmap.rs").read_text(encoding="utf-8")
    )
    ipc_ts = _strip_ts_comments((DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8"))

    # 1. Scheduler must resolve locale (parameter or settings::get_settings) and localize Chinese stages
    assert (
        "settings::get_settings" in scheduler_rs
        or "get_settings" in scheduler_rs
        or re.search(r"pub\s+fn\s+plan_generate_schedule[^)]*\blocale\b", scheduler_rs)
    ), "scheduler.rs must resolve locale via settings or explicit locale parameter"
    for zh_stage in ("预习", "学习", "练习", "复习"):
        assert zh_stage in scheduler_rs, f"scheduler.rs missing localized zh-CN stage label: {zh_stage}"

    # If commands.rs exposes locale param on plan_generate_schedule, ipc.ts must forward it
    m_sched_cmd = re.search(
        r"pub\s+fn\s+plan_generate_schedule\s*\(([^)]*)\)", commands_rs, re.DOTALL
    )
    assert m_sched_cmd, "plan_generate_schedule command not found in commands.rs"
    if "locale" in m_sched_cmd.group(1):
        _, ts_sched_body = _extract_ts_arrow_member(ipc_ts, "planGenerateSchedule")
        assert re.search(
            r'invoke[^(]*\(\s*"plan_generate_schedule"\s*,.*\blocale\b',
            ts_sched_body,
            re.DOTALL,
        ), (
            "commands.rs plan_generate_schedule accepts locale, so ipc.ts planGenerateSchedule "
            f"must forward locale, got: {ts_sched_body}"
        )

    # 2. Mindmap must localize Prerequisites label and keep ExportMindmapRequest + locale parity
    assert "前置知识" in mindmap_rs, 'mindmap.rs must localize "Prerequisites" to "前置知识" for zh-CN'
    assert (
        "settings::get_settings" in mindmap_rs
        or "get_settings" in mindmap_rs
        or "req.locale" in mindmap_rs
    ), "mindmap.rs must resolve locale via settings or ExportMindmapRequest.locale"

    m_mm_cmd = re.search(r"pub\s+fn\s+export_mindmap\s*\(([^)]*)\)", commands_rs, re.DOTALL)
    assert m_mm_cmd, "export_mindmap command not found in commands.rs"
    if "locale" in m_mm_cmd.group(1):
        _, ts_mm_body = _extract_ts_arrow_member(ipc_ts, "exportMindmap")
        assert re.search(
            r'invoke[^(]*\(\s*"export_mindmap"\s*,.*\blocale\b',
            ts_mm_body,
            re.DOTALL,
        ), (
            "commands.rs export_mindmap accepts locale, so ipc.ts exportMindmap "
            f"must forward locale, got: {ts_mm_body}"
        )

    rs_mindmap_fields = _extract_rust_struct_fields(mindmap_rs, "ExportMindmapRequest")
    ts_mindmap_fields = _extract_ts_interface_fields(ipc_ts, "ExportMindmapRequest")
    assert rs_mindmap_fields == ts_mindmap_fields, (
        f"ExportMindmapRequest field mismatch: ts={sorted(ts_mindmap_fields)} vs rs={sorted(rs_mindmap_fields)}"
    )


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_r2_09_1_all_literal_t_keys_exist_in_locales() -> None:
    """T1-R2-09-1: Every literal t('...') / i18n.t('...') call in apps/desktop/src exists in both zh-CN.json and en-US.json."""
    src_root = DESKTOP_DIR / "src"
    en_flat = _flatten_keys(json.loads((src_root / "locales" / "en-US.json").read_text(encoding="utf-8")))
    zh_flat = _flatten_keys(json.loads((src_root / "locales" / "zh-CN.json").read_text(encoding="utf-8")))

    t_call_re = re.compile(
        r"""(?<![A-Za-z0-9_])(?:i18n\.)?t\(\s*["']([a-zA-Z0-9_.-]+)["']\s*(?:,|\))"""
    )

    missing_en: list[tuple[str, str]] = []
    missing_zh: list[tuple[str, str]] = []
    scanned = 0

    for path in sorted(list(src_root.rglob("*.ts")) + list(src_root.rglob("*.tsx"))):
        if ".test." in path.name or "__tests__" in path.parts or "test" in path.relative_to(src_root).parts:
            continue
        scanned += 1
        cleaned = _strip_ts_comments(path.read_text(encoding="utf-8"), blank_strings=False)
        rel = path.relative_to(src_root).as_posix()
        for m in t_call_re.finditer(cleaned):
            key = m.group(1)
            if key not in en_flat:
                missing_en.append((rel, key))
            if key not in zh_flat:
                missing_zh.append((rel, key))

    assert scanned >= 20, f"Expected >=20 source files scanned, got {scanned}"
    assert not missing_en, f"Literal t() keys missing from en-US.json: {missing_en}"
    assert not missing_zh, f"Literal t() keys missing from zh-CN.json: {missing_zh}"


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier2
def test_t2_r2_09_1_no_mismatched_zh_cn_selector_labels() -> None:
    """T2-R2-09-1: All zh-CN <option> selector labels across apps/desktop/src are unified without '简体中文 (zh-CN)' drift."""
    src_root = DESKTOP_DIR / "src"
    opt_re = re.compile(r"""<option\s+value=["']zh-CN["']\s*>([^<]+)</option>""")
    found: list[tuple[str, str]] = []

    for path in sorted(list(src_root.rglob("*.ts")) + list(src_root.rglob("*.tsx"))):
        if ".test." in path.name or "__tests__" in path.parts or "test" in path.relative_to(src_root).parts:
            continue
        cleaned = _strip_ts_comments(path.read_text(encoding="utf-8"), blank_strings=False)
        rel = path.relative_to(src_root).as_posix()
        for m in opt_re.finditer(cleaned):
            label = m.group(1).strip()
            found.append((rel, label))

    assert found, "Expected at least one <option value=\"zh-CN\"> selector in apps/desktop/src"
    drift = [(rel, lbl) for rel, lbl in found if "简体中文 (zh-CN)" in lbl]
    assert not drift, f"Found mismatched '简体中文 (zh-CN)' selector label drift: {drift}"
    unique_labels = {lbl for _, lbl in found}
    assert len(unique_labels) == 1, f"Expected unified zh-CN selector label across UI, found: {found}"


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier2
def test_t2_r2_10_1_no_window_confirm_in_desktop_src() -> None:
    """T2-R2-10-1 (static): Zero window.confirm( or bare confirm( calls remain in non-test apps/desktop/src."""
    src_root = DESKTOP_DIR / "src"
    confirm_re = re.compile(r"\bwindow\s*\.\s*confirm\s*\(|(?<![A-Za-z0-9_.])\bconfirm\s*\(")
    offenders: list[str] = []
    scanned = 0

    for path in sorted(list(src_root.rglob("*.ts")) + list(src_root.rglob("*.tsx"))):
        if ".test." in path.name or "__tests__" in path.parts or "test" in path.relative_to(src_root).parts:
            continue
        scanned += 1
        cleaned = _strip_ts_comments(path.read_text(encoding="utf-8"), blank_strings=True)
        if confirm_re.search(cleaned):
            offenders.append(path.relative_to(src_root).as_posix())

    assert scanned >= 20, f"Expected >=20 source files scanned, got {scanned}"
    assert not offenders, f"Found disallowed native confirm()/window.confirm() calls in: {offenders}"


@pytest.mark.r2
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_r2_11_1_ks_media_protocol_security_contract() -> None:
    """T1-R2-11-1: ks-media:// custom URI streamer enforces canonicalize boundary checks, nosniff headers, and SVG blocking."""
    lib_rs = _strip_rust_comments((SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8"))
    appearance_rs = _strip_rust_comments((SRC_TAURI / "src" / "appearance.rs").read_text(encoding="utf-8"))

    # 1. lib.rs registers the ks-media custom URI scheme protocol
    assert '"ks-media"' in lib_rs, 'lib.rs must register the "ks-media" custom URI scheme protocol'

    # 2. appearance.rs enforces canonicalize + starts_with path containment for ks-media and wallpaper reads
    assert "pub fn handle_ks_media_request" in appearance_rs, (
        "handle_ks_media_request missing from appearance.rs"
    )
    assert "canonicalize" in appearance_rs, (
        "appearance.rs must canonicalize resolved media paths before serving bytes"
    )
    assert re.search(
        r"canonical_target\.starts_with\(\s*&canonical_dir\s*\)|canon_asset\.starts_with\(\s*&entry\.canonical_item_dir\s*\)",
        appearance_rs,
    ), "appearance.rs must verify canonicalized media path starts_with canonical root directory"

    # 3. ks-media responses set X-Content-Type-Options: nosniff
    nosniff_hits = re.findall(
        r'\.header\(\s*"X-Content-Type-Options"\s*,\s*"nosniff"\s*\)',
        appearance_rs,
    )
    assert len(nosniff_hits) >= 2, (
        f"Expected X-Content-Type-Options: nosniff on ks-media responses, found {len(nosniff_hits)}"
    )

    # 4. SVG / SVGZ wallpapers are explicitly rejected on import and never served as image/svg+xml
    assert re.search(r'"svg"\s*\|\s*"svgz"\s*=>\s*Err\(', appearance_rs), (
        "appearance.rs must explicitly reject svg/svgz wallpaper formats"
    )
    assert "image/svg+xml" not in appearance_rs, (
        "appearance.rs must never serve image/svg+xml over ks-media://"
    )
