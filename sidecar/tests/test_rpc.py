from __future__ import annotations

import json
import platform
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

import pytest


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


def test_ping_responds_immediately_while_parse_is_blocked() -> None:
    script = (
        "import time, ks_sidecar.rpc as rpc, ks_sidecar.__main__ as m; "
        "rpc.METHODS['parse'] = lambda p, ep: (time.sleep(1.5), {'doctree': {'ok': True}})[1]; "
        "raise SystemExit(m.main())"
    )
    proc = subprocess.Popen(
        [sys.executable, "-c", script],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    try:
        assert proc.stdin is not None
        assert proc.stdout is not None
        # Complete an initial ping handshake so _prewarm_sidecar_modules() startup latency
        # is excluded before timing concurrent RPC dispatch.
        warmup_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 0, "method": "ping"}))
        assert warmup_resp["id"] == 0
        assert warmup_resp["result"]["version"] == "0.1.0"

        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "parse", "params": {}}) + "\n")
        proc.stdin.flush()

        t0 = time.monotonic()
        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 2, "method": "ping"}) + "\n")
        proc.stdin.flush()

        seen: dict[int, tuple[float, dict]] = {}
        while len(seen) < 2:
            line = proc.stdout.readline()
            assert line, "expected JSON-RPC responses"
            msg = json.loads(line)
            if "id" in msg:
                seen[msg["id"]] = (time.monotonic() - t0, msg)

        ping_elapsed, ping_msg = seen[2]
        parse_elapsed, parse_msg = seen[1]
        assert ping_elapsed < 0.8, f"ping blocked behind parse: {ping_elapsed:.3f}s"
        assert ping_msg["result"]["version"] == "0.1.0"
        assert parse_msg["result"] == {"doctree": {"ok": True}}
        assert parse_elapsed >= 1.0

        shutdown_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}))
        assert shutdown_resp["result"] == {"ok": True}
        assert proc.wait(timeout=5) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)


def test_download_models_integrity_validation_and_jsonrpc_method(
    tmp_path: Path,
    monkeypatch: Any,
) -> None:
    import hashlib  # noqa: PLC0415
    import pytest  # noqa: PLC0415
    import ks_sidecar.__main__ as sidecar_main  # noqa: PLC0415
    from ks_sidecar.model_downloader import (  # noqa: PLC0415
        validate_json_model_file,
        validate_onnx_file,
    )
    from ks_sidecar.rpc import METHODS, handle_line  # noqa: PLC0415

    assert "download_models" in METHODS
    assert callable(getattr(sidecar_main, "download_models", None))

    # 1. HTML / LFS pointer / tiny / bad magic / SHA mismatch must all be rejected
    bad_html = tmp_path / "error.onnx"
    bad_html.write_bytes(b"<!DOCTYPE html><html><body>502 Bad Gateway</body></html>" * 4)
    with pytest.raises(ValueError, match="text/HTML/LFS"):
        validate_onnx_file(bad_html, min_bytes=16)

    bad_lfs = tmp_path / "lfs.onnx"
    bad_lfs.write_bytes(b"version https://git-lfs.github.com/spec/v1\noid sha256:1234\nsize 999999\n")
    with pytest.raises(ValueError, match="text/HTML/LFS"):
        validate_onnx_file(bad_lfs, min_bytes=16)

    valid_onnx = tmp_path / "valid.onnx"
    onnx_payload = b"\x08\x09\x12\x0cbackend-test" + (b"\x00" * 128)
    valid_onnx.write_bytes(onnx_payload)
    expected_sha = hashlib.sha256(onnx_payload).hexdigest()
    validate_onnx_file(valid_onnx, min_bytes=64, expected_sha256=expected_sha)

    with pytest.raises(ValueError, match="SHA256 mismatch"):
        validate_onnx_file(valid_onnx, min_bytes=64, expected_sha256="0" * 64)

    tok_json = tmp_path / "tokenizer.json"
    tok_json.write_text('{"version": "1.0"}', encoding="utf-8")
    with pytest.raises(ValueError, match="missing required 'model'"):
        validate_json_model_file(tok_json, min_bytes=10)
    tok_json.write_text('{"version": "1.0", "model": {"type": "Unigram"}}', encoding="utf-8")
    validate_json_model_file(tok_json, min_bytes=10)

    # 2. JSON-RPC download_models validates params and delegates with progress
    bad_group_resp, _ = handle_line(
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 91,
                "method": "download_models",
                "params": {"only": "unknown_model"},
            }
        )
    )
    assert bad_group_resp is not None
    assert bad_group_resp["error"]["code"] == -32602
    assert bad_group_resp["error"]["data"]["error_code"] == "invalid_input"

    monkeypatch.setattr(
        "ks_sidecar.model_downloader.download_models_bundle",
        lambda models_dir=None, only="all", force=False, emit_progress=None: (
            emit_progress("download_models", 1, 1) if emit_progress else None,
            {
                "models_dir": str(models_dir or tmp_path),
                "only": only,
                "bge_m3_ready": True,
                "rapidocr_ready": True,
                "files": [str(valid_onnx)],
            },
        )[1],
    )
    notifications: list[dict[str, Any]] = []
    ok_resp, should_exit = handle_line(
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 92,
                "method": "download_models",
                "params": {"models_dir": str(tmp_path), "only": "rapidocr", "force": False},
            }
        ),
        notify=notifications.append,
    )
    assert not should_exit
    assert ok_resp is not None
    assert ok_resp["result"]["rapidocr_ready"] is True
    assert notifications and notifications[0]["params"]["stage"] == "download_models"
