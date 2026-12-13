#!/usr/bin/env python3
"""Automated Rust <-> TypeScript Tauri IPC command registry generator & parity checker.

Uses Python 3.12 stdlib only.

Scans:
  1. All `#[tauri::command]` functions across `apps/desktop/src-tauri/src/**/*.rs`
     (extracting command name, source file, async flag, IPC parameters, and Rust return type).
  2. Registered command handlers inside `tauri::generate_handler![...]` in `lib.rs`.
  3. All `invoke("...")` calls across `apps/desktop/src/lib/*.ts`.

Generates:
  `apps/desktop/src/lib/generated/commandRegistry.ts`

Usage:
  python scripts/sync_ipc_types.py --write   # Regenerate commandRegistry.ts & verify parity
  python scripts/sync_ipc_types.py --check   # Verify parity & freshness (CI gate)
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
SRC_TAURI_SRC = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "src"
LIB_RS = SRC_TAURI_SRC / "lib.rs"
TS_LIB_DIR = REPO_ROOT / "apps" / "desktop" / "src" / "lib"
GENERATED_REGISTRY_PATH = TS_LIB_DIR / "generated" / "commandRegistry.ts"

_CHAR_LITERAL_RE = re.compile(
    r"b?'(?:[^'\\\n]|\\(?:[^\n]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}))'"
)
_RAW_STR_RE = re.compile(r'(?:b|c)?r(#*)"')

_TAURI_INJECTED_TYPE_PREFIXES = (
    "State<",
    "tauri::State<",
    "AppHandle",
    "tauri::AppHandle",
    "Window",
    "tauri::Window",
    "WebviewWindow",
    "tauri::WebviewWindow",
    "tauri::ipc::Request",
    "tauri::Runtime",
)


@dataclass(frozen=True)
class CommandSignature:
    name: str
    source: str
    is_async: bool
    rust_params: tuple[str, ...]
    ipc_params: tuple[str, ...]
    rust_return_type: str


def strip_rust_comments(text: str, *, blank_strings: bool = False) -> str:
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
        if ch in ("r", "b", "c") and (
            pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] == "_")
        ):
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
                inner = (
                    text[start + 1 : pos - 1]
                    if text[pos - 1 : pos] == '"'
                    else text[start + 1 : pos]
                )
                out.append('"')
                out.append("".join("\n" if c == "\n" else " " for c in inner))
                if text[pos - 1 : pos] == '"':
                    out.append('"')
            else:
                out.append(text[start:pos])
            continue
        if ch == "'" or (
            ch == "b"
            and pos + 1 < n
            and text[pos + 1] == "'"
            and (pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] == "_"))
        ):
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


def strip_ts_comments(text: str) -> str:
    """Strip TS // and /* ... */ comments while preserving string/template literals."""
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
            out.append(text[start:pos])
            continue
        out.append(ch)
        pos += 1
    return "".join(out)


def _snake_to_camel(name: str) -> str:
    cleaned = name.lstrip("_") or name
    parts = cleaned.split("_")
    return parts[0] + "".join(p[:1].upper() + p[1:] for p in parts[1:] if p)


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


def _normalize_whitespace(raw: str) -> str:
    collapsed = " ".join(raw.split())
    collapsed = re.sub(r"\s*<\s*", "<", collapsed)
    collapsed = re.sub(r"\s*>\s*", ">", collapsed)
    collapsed = re.sub(r"\s*,\s*", ", ", collapsed)
    collapsed = re.sub(r"\s*::\s*", "::", collapsed)
    return collapsed.strip()


def _is_tauri_injected_param(type_expr: str) -> bool:
    norm = re.sub(r"\s+", "", type_expr)
    return any(norm.startswith(prefix) for prefix in _TAURI_INJECTED_TYPE_PREFIXES)


def _parse_params(params_blob: str, *, snake_case: bool) -> tuple[tuple[str, ...], tuple[str, ...]]:
    rust_params: list[str] = []
    ipc_params: list[str] = []
    for raw_item in _split_top_level_commas(params_blob):
        item = raw_item.strip()
        if not item:
            continue
        # Strip leading Rust parameter attributes (e.g. `#[allow(...)]`)
        while item.startswith("#["):
            end_attr = item.find("]")
            if end_attr == -1:
                break
            item = item[end_attr + 1 :].strip()
        colon_idx = item.find(":")
        if colon_idx == -1:
            continue
        raw_name = item[:colon_idx].strip()
        raw_name = re.sub(r"^mut\s+", "", raw_name).strip()
        type_expr = item[colon_idx + 1 :].strip()
        if not re.match(r"^[a-zA-Z_][a-zA-Z0-9_]*$", raw_name):
            continue
        if _is_tauri_injected_param(type_expr):
            continue
        rust_params.append(raw_name)
        ipc_params.append(raw_name if snake_case else _snake_to_camel(raw_name))
    return tuple(rust_params), tuple(ipc_params)


_CMD_HEAD_RE = re.compile(
    r"#\[tauri::command(?P<cmd_args>\([^)]*\))?\]"
    r"(?:\s*#\[[^\]]*\])*"
    r"\s*(?:pub(?:\([^)]*\))?\s+)?"
    r"(?P<async>async\s+)?fn\s+(?P<name>[a-zA-Z0-9_]+)\s*"
    r"(?:<[^>]*>\s*)?\(",
    re.DOTALL,
)


def scan_rust_commands(src_root: Path, repo_root: Path) -> tuple[dict[str, CommandSignature], list[str]]:
    """Scan all `#[tauri::command]` functions under `src_root`."""
    commands: dict[str, CommandSignature] = {}
    duplicates: list[str] = []

    for rs_file in sorted(src_root.rglob("*.rs")):
        raw = rs_file.read_text(encoding="utf-8")
        cleaned = strip_rust_comments(raw, blank_strings=False)
        rel_source = rs_file.relative_to(repo_root).as_posix()

        for match in _CMD_HEAD_RE.finditer(cleaned):
            name = match.group("name")
            cmd_args = match.group("cmd_args") or ""
            is_async = bool(match.group("async"))
            snake_case = bool(re.search(r'rename_all\s*=\s*"snake_case"', cmd_args))

            # Balanced parenthesis scan for parameter list
            pos = match.end()
            depth = 1
            n = len(cleaned)
            while pos < n and depth > 0:
                ch = cleaned[pos]
                if ch == "(":
                    depth += 1
                elif ch == ")":
                    depth -= 1
                pos += 1
            if depth != 0:
                raise RuntimeError(f"Unterminated parameter list for #[tauri::command] {name} in {rel_source}")
            params_blob = cleaned[match.end() : pos - 1]
            rust_params, ipc_params = _parse_params(params_blob, snake_case=snake_case)

            # Extract return type between `)` and `{` (stopping before `where` if present)
            brace_idx = cleaned.find("{", pos)
            if brace_idx == -1:
                raise RuntimeError(f"Missing body '{{' for #[tauri::command] {name} in {rel_source}")
            tail = cleaned[pos:brace_idx]
            where_m = re.search(r"\bwhere\b", tail)
            if where_m:
                tail = tail[: where_m.start()]
            ret_m = re.search(r"->\s*(.+)", tail, re.DOTALL)
            rust_return_type = _normalize_whitespace(ret_m.group(1)) if ret_m else "()"

            if name in commands:
                duplicates.append(f"{name} ({commands[name].source} vs {rel_source})")
                continue

            commands[name] = CommandSignature(
                name=name,
                source=rel_source,
                is_async=is_async,
                rust_params=rust_params,
                ipc_params=ipc_params,
                rust_return_type=rust_return_type,
            )

    return commands, duplicates


def scan_registered_commands(lib_rs_path: Path) -> set[str]:
    """Extract all command names registered inside `tauri::generate_handler![...]` in `lib.rs`."""
    cleaned = strip_rust_comments(lib_rs_path.read_text(encoding="utf-8"), blank_strings=True)
    m = re.search(r"tauri::generate_handler!\s*\[", cleaned)
    if not m:
        raise RuntimeError(f"tauri::generate_handler![] macro not found in {lib_rs_path}")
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
    if depth != 0:
        raise RuntimeError(f"Unterminated tauri::generate_handler![] macro in {lib_rs_path}")
    body = cleaned[start : pos - 1]
    return set(re.findall(r"(?:[a-zA-Z0-9_]+::\s*)+([a-zA-Z0-9_]+)", body))


def scan_ts_invoked_commands(ts_lib_dir: Path) -> set[str]:
    """Extract all `invoke("...")` command names across `apps/desktop/src/lib/*.ts`."""
    invoked: set[str] = set()
    pattern = re.compile(r'invoke(?:<[^>]+>)?\(\s*["\']([a-zA-Z0-9_]+)["\']')
    for ts_file in sorted(ts_lib_dir.glob("*.ts")):
        if ts_file.name.endswith((".test.ts", ".spec.ts", ".d.ts")):
            continue
        cleaned = strip_ts_comments(ts_file.read_text(encoding="utf-8"))
        invoked.update(pattern.findall(cleaned))
    return invoked


def render_command_registry_ts(commands: dict[str, CommandSignature]) -> str:
    """Render deterministic TypeScript command registry module."""
    ordered_names = sorted(commands.keys())
    lines: list[str] = [
        "// AUTO-GENERATED by scripts/sync_ipc_types.py — DO NOT EDIT BY HAND.",
        "// Regenerate with: pnpm ipc:sync (or python scripts/sync_ipc_types.py --write)",
        "",
        "export const TAURI_COMMANDS = [",
    ]
    for name in ordered_names:
        lines.append(f"  {json.dumps(name)},")
    lines.extend(
        [
            "] as const;",
            "",
            "export type TauriCommandName = (typeof TAURI_COMMANDS)[number];",
            "",
            "export interface TauriCommandMetaEntry {",
            "  readonly source: string;",
            "  readonly isAsync: boolean;",
            "  readonly params: readonly string[];",
            "  readonly rustParams: readonly string[];",
            "  readonly rustReturnType: string;",
            "}",
            "",
            "export const TAURI_COMMAND_META = {",
        ]
    )
    for name in ordered_names:
        sig = commands[name]
        params_json = ", ".join(json.dumps(p) for p in sig.ipc_params)
        rust_params_json = ", ".join(json.dumps(p) for p in sig.rust_params)
        lines.extend(
            [
                f"  {name}: {{",
                f"    source: {json.dumps(sig.source)},",
                f"    isAsync: {'true' if sig.is_async else 'false'},",
                f"    params: [{params_json}],",
                f"    rustParams: [{rust_params_json}],",
                f"    rustReturnType: {json.dumps(sig.rust_return_type)},",
                "  },",
            ]
        )
    lines.extend(
        [
            "} as const satisfies Record<TauriCommandName, TauriCommandMetaEntry>;",
            "",
        ]
    )
    return "\n".join(lines)


def validate_parity(
    commands: dict[str, CommandSignature],
    duplicates: list[str],
    registered: set[str],
    ts_invoked: set[str],
) -> list[str]:
    """Validate 3-way parity across Rust commands, lib.rs generate_handler!, and TS invoke()."""
    errors: list[str] = []
    declared = set(commands.keys())

    if duplicates:
        errors.append(f"Duplicate #[tauri::command] declarations: {', '.join(duplicates)}")

    unregistered = sorted(declared - registered)
    if unregistered:
        errors.append(
            f"Declared #[tauri::command] missing from lib.rs generate_handler!: {unregistered}"
        )

    phantom_registered = sorted(registered - declared)
    if phantom_registered:
        errors.append(
            f"Registered in lib.rs generate_handler! without #[tauri::command] fn: {phantom_registered}"
        )

    phantom_ts = sorted(ts_invoked - registered)
    if phantom_ts:
        errors.append(
            f"Phantom TS invoke() commands not registered in lib.rs: {phantom_ts}"
        )

    unwrapped_rust = sorted(registered - ts_invoked)
    if unwrapped_rust:
        errors.append(
            f"Registered Rust commands missing TS invoke() wrapper in apps/desktop/src/lib/*.ts: {unwrapped_rust}"
        )

    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Synchronize and validate Rust <-> TS Tauri IPC command registry."
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument(
        "--write",
        action="store_true",
        help="Regenerate apps/desktop/src/lib/generated/commandRegistry.ts",
    )
    mode.add_argument(
        "--check",
        action="store_true",
        help="Verify Rust <-> TS command parity and that commandRegistry.ts is up-to-date",
    )
    args = parser.parse_args(argv)

    commands, duplicates = scan_rust_commands(SRC_TAURI_SRC, REPO_ROOT)
    registered = scan_registered_commands(LIB_RS)
    ts_invoked = scan_ts_invoked_commands(TS_LIB_DIR)
    parity_errors = validate_parity(commands, duplicates, registered, ts_invoked)

    expected_ts = render_command_registry_ts(commands)

    if args.write:
        GENERATED_REGISTRY_PATH.parent.mkdir(parents=True, exist_ok=True)
        GENERATED_REGISTRY_PATH.write_text(expected_ts, encoding="utf-8", newline="\n")
        print(
            f"[ipc:sync] Wrote {len(commands)} commands to "
            f"{GENERATED_REGISTRY_PATH.relative_to(REPO_ROOT).as_posix()}"
        )
        if parity_errors:
            for err in parity_errors:
                print(f"[ipc:sync] ERROR: {err}", file=sys.stderr)
            return 1
        return 0

    # --check mode
    check_errors = list(parity_errors)
    if not GENERATED_REGISTRY_PATH.is_file():
        check_errors.append(
            f"Missing generated registry file: {GENERATED_REGISTRY_PATH.relative_to(REPO_ROOT).as_posix()}. "
            "Run `pnpm ipc:sync` to generate it."
        )
    else:
        actual_ts = GENERATED_REGISTRY_PATH.read_text(encoding="utf-8").replace("\r\n", "\n")
        if actual_ts != expected_ts:
            check_errors.append(
                f"Stale generated registry file: {GENERATED_REGISTRY_PATH.relative_to(REPO_ROOT).as_posix()}. "
                "Run `pnpm ipc:sync` (or `python scripts/sync_ipc_types.py --write`) to update it."
            )

    if check_errors:
        for err in check_errors:
            print(f"[ipc:check] ERROR: {err}", file=sys.stderr)
        return 1

    print(
        f"[ipc:check] OK: {len(commands)} Rust #[tauri::command] functions == "
        f"{len(registered)} lib.rs handlers == {len(ts_invoked)} TS invoke() calls "
        f"(registry fresh)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
