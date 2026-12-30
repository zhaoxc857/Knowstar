"""Static cross-stack contract tests for M4 (Contextual AI Tutor).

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
        _extract_placeholders,
        _extract_rust_registered_commands,
        _extract_rust_struct_fields,
        _extract_rust_tauri_commands,
        _extract_ts_interface_fields,
        _extract_ts_invoked_commands,
        _flatten_keys,
        _read_rust_path_text,
        _resolve_commands_path,
        _strip_rust_comments,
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
        _read_rust_path_text,
        _resolve_commands_path,
        _strip_rust_comments,
    )

M4_COMMANDS = [
    "tutor_session_list",
    "tutor_session_create",
    "tutor_session_get",
    "tutor_session_delete",
    "tutor_send",
    "tutor_cancel",
]

M4_SAME_NAME_STRUCTS = [
    "TutorSession",
    "CreateTutorSessionInput",
    "TutorMessage",
    "TutorSessionDetail",
    "TutorSendInput",
    "LlmDeltaPayload",
    "LlmDonePayload",
    "LlmErrorPayload",
]


@pytest.mark.m4
@pytest.mark.rust
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_m4_01_1_migration_0005_schema_and_indexes() -> None:
    """T1-M4-01-1: Verify 0005_m4_tutor.sql schema, cascades, constraints, indexes, and db.rs registration."""
    mig_path = SRC_TAURI / "migrations" / "0005_m4_tutor.sql"
    assert mig_path.is_file(), f"Missing M4 migration: {mig_path}"
    sql = mig_path.read_text(encoding="utf-8")

    db_rs = _strip_rust_comments((SRC_TAURI / "src" / "db.rs").read_text(encoding="utf-8"))
    assert "0005_m4_tutor.sql" in db_rs or "(5," in db_rs, (
        "db.rs must register migration version 5 (0005_m4_tutor.sql)"
    )

    m_sess = re.search(
        r"CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+tutor_session\s*\((.*?)\);",
        sql,
        re.IGNORECASE | re.DOTALL,
    )
    assert m_sess, "0005_m4_tutor.sql missing tutor_session table"
    sess_body = " ".join(m_sess.group(1).lower().split())
    for col in (
        "id text primary key",
        "title text not null",
        "scope_type text not null",
        "scope_id text",
        "material_id text",
        "kp_id text",
        "mistake_id text",
        "artifact_id text",
        "provider_id text",
        "model_id text",
        "created_at text not null",
        "updated_at text not null",
    ):
        assert col in sess_body, f"tutor_session missing column spec '{col}'"

    m_msg = re.search(
        r"CREATE\s+TABLE(?:\s+IF\s+NOT\s+EXISTS)?\s+tutor_message\s*\((.*?)\);",
        sql,
        re.IGNORECASE | re.DOTALL,
    )
    assert m_msg, "0005_m4_tutor.sql missing tutor_message table"
    msg_body = " ".join(m_msg.group(1).lower().split())
    assert "references tutor_session(id) on delete cascade" in msg_body, (
        "tutor_message.session_id must cascade delete from tutor_session(id)"
    )
    assert "check (role in ('system', 'user', 'assistant'))" in msg_body, (
        "tutor_message.role must check ('system', 'user', 'assistant')"
    )
    for col in ("citations_json", "context_snippet", "token_in", "token_out", "created_at"):
        assert col in msg_body, f"tutor_message missing column '{col}'"

    for idx_name in (
        "idx_tutor_session_scope",
        "idx_tutor_session_updated",
        "idx_tutor_message_session",
    ):
        assert re.search(rf"\b{idx_name}\b", sql, re.IGNORECASE), (
            f"0005_m4_tutor.sql missing index {idx_name}"
        )


@pytest.mark.m4
@pytest.mark.rust
@pytest.mark.frontend
@pytest.mark.contracts
@pytest.mark.tier1
def test_t1_m4_02_1_tutor_ipc_dtos_events_and_locale_parity() -> None:
    """T1-M4-02-1: Verify 6 M4 commands, event-based streaming, DTO parity, error codes, locales, and READMEs."""
    ipc_ts = (DESKTOP_DIR / "src" / "lib" / "ipc.ts").read_text(encoding="utf-8")
    lib_rs = (SRC_TAURI / "src" / "lib.rs").read_text(encoding="utf-8")
    commands_path = _resolve_commands_path()
    commands_rs = _read_rust_path_text(commands_path)
    tutor_types_rs = (SRC_TAURI / "src" / "tutor" / "types.rs").read_text(encoding="utf-8")
    error_rs = (SRC_TAURI / "src" / "error.rs").read_text(encoding="utf-8")

    ts_cmds = _extract_ts_invoked_commands(ipc_ts)
    rust_registered = _extract_rust_registered_commands(lib_rs)
    rust_declared = _extract_rust_tauri_commands(commands_path)

    for cmd in M4_COMMANDS:
        assert cmd in ts_cmds, f"M4 command missing in ipc.ts: {cmd}"
        assert cmd in rust_registered, f"M4 command missing in lib.rs generate_handler!: {cmd}"
        assert cmd in rust_declared, f"M4 command missing #[tauri::command] fn: {cmd}"

    # Verify event-based streaming on tutor_send (NOT Channel)
    m_tutor_send = re.search(
        r"pub\s+async\s+fn\s+tutor_send\s*\(([^)]*)\)",
        _strip_rust_comments(commands_rs),
        re.DOTALL,
    )
    assert m_tutor_send, "tutor_send command not found in commands.rs"
    assert "Channel" not in m_tutor_send.group(1), (
        "tutor_send uses Tauri event emitter (llm:delta/done/error), not Channel"
    )
    for ev_name in ('"llm:delta"', '"llm:done"', '"llm:error"'):
        assert ev_name in commands_rs, f"commands.rs missing tutor stream event {ev_name}"
        assert ev_name in ipc_ts, f"ipc.ts missing tutor stream event listener {ev_name}"

    for struct_name in M4_SAME_NAME_STRUCTS:
        ts_fields = _extract_ts_interface_fields(ipc_ts, struct_name)
        rs_fields = _extract_rust_struct_fields(tutor_types_rs, struct_name)
        assert ts_fields == rs_fields, (
            f"M4 DTO field mismatch for {struct_name}: ts={sorted(ts_fields)} vs rs={sorted(rs_fields)}"
        )

    # TutorSendAck (Rust) <-> TutorSendResult (TS)
    ts_ack = _extract_ts_interface_fields(ipc_ts, "TutorSendResult")
    rs_ack = _extract_rust_struct_fields(tutor_types_rs, "TutorSendAck")
    assert ts_ack == rs_ack, f"TutorSendAck/TutorSendResult mismatch: ts={sorted(ts_ack)} vs rs={sorted(rs_ack)}"

    assert '"tutor_session_not_found"' in error_rs, "error.rs missing tutor_session_not_found"

    en = json.loads((DESKTOP_DIR / "src" / "locales" / "en-US.json").read_text(encoding="utf-8"))
    zh = json.loads((DESKTOP_DIR / "src" / "locales" / "zh-CN.json").read_text(encoding="utf-8"))
    en_flat = _flatten_keys(en)
    zh_flat = _flatten_keys(zh)
    assert sorted(en_flat.keys()) == sorted(zh_flat.keys()), "Locale key parity mismatch"
    for key in en_flat:
        assert _extract_placeholders(en_flat[key]) == _extract_placeholders(zh_flat[key]), (
            f"Placeholder mismatch for key {key}"
        )

    assert "errors.tutor_session_not_found" in en_flat
    assert "errors.tutor_session_not_found" in zh_flat
    tutor_en_keys = [k for k in en_flat if k.startswith("tutor.")]
    assert len(tutor_en_keys) >= 10, f"Expected >=10 tutor.* locale keys, got {len(tutor_en_keys)}"
    for locale in (zh_flat, en_flat):
        assistant = locale["tutor.drawerTitle"].casefold()
        assert assistant and assistant in locale["home.stages.learn.desc"].casefold(), (
            "Learning overview should use the same assistant name as the sidebar"
        )

    readme_zh = (REPO_ROOT / "README.md").read_text(encoding="utf-8")
    readme_en = (REPO_ROOT / "README.en.md").read_text(encoding="utf-8")
    assert "上下文 AI 助教" in readme_zh, "README.md must document 上下文 AI 助教"
    assert "Contextual AI Tutor" in readme_en, "README.en.md must document Contextual AI Tutor"
