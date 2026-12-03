"""Reusable opaque-box stdio JSON-RPC 2.0 client for ks_sidecar."""

from __future__ import annotations

import json
import os
import queue
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

REPO_ROOT = Path(__file__).resolve().parents[3]
SIDECAR_DIR = REPO_ROOT / "sidecar"

_EOF_SENTINEL = object()


@dataclass
class RpcCallResult:
    response: Dict[str, Any]
    notifications: List[Dict[str, Any]]


def _coerce_int_id(raw_id: Any) -> Optional[int]:
    if isinstance(raw_id, bool):
        return None
    if isinstance(raw_id, int):
        return raw_id
    if isinstance(raw_id, str):
        stripped = raw_id.strip()
        if stripped.isdigit() or (stripped.startswith("-") and stripped[1:].isdigit()):
            try:
                return int(stripped)
            except ValueError:
                return None
    return None


class SidecarClient:
    """Spawns `ks_sidecar` over stdio and exchanges newline-delimited JSON-RPC 2.0 messages.

    Thread-safe: writes to stdin are serialized via `_write_lock` and a persistent
    background `_stdout_reader` thread demultiplexes responses by JSON-RPC `id`
    into per-request queues while preserving backward-compatible `read_message()`
    for raw/unregistered IDs and `-32700` parse errors.
    """

    def __init__(
        self,
        command: Optional[List[str]] = None,
        cwd: Optional[Path] = None,
        env_overrides: Optional[Dict[str, str]] = None,
    ) -> None:
        self.command = command or [
            "uv",
            "run",
            "--project",
            str(SIDECAR_DIR),
            "python",
            "-m",
            "ks_sidecar",
        ]
        self.cwd = cwd or REPO_ROOT
        env = os.environ.copy()
        if env_overrides:
            env.update(env_overrides)
        self.proc = subprocess.Popen(
            self.command,
            cwd=str(self.cwd),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
            env=env,
        )
        self._next_id = 1
        self._write_lock = threading.Lock()
        self._state_lock = threading.Lock()
        self._pending: Dict[int, queue.Queue[Any]] = {}
        self._unclaimed_queue: queue.Queue[Any] = queue.Queue()
        self._reader_eof = False
        self._stderr_lines: List[str] = []

        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()
        self._stdout_thread = threading.Thread(target=self._stdout_reader, daemon=True)
        self._stdout_thread.start()

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self._stderr_lines.append(line.rstrip("\r\n"))

    def _route_message(self, msg: Dict[str, Any]) -> None:
        is_notification = ("id" not in msg or msg.get("id") is None) and ("method" in msg)
        with self._state_lock:
            if is_notification:
                if msg.get("method") == "progress" and isinstance(msg.get("params"), dict):
                    target_id = _coerce_int_id(msg["params"].get("id"))
                    if target_id is not None:
                        if target_id in self._pending:
                            self._pending[target_id].put(msg)
                        else:
                            self._unclaimed_queue.put(msg)
                        return
                if len(self._pending) == 1:
                    only_queue = next(iter(self._pending.values()))
                    only_queue.put(msg)
                    return
                self._unclaimed_queue.put(msg)
                return

            req_id = _coerce_int_id(msg.get("id"))
            if req_id is not None and req_id in self._pending:
                self._pending[req_id].put(msg)
                return

            self._unclaimed_queue.put(msg)

    def _stdout_reader(self) -> None:
        assert self.proc.stdout is not None
        try:
            while True:
                raw_line = self.proc.stdout.readline()
                if raw_line == "":
                    break
                stripped = raw_line.strip()
                if not stripped:
                    continue
                try:
                    msg = json.loads(stripped)
                except json.JSONDecodeError:
                    self._stderr_lines.append(f"[rpc_client] invalid JSON line from sidecar: {stripped!r}")
                    continue
                if isinstance(msg, dict):
                    self._route_message(msg)
        finally:
            with self._state_lock:
                self._reader_eof = True
                self._unclaimed_queue.put(_EOF_SENTINEL)
                for q in self._pending.values():
                    q.put(_EOF_SENTINEL)

    def send_raw(self, raw_line: str) -> None:
        assert self.proc.stdin is not None
        line = raw_line.rstrip("\n") + "\n"
        with self._write_lock:
            self.proc.stdin.write(line)
            self.proc.stdin.flush()

    def read_message(self, timeout: float = 30.0) -> Dict[str, Any]:
        try:
            item = self._unclaimed_queue.get(timeout=max(0.01, timeout))
        except queue.Empty as exc:
            raise TimeoutError(
                f"Timed out after {timeout}s waiting for sidecar stdout; stderr={self._stderr_lines[-10:]}"
            ) from exc
        if item is _EOF_SENTINEL:
            self._unclaimed_queue.put(_EOF_SENTINEL)
            raise EOFError(
                f"Sidecar stdout closed unexpectedly; stderr={self._stderr_lines[-10:]}"
            )
        return item

    def call_with_notifications(
        self,
        method: str,
        params: Optional[Dict[str, Any]] = None,
        timeout: float = 60.0,
        on_notification: Optional[Callable[[Dict[str, Any]], None]] = None,
    ) -> RpcCallResult:
        req_queue: queue.Queue[Any] = queue.Queue()
        with self._state_lock:
            if self._reader_eof:
                raise EOFError(
                    f"Sidecar stdout closed unexpectedly; stderr={self._stderr_lines[-10:]}"
                )
            req_id = self._next_id
            self._next_id += 1
            self._pending[req_id] = req_queue

        payload = {
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params if params is not None else {},
        }
        notifications: List[Dict[str, Any]] = []
        deadline = time.monotonic() + timeout
        try:
            self.send_raw(json.dumps(payload, ensure_ascii=False))
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise TimeoutError(
                        f"Timed out after {timeout}s waiting for response id={req_id} ({method}); stderr={self._stderr_lines[-10:]}"
                    )
                try:
                    msg = req_queue.get(timeout=remaining)
                except queue.Empty as exc:
                    raise TimeoutError(
                        f"Timed out after {timeout}s waiting for response id={req_id} ({method}); stderr={self._stderr_lines[-10:]}"
                    ) from exc
                if msg is _EOF_SENTINEL:
                    raise EOFError(
                        f"Sidecar stdout closed unexpectedly; stderr={self._stderr_lines[-10:]}"
                    )
                if ("id" not in msg or msg.get("id") is None) and "method" in msg:
                    notifications.append(msg)
                    if on_notification is not None:
                        on_notification(msg)
                    continue
                if _coerce_int_id(msg.get("id")) == req_id:
                    return RpcCallResult(response=msg, notifications=notifications)
                notifications.append(msg)
        finally:
            with self._state_lock:
                self._pending.pop(req_id, None)

    def call(
        self,
        method: str,
        params: Optional[Dict[str, Any]] = None,
        timeout: float = 60.0,
    ) -> Dict[str, Any]:
        res = self.call_with_notifications(method, params=params, timeout=timeout)
        return res.response

    def notify(self, method: str, params: Optional[Dict[str, Any]] = None) -> None:
        payload = {
            "jsonrpc": "2.0",
            "method": method,
            "params": params if params is not None else {},
        }
        self.send_raw(json.dumps(payload, ensure_ascii=False))

    def shutdown(self, timeout: float = 10.0) -> int:
        try:
            resp = self.call("shutdown", timeout=timeout)
            assert resp.get("result") == {"ok": True}
            return self.proc.wait(timeout=timeout)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5)

    def close(self) -> None:
        if self.proc.poll() is None:
            try:
                with self._write_lock:
                    if self.proc.stdin:
                        self.proc.stdin.close()
            except OSError:
                pass
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)
        self._stdout_thread.join(timeout=1.0)
        self._stderr_thread.join(timeout=1.0)

    def __enter__(self) -> "SidecarClient":
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()
