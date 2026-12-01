"""Reusable opaque-box stdio JSON-RPC 2.0 client for ks_sidecar."""

from __future__ import annotations

import json
import os
import subprocess
import threading
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Dict, List, Optional

REPO_ROOT = Path(__file__).resolve().parents[3]
SIDECAR_DIR = REPO_ROOT / "sidecar"


@dataclass
class RpcCallResult:
    response: Dict[str, Any]
    notifications: List[Dict[str, Any]]


class SidecarClient:
    """Spawns `ks_sidecar` over stdio and exchanges newline-delimited JSON-RPC 2.0 messages."""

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
        self._stderr_lines: List[str] = []
        self._stderr_thread = threading.Thread(target=self._drain_stderr, daemon=True)
        self._stderr_thread.start()

    def _drain_stderr(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self._stderr_lines.append(line.rstrip("\r\n"))

    def send_raw(self, raw_line: str) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(raw_line.rstrip("\n") + "\n")
        self.proc.stdin.flush()

    def read_message(self, timeout: float = 30.0) -> Dict[str, Any]:
        assert self.proc.stdout is not None
        holder: List[Any] = []

        def _read() -> None:
            assert self.proc.stdout is not None
            line = self.proc.stdout.readline()
            holder.append(line)

        t = threading.Thread(target=_read, daemon=True)
        t.start()
        t.join(timeout=timeout)
        if t.is_alive():
            raise TimeoutError(f"Timed out after {timeout}s waiting for sidecar stdout; stderr={self._stderr_lines[-10:]}")
        if not holder or holder[0] == "":
            raise EOFError(f"Sidecar stdout closed unexpectedly; stderr={self._stderr_lines[-10:]}")
        return json.loads(holder[0])

    def call_with_notifications(
        self,
        method: str,
        params: Optional[Dict[str, Any]] = None,
        timeout: float = 60.0,
    ) -> RpcCallResult:
        req_id = self._next_id
        self._next_id += 1
        payload = {
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params if params is not None else {},
        }
        self.send_raw(json.dumps(payload, ensure_ascii=False))
        notifications: List[Dict[str, Any]] = []
        deadline = time.monotonic() + timeout
        while True:
            remaining = max(0.1, deadline - time.monotonic())
            msg = self.read_message(timeout=remaining)
            if "id" not in msg or msg.get("id") is None and "method" in msg:
                notifications.append(msg)
                continue
            if msg.get("id") == req_id:
                return RpcCallResult(response=msg, notifications=notifications)
            # Unexpected id (e.g. from prior call)
            notifications.append(msg)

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
                if self.proc.stdin:
                    self.proc.stdin.close()
            except OSError:
                pass
            try:
                self.proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)

    def __enter__(self) -> "SidecarClient":
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()
