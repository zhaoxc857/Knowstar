from __future__ import annotations

import json
import platform
import subprocess
import sys
import time
from pathlib import Path

import pytest

from ks_sidecar.rpc import METHODS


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


def test_only_minimal_pdf_and_bge_m3_rpc_methods_registered() -> None:
    assert set(METHODS.keys()) == {"ping", "shutdown", "parse", "embed", "render_review_page"}


@pytest.mark.parametrize("explicit", [False, True], ids=["stdin-eof", "shutdown"])
def test_sidecar_exit_cancels_queued_jobs_and_bounds_running_work(
    tmp_path: Path,
    explicit: bool,
) -> None:
    script = """
import threading, time, sys
from pathlib import Path
import ks_sidecar.rpc as rpc
import ks_sidecar.__main__ as m

started = threading.Event()

def parse(params, progress):
    job = params['job']
    if job == 3:
        Path(sys.argv[1]).touch()
    elif job == 2:
        time.sleep(0.5)
    else:
        started.set()
        threading.Event().wait(30)
    return {}

# Bound the test to the worker lifecycle, excluding cold native library imports.
m._prewarm_sidecar_modules = lambda: None
rpc.METHODS['parse'] = parse
rpc.METHODS['ping'] = lambda params, progress: {"running": started.wait(3)}
raise SystemExit(m.main())
"""
    queued = tmp_path / "queued-ran"
    requests = [
        {"id": i, "method": "parse", "params": {"job": i}} for i in (1, 2, 3)
    ]
    requests.insert(1, {"id": 0, "method": "ping"})
    if explicit:
        requests.append({"id": 4, "method": "shutdown"})
    result = subprocess.run(
        [sys.executable, "-c", script, str(queued)],
        input="".join(json.dumps(req) + "\n" for req in requests),
        capture_output=True,
        encoding="utf-8",
        timeout=8,
        check=True,
    )
    replies = [json.loads(line) for line in result.stdout.splitlines()]
    assert {"jsonrpc": "2.0", "id": 0, "result": {"running": True}} in replies
    assert not queued.exists(), "shutdown started another queued task"
    if explicit:
        assert {"jsonrpc": "2.0", "id": 4, "result": {"ok": True}} in replies


def test_ping_unknown_invalid_and_shutdown() -> None:
    proc = _spawn_sidecar()
    try:
        ping_resp = _send(proc, json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        assert ping_resp["jsonrpc"] == "2.0"
        assert ping_resp["id"] == 1
        res = ping_resp["result"]
        assert res["version"] == "0.1.0"
        assert res["python"] == platform.python_version()
        assert res["rapidocr_ready"] is False
        assert res["reranker_ready"] is False
        assert isinstance(res["bge_m3_ready"], bool)
        assert isinstance(res["execution_provider"], str) and res["execution_provider"]

        for idx, removed_method in enumerate(
            ("does_not_exist", "ocr", "rerank", "export_anki", "prepare_image", "download_models"),
            start=20,
        ):
            unknown_resp = _send(
                proc,
                json.dumps({"jsonrpc": "2.0", "id": idx, "method": removed_method}),
            )
            assert unknown_resp["id"] == idx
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

        for req_id, ext in ((11, ".xyz"), (14, ".md"), (15, ".docx")):
            non_pdf = tmp_path / f"notes{ext}"
            non_pdf.write_text("hello", encoding="utf-8")
            unsupported_resp = _send(
                proc,
                json.dumps(
                    {
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "method": "parse",
                        "params": {"path": str(non_pdf)},
                    }
                ),
            )
            assert unsupported_resp["id"] == req_id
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
