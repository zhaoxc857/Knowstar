#!/usr/bin/env python3
"""Automated Rust <-> TypeScript Tauri IPC command registry generator & parity checker.

Uses Python 3.12 stdlib only. The generated input types are checked against
the real frontend wrappers by tsc as part of pnpm ipc:check and pnpm typecheck.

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

_TAURI_INJECTED_TYPES = {
    "State", "AppHandle", "Window", "WebviewWindow", "Webview",
    "tauri::ipc::Request", "tauri::Runtime",
}


@dataclass(frozen=True)
class CommandSignature:
    name: str
    source: str
    is_async: bool
    rust_params: tuple[str, ...]
    ipc_params: tuple[str, ...]
    rust_return_type: str
    param_types: tuple[str, ...] = ()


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
    base = _normalize_whitespace(type_expr).partition("<")[0]
    return base in _TAURI_INJECTED_TYPES or base.removeprefix("tauri::") in _TAURI_INJECTED_TYPES


def _parse_params(
    params_blob: str, *, snake_case: bool
) -> tuple[tuple[str, ...], tuple[str, ...], tuple[str, ...]]:
    rust_params: list[str] = []
    ipc_params: list[str] = []
    param_types: list[str] = []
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
            raise ValueError(f"Expected named IPC parameter: {item}")
        raw_name = item[:colon_idx].strip()
        raw_name = re.sub(r"^mut\s+", "", raw_name).strip().removeprefix("r#")
        type_expr = item[colon_idx + 1 :].strip()
        if _is_tauri_injected_param(type_expr):
            continue
        if not re.fullmatch(r"[a-zA-Z_][a-zA-Z0-9_]*", raw_name):
            raise ValueError(f"Unsupported IPC parameter pattern: {item}")
        rust_params.append(raw_name)
        ipc_params.append(raw_name if snake_case else _snake_to_camel(raw_name))
        param_types.append(_normalize_whitespace(type_expr))
    return tuple(rust_params), tuple(ipc_params), tuple(param_types)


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
            rust_params, ipc_params, param_types = _parse_params(params_blob, snake_case=snake_case)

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
                param_types=param_types,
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


# Only the reachable subset of Serde is needed here: named structs, unit
# enums, and standard containers. Never silently substitute an untyped object
# when a command starts using a new Rust type.
_DATA_TYPE = re.compile(
    r"^[ \t]*(?P<attrs>(?:#\[[^\]]*\]\s*)*)"
    r"pub\s+(?P<kind>struct|enum)\s+(?P<name>\w+)\s*\{(?P<body>[^{}]*)\}",
    re.MULTILINE,
)
_ATTR = re.compile(r"#\[[^\]]*\]")


def _serde_attr(attrs: str, key: str) -> str | None:
    match = re.search(rf'\b{key}\s*=\s*"([^"]+)"', attrs)
    return match.group(1) if match else None


def _wire_name(name: str, attrs: str, casing: str | None, *, variant: bool) -> str:
    if renamed := _serde_attr(attrs, "rename"):
        return renamed
    if not casing:
        return name
    if casing == "camelCase":
        return name[0].lower() + name[1:] if variant else _snake_to_camel(name)
    if casing == "lowercase":
        return name.lower()
    if casing == "snake_case":
        return re.sub(r"(?<!^)([A-Z])", r"_\1", name).lower() if variant else name
    raise ValueError(f"Unsupported Serde rename_all={casing!r} on {name}")


class InputSchema:
    def __init__(self, src_root: Path):
        self.declarations: dict[str, list[dict[str, str]]] = {}
        self.used: set[str] = set()
        self.channels = False
        for path in sorted(src_root.rglob("*.rs")):
            raw = path.read_text(encoding="utf-8")
            if "pub struct" not in raw and "pub enum" not in raw:
                continue
            for match in _DATA_TYPE.finditer(strip_rust_comments(raw)):
                self.declarations.setdefault(match["name"], []).append(match.groupdict())

    def ts_type(self, rust: str) -> str:
        base, sep, inner = rust.partition("<")
        name = base.split("::")[-1]
        if sep and inner.endswith(">"):
            item = inner[:-1]
            if name == "Option":
                return f"{self.ts_type(item)} | null"
            if name == "Vec":
                return f"Array<{self.ts_type(item)}>"
            if name in ("HashMap", "BTreeMap"):
                key, value = _split_top_level_commas(item)
                key_type = self.ts_type(key.strip())
                record = f"Record<{key_type}, {self.ts_type(value.strip())}>"
                return record if key_type == "string" else f"Partial<{record}>"
            if name == "Channel":
                self.channels = True
                event = item.split("::")[-1]
                return f'Channel<import("../ipc").{event}>'
            raise ValueError(f"Unsupported IPC container: {rust}")
        if name == "String":
            return "string"
        if name == "bool":
            return "boolean"
        if re.fullmatch(r"[iu](?:8|16|32|64|size)|f(?:32|64)", name):
            return "number"
        if rust == "serde_json::Value":
            return "unknown"
        if len(self.declarations.get(name, [])) != 1:
            raise ValueError(f"Unknown or ambiguous IPC input type: {rust}")
        self.used.add(name)
        return name

    def field(self, name: str, rust: str, default: bool = False) -> str:
        optional = default or rust.startswith("Option<")
        return f"{name}{'?' if optional else ''}: {self.ts_type(rust)};"

    def declaration(self, name: str) -> str:
        (decl,) = self.declarations[name]
        attrs = decl["attrs"]
        casing = _serde_attr(attrs, "rename_all")
        is_enum = decl["kind"] == "enum"
        if re.search(r"\b(?:untagged|tag|from|try_from|transparent)\b", attrs):
            raise ValueError(f"Unsupported Serde representation on {name}")
        members: list[str] = []
        flattened: list[str] = []
        for member in _split_top_level_commas(decl["body"]):
            if not member.strip():
                continue
            field_attrs = " ".join(_ATTR.findall(member))
            if re.search(r"\b(?:skip|skip_deserializing)\b", field_attrs):
                continue
            item = _ATTR.sub("", member).strip()
            if is_enum:
                if not re.fullmatch(r"\w+", item):
                    raise ValueError(f"Unsupported IPC enum variant: {name}::{item}")
                members.append(json.dumps(_wire_name(item, field_attrs, casing, variant=True)))
                continue
            field = re.fullmatch(r"(?:pub(?:\([^)]*\))?\s+)?(?:r#)?(\w+)\s*:\s*(.+)", item, re.S)
            if not field:
                raise ValueError(f"Unsupported IPC field on {name}: {item}")
            rust = _normalize_whitespace(field[2])
            if re.search(r"\bflatten\b", field_attrs):
                flattened.append(self.ts_type(rust))
                continue
            key = _wire_name(field[1], field_attrs, casing, variant=False)
            default = bool(re.search(r"\bdefault\b", attrs + field_attrs))
            members.append("  " + self.field(key, rust, default))
        if is_enum:
            return f"type {name} = {' | '.join(members)};"
        body = "\n".join(members)
        parents = "".join(f"{parent} & " for parent in flattened)
        return f"type {name} = {parents}{{\n{body}\n}};"

    def render(self, commands: dict[str, CommandSignature]) -> list[str]:
        rows = []
        for name, cmd in sorted(commands.items()):
            fields = [
                self.field(key, rust)
                for key, rust in zip(cmd.ipc_params, cmd.param_types, strict=True)
            ]
            args = "{ " + " ".join(fields) + " }" if fields else "never"
            rows.append(f"  {name}: {args};")
        definitions = {}
        while pending := self.used - definitions.keys():
            for name in sorted(pending):
                definitions[name] = self.declaration(name)
        lines = ['import type { Channel } from "@tauri-apps/api/core";', ""] if self.channels else []
        for name in sorted(definitions):
            lines.extend([definitions[name], ""])
        return lines + [
            "export interface TauriCommandArgs {",
            *rows,
            "}",
            "",
            "export type TauriCommandCall = {",
            "  [K in TauriCommandName]: [TauriCommandArgs[K]] extends [never]",
            "    ? [cmd: K]",
            "    : object extends TauriCommandArgs[K]",
            "      ? [cmd: K, args?: TauriCommandArgs[K]]",
            "      : [cmd: K, args: TauriCommandArgs[K]];",
            "}[TauriCommandName];",
            "",
        ]


def render_command_registry_ts(
    commands: dict[str, CommandSignature], src_root: Path = SRC_TAURI_SRC
) -> str:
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
        ]
    )
    lines.extend(InputSchema(src_root).render(commands))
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
