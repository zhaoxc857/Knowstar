from __future__ import annotations

import json
import platform
import subprocess
import sys
from pathlib import Path


def _spawn_sidecar() -> subprocess.Popen[str]:
    return subprocess.Popen(
        [sys.executable, "-m", "ks_sidecar"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )


def _send(proc: subprocess.Popen[str], payload: str) -> dict:
    assert proc.stdin is not None
    assert proc.stdout is not None
    proc.stdin.write(payload + "\n")
    proc.stdin.flush()
    while True:
        line = proc.stdout.readline()
        assert line, "expected JSON-RPC response line on stdout"
        msg = json.loads(line)
        if "id" in msg:
            return msg


def test_ping_unknown_invalid_and_shutdown() -> None:
    proc = _spawn_sidecar()
    try:
        ping_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        assert ping_resp["jsonrpc"] == "2.0"
        assert ping_resp["id"] == 1
        assert ping_resp["result"]["version"] == "0.1.0"
        assert ping_resp["result"]["python"] == platform.python_version()

        unknown_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 2, "method": "does_not_exist"}))
        assert unknown_resp["id"] == 2
        assert unknown_resp["error"]["code"] == -32601

        invalid_resp = _send(proc, "{not-valid-json")
        assert invalid_resp["id"] is None
        assert invalid_resp["error"]["code"] == -32700

        shutdown_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}))
        assert shutdown_resp["id"] == 3
        assert shutdown_resp["result"] == {"ok": True}

        returncode = proc.wait(timeout=5)
        assert returncode == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)


def test_rpc_error_data_for_missing_and_unsupported(tmp_path: Path) -> None:
    proc = _spawn_sidecar()
    try:
        missing_resp = _send(
            proc,
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "parse",
                    "params": {"path": str(tmp_path / "does_not_exist.pdf")},
                }
            ),
        )
        assert missing_resp["id"] == 10
        assert missing_resp["error"]["code"] == -32011
        assert missing_resp["error"]["data"]["error_code"] == "file_not_found"

        unknown_ext = tmp_path / "notes.xyz"
        unknown_ext.write_text("hello", encoding="utf-8")
        unsupported_resp = _send(
            proc,
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "parse",
                    "params": {"path": str(unknown_ext)},
                }
            ),
        )
        assert unsupported_resp["id"] == 11
        assert unsupported_resp["error"]["code"] == -32014
        assert unsupported_resp["error"]["data"]["error_code"] == "unsupported_format"

        bad_embed = _send(
            proc,
            json.dumps(
                {
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "embed",
                    "params": {"texts": "not-a-list"},
                }
            ),
        )
        assert bad_embed["id"] == 12
        assert bad_embed["error"]["code"] == -32602

        shutdown_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 13, "method": "shutdown"}))
        assert shutdown_resp["result"] == {"ok": True}
        assert proc.wait(timeout=5) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
