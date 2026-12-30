"""Real Tauri + Python Sidecar live Windows desktop E2E smoke harness.

Exercises:
  Stage 1: Direct Python sidecar (or bundled ks-sidecar.exe with --release)
           JSON-RPC ping, parse on deterministic PDF fixture, optional R2
           concurrency ping-during-parse check, clean shutdown, 0 orphans.
  Stage 2: Real Tauri knowstar.exe launch with isolated WebView2 profile & CDP
           remote debugging port, UIA window verification, CDP #root mount &
           zero-exception check, live Tauri IPC (app_info, sidecar_ping,
           export_check_tools), graceful WM_CLOSE exit, and 0 orphan processes.

Usage:
  uv --directory sidecar run python tests/e2e/desktop_smoke.py --skip-build --json
"""

from __future__ import annotations

import argparse
from collections import deque
from dataclasses import asdict, dataclass, field
import functools
import http.server
import json
import os
from pathlib import Path
import queue
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any, Collection, Dict, List, Optional, Set, Tuple
import urllib.error
import urllib.request

if hasattr(sys.stdout, "reconfigure"):
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
if hasattr(sys.stderr, "reconfigure"):
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

E2E_ROOT = Path(__file__).resolve().parent
REPO_ROOT = E2E_ROOT.parents[1]
DESKTOP_DIR = REPO_ROOT / "apps" / "desktop"
SRC_TAURI_DIR = DESKTOP_DIR / "src-tauri"
SIDECAR_DIR = REPO_ROOT / "sidecar"
MODELS_DIR = SIDECAR_DIR / "models"
# Allow smoke runs against a fresh, isolated Vite output without touching the user's dist.
DIST_DIR = Path(os.environ.get("KNOWSTAR_SMOKE_DIST") or DESKTOP_DIR / "dist")

if str(E2E_ROOT) not in sys.path:
    sys.path.insert(0, str(E2E_ROOT))

from fixtures.generate_fixtures import _build_pdf, _render_rgb_for_pdf  # noqa: E402


class SmokeError(RuntimeError):
    """Raised when a pre-flight check or live desktop smoke assertion fails."""


@dataclass
class SidecarSmokeResult:
    command: List[str]
    ping: Dict[str, Any]
    parse_pages: int
    parse_sections: int
    concurrency_checked: bool
    concurrent_ping_sec: Optional[float]
    shutdown_returncode: int
    orphan_processes: List[Dict[str, Any]]


@dataclass
class DesktopSmokeResult:
    executable: str
    release: bool
    cdp_port: int
    uia_window_title: str
    root_mounted: bool
    app_info: Dict[str, Any]
    sidecar_ping: Dict[str, Any]
    export_check_tools: Dict[str, Any]
    runtime_exceptions: List[str]
    console_errors: List[str]
    graceful_exit: bool
    exit_code: int
    orphan_processes: List[Dict[str, Any]]
    data_dir_existed: bool = False
    root_text_preview: str = ""
    dom_summary: Dict[str, Any] = field(default_factory=dict)


@dataclass
class FullSmokeReport:
    passed: bool
    preflight: Dict[str, Any]
    stage1_sidecar: Optional[SidecarSmokeResult] = None
    stage2_desktop: Optional[DesktopSmokeResult] = None
    errors: List[str] = field(default_factory=list)


class _StdioJsonRpcClient:
    """Self-contained thread-safe line-delimited JSON-RPC 2.0 client over stdio."""

    def __init__(self, command: List[str], cwd: Path, env: Dict[str, str]) -> None:
        self._proc = subprocess.Popen(
            command,
            cwd=str(cwd),
            env=env,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
            bufsize=1,
        )
        self._write_lock = threading.Lock()
        self._pending_lock = threading.Lock()
        self._pending: Dict[int, "queue.Queue[Dict[str, Any]]"] = {}
        self._next_id = 1
        self._stderr_lines: List[str] = []
        self._closed = False

        self._stdout_thread = threading.Thread(target=self._read_stdout, daemon=True)
        self._stderr_thread = threading.Thread(target=self._read_stderr, daemon=True)
        self._stdout_thread.start()
        self._stderr_thread.start()

    def _read_stderr(self) -> None:
        assert self._proc.stderr is not None
        for line in self._proc.stderr:
            self._stderr_lines.append(line.rstrip())

    def _read_stdout(self) -> None:
        assert self._proc.stdout is not None
        for raw in self._proc.stdout:
            text = raw.strip()
            if not text:
                continue
            try:
                msg = json.loads(text)
            except json.JSONDecodeError:
                continue
            if "id" in msg and msg["id"] is not None:
                req_id = msg["id"]
                with self._pending_lock:
                    q = self._pending.get(req_id)
                if q is not None:
                    q.put(msg)

    def call(self, method: str, params: Optional[Dict[str, Any]] = None, timeout: float = 30.0) -> Any:
        if self._proc.poll() is not None:
            raise SmokeError(
                f"Sidecar exited prematurely (rc={self._proc.returncode}) before '{method}'. "
                f"stderr={self.stderr_tail()}"
            )
        with self._pending_lock:
            req_id = self._next_id
            self._next_id += 1
            resp_q: "queue.Queue[Dict[str, Any]]" = queue.Queue()
            self._pending[req_id] = resp_q

        payload = json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params or {}}) + "\n"
        try:
            with self._write_lock:
                assert self._proc.stdin is not None
                self._proc.stdin.write(payload)
                self._proc.stdin.flush()
            msg = resp_q.get(timeout=timeout)
        except queue.Empty as exc:
            raise SmokeError(
                f"Sidecar JSON-RPC '{method}' timed out after {timeout}s. stderr={self.stderr_tail()}"
            ) from exc
        finally:
            with self._pending_lock:
                self._pending.pop(req_id, None)

        if "error" in msg and msg["error"] is not None:
            raise SmokeError(f"Sidecar JSON-RPC '{method}' returned error: {msg['error']}")
        return msg.get("result")

    def shutdown(self, timeout: float = 10.0) -> int:
        if self._proc.poll() is not None:
            return self._proc.returncode or 0
        try:
            self.call("shutdown", {}, timeout=min(timeout, 5.0))
        except SmokeError:
            pass
        try:
            if self._proc.stdin and not self._proc.stdin.closed:
                self._proc.stdin.close()
        except OSError:
            pass
        try:
            rc = self._proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self._proc.kill()
            self._proc.wait(timeout=5.0)
            raise SmokeError(f"Sidecar did not exit within {timeout}s after shutdown. stderr={self.stderr_tail()}")
        self._stdout_thread.join(timeout=2.0)
        self._stderr_thread.join(timeout=2.0)
        return rc

    def force_kill(self) -> None:
        if self._proc.poll() is None:
            self._proc.kill()
            try:
                self._proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                pass

    def stderr_tail(self, limit: int = 15) -> str:
        return "\n".join(self._stderr_lines[-limit:])


def _find_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def _get_node_version() -> str:
    node_exe = shutil.which("node")
    if not node_exe:
        raise SmokeError("Node.js is not installed or not on PATH (requires >= 22).")
    proc = subprocess.run([node_exe, "-v"], capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise SmokeError(f"Failed to query `node -v`: {proc.stderr.strip()}")
    ver = proc.stdout.strip()
    m = re.match(r"^v?(\d+)\.", ver)
    if not m or int(m.group(1)) < 22:
        raise SmokeError(f"Node.js >= 22 required for native WebSocket/fetch CDP probe (found {ver!r}).")
    return ver


def _get_webview2_version() -> str:
    if sys.platform != "win32":
        raise SmokeError("desktop_smoke.py requires Windows (WebView2 + UIA).")
    import winreg  # noqa: PLC0415

    client_guid = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    candidates = [
        (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{client_guid}"),
        (winreg.HKEY_LOCAL_MACHINE, rf"SOFTWARE\Microsoft\EdgeUpdate\Clients\{client_guid}"),
        (winreg.HKEY_CURRENT_USER, rf"Software\Microsoft\EdgeUpdate\Clients\{client_guid}"),
    ]
    for hive, subkey in candidates:
        try:
            with winreg.OpenKey(hive, subkey) as key:
                pv, _ = winreg.QueryValueEx(key, "pv")
                if pv:
                    return str(pv)
        except OSError:
            continue
    raise SmokeError("Microsoft Edge WebView2 Runtime was not detected in Windows registry.")


ProcessKey = Tuple[int, Optional[int]]


def list_all_processes() -> List[Dict[str, Any]]:
    """Return all active Windows processes with ProcessId, ParentProcessId, Name, CommandLine, CreationMs."""
    if sys.platform != "win32":
        return []
    ps_script = (
        "$procs = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name, CommandLine, "
        "@{Name='CreationMs';Expression={if ($null -ne $_.CreationDate) { ([DateTimeOffset]$_.CreationDate).ToUnixTimeMilliseconds() } else { $null }}}; "
        "if ($null -eq $procs) { '[]' } else { @($procs) | ConvertTo-Json -Compress }"
    )
    proc = subprocess.run(
        ["powershell", "-NoProfile", "-Command", ps_script],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    raw = (proc.stdout or "").strip()
    if not raw or raw == "null":
        return []
    parsed = json.loads(raw)
    if isinstance(parsed, dict):
        return [parsed]
    return list(parsed)


def _proc_creation_ms(proc: Dict[str, Any]) -> Optional[int]:
    val = proc.get("CreationMs")
    if val is None:
        return None
    try:
        return int(val)
    except (TypeError, ValueError):
        return None


def _proc_key(proc: Dict[str, Any]) -> Optional[ProcessKey]:
    pid = proc.get("ProcessId")
    if pid is None:
        return None
    return (int(pid), _proc_creation_ms(proc))


def _normalize_proc_keys(
    procs: Optional[Collection[ProcessKey] | Dict[int, Optional[int]]],
) -> Set[ProcessKey]:
    if not procs:
        return set()
    if isinstance(procs, dict):
        return {(int(pid), None if ms is None else int(ms)) for pid, ms in procs.items()}
    return {(int(pid), None if ms is None else int(ms)) for pid, ms in procs}


def _snapshot_preexisting_procs(all_procs: Optional[List[Dict[str, Any]]] = None) -> Set[ProcessKey]:
    """Capture active (ProcessId, CreationMs) pairs prior to spawning a process under test."""
    procs = list_all_processes() if all_procs is None else all_procs
    snap: Set[ProcessKey] = set()
    for p in procs:
        key = _proc_key(p)
        if key is not None:
            snap.add(key)
    return snap


def _before_desktop_launch() -> Set[ProcessKey]:
    running = list_all_processes()
    if any(str(proc.get("Name", "")).lower() == "knowstar.exe" for proc in running):
        raise RuntimeError("KnowStar is already running. No smoke-test app was launched.")
    return _snapshot_preexisting_procs(running)


def _is_knowstar_related(proc: Dict[str, Any]) -> bool:
    name = str(proc.get("Name", "")).lower()
    cmdline = str(proc.get("CommandLine") or "")
    if name in ("knowstar.exe", "ks-sidecar.exe"):
        return True
    if name in ("python.exe", "pythonw.exe") and "ks_sidecar" in cmdline:
        return True
    return False


_CORE_RUNTIME_NAMES = frozenset(
    {
        "knowstar.exe",
        "ks-sidecar.exe",
        "msedgewebview2.exe",
        "uv.exe",
        "python.exe",
        "pythonw.exe",
        "conhost.exe",
        "cmd.exe",
        "powershell.exe",
        "typst.exe",
        "pandoc.exe",
    }
)

_IGNORED_HOST_DAEMON_NAMES: frozenset[str] = frozenset()


def _is_ignored_host_daemon(proc: Dict[str, Any]) -> bool:
    """Return True for opt-in ignored third-party host helper daemons (via KS_SMOKE_IGNORED_DAEMONS)."""
    if _is_knowstar_related(proc):
        return False
    name = str(proc.get("Name", "")).lower()
    if name in _CORE_RUNTIME_NAMES:
        return False
    if name in _IGNORED_HOST_DAEMON_NAMES:
        return True
    extra_raw = os.environ.get("KS_SMOKE_IGNORED_DAEMONS", "").strip()
    if not extra_raw:
        return False
    configured = {item.strip().lower() for item in extra_raw.split(",") if item.strip()}
    return name in configured


def list_knowstar_related_processes() -> List[Dict[str, Any]]:
    """Return active knowstar.exe, ks-sidecar.exe, or python ks_sidecar processes."""
    return [p for p in list_all_processes() if _is_knowstar_related(p)]


def _collect_descendant_pids(
    root_pid: int,
    *,
    preexisting_procs: Optional[Collection[ProcessKey] | Dict[int, Optional[int]]] = None,
    root_creation_ms: Optional[int] = None,
    min_creation_ms: Optional[int] = None,
    all_procs: Optional[List[Dict[str, Any]]] = None,
) -> Set[ProcessKey]:
    """Return (pid, creation_ms) for root_pid and all descendant processes created after root_pid."""
    procs = list_all_processes() if all_procs is None else all_procs
    preexisting_set = _normalize_proc_keys(preexisting_procs)
    preexisting_pids = {pid for pid, _ in preexisting_set}

    proc_by_pid: Dict[int, Dict[str, Any]] = {}
    children_by_ppid: Dict[int, List[Dict[str, Any]]] = {}
    for p in procs:
        pid = p.get("ProcessId")
        if pid is None:
            continue
        pid_i = int(pid)
        proc_by_pid[pid_i] = p
        ppid = p.get("ParentProcessId")
        if ppid is not None:
            children_by_ppid.setdefault(int(ppid), []).append(p)

    root_proc = proc_by_pid.get(root_pid)
    resolved_root_ms = _proc_creation_ms(root_proc) if root_proc is not None else None
    if resolved_root_ms is None:
        resolved_root_ms = root_creation_ms
    floor_ms = resolved_root_ms if resolved_root_ms is not None else min_creation_ms

    root_key: ProcessKey = (root_pid, resolved_root_ms)
    if root_proc is not None and (
        root_key in preexisting_set or (resolved_root_ms is None and root_pid in preexisting_pids)
    ):
        return set()

    seen: Set[ProcessKey] = {root_key}
    stack: List[ProcessKey] = [(root_pid, floor_ms)]
    while stack:
        cur_pid, cur_ms = stack.pop()
        for child in children_by_ppid.get(cur_pid, []):
            if _is_ignored_host_daemon(child):
                continue
            child_pid_raw = child.get("ProcessId")
            if child_pid_raw is None:
                continue
            child_pid = int(child_pid_raw)
            child_ms = _proc_creation_ms(child)
            child_key: ProcessKey = (child_pid, child_ms)

            if child_key in preexisting_set:
                continue
            if child_ms is None and child_pid in preexisting_pids:
                continue
            if child_ms is not None:
                if cur_ms is not None and child_ms < cur_ms:
                    continue
                if floor_ms is not None and child_ms < floor_ms:
                    continue

            if child_key not in seen:
                seen.add(child_key)
                next_ms = child_ms if child_ms is not None else cur_ms
                stack.append((child_pid, next_ms))
    return seen


def _find_orphan_processes(
    tracked_procs: Collection[ProcessKey | int],
    include_knowstar: bool = True,
    *,
    preexisting_procs: Optional[Collection[ProcessKey] | Dict[int, Optional[int]]] = None,
    run_start_ms: Optional[int] = None,
    all_procs: Optional[List[Dict[str, Any]]] = None,
) -> List[Dict[str, Any]]:
    """Find tracked processes still alive, newly spawned reparented sidecars, or knowstar.exe."""
    procs = list_all_processes() if all_procs is None else all_procs
    preexisting_set = _normalize_proc_keys(preexisting_procs)
    preexisting_pids = {pid for pid, _ in preexisting_set}

    alive_ms_by_pid: Dict[int, Optional[int]] = {}
    for p in procs:
        if p.get("ProcessId") is not None:
            alive_ms_by_pid[int(p["ProcessId"])] = _proc_creation_ms(p)

    tracked_keys: Set[ProcessKey] = set()
    tracked_pids_no_ts: Set[int] = set()
    tracked_min_ms_by_pid: Dict[int, int] = {}
    for item in tracked_procs:
        if isinstance(item, int):
            tracked_pids_no_ts.add(item)
            continue
        t_pid = int(item[0])
        t_ms = None if item[1] is None else int(item[1])
        tracked_keys.add((t_pid, t_ms))
        if t_ms is None:
            tracked_pids_no_ts.add(t_pid)
        elif t_pid not in tracked_min_ms_by_pid or t_ms < tracked_min_ms_by_pid[t_pid]:
            tracked_min_ms_by_pid[t_pid] = t_ms

    orphans: List[Dict[str, Any]] = []
    for p in procs:
        if _is_ignored_host_daemon(p):
            continue
        pid = p.get("ProcessId")
        ppid = p.get("ParentProcessId")
        if pid is None:
            continue
        pid_i = int(pid)
        ppid_i = int(ppid) if ppid is not None else -1
        creation_ms = _proc_creation_ms(p)
        key: ProcessKey = (pid_i, creation_ms)
        name = str(p.get("Name", "")).lower()

        if key in preexisting_set:
            continue
        if creation_ms is None and pid_i in preexisting_pids:
            continue

        is_tracked_match = key in tracked_keys or (
            pid_i in tracked_pids_no_ts
            and (creation_ms is None or run_start_ms is None or creation_ms >= run_start_ms)
        )
        if is_tracked_match:
            orphans.append(p)
        elif include_knowstar and name == "knowstar.exe":
            if run_start_ms is None or creation_ms is None or creation_ms >= run_start_ms:
                orphans.append(p)
        elif _is_knowstar_related(p) and name != "knowstar.exe":
            if run_start_ms is not None and creation_ms is not None and creation_ms < run_start_ms:
                continue
            is_child_of_tracked = ppid_i in tracked_pids_no_ts or (
                ppid_i in tracked_min_ms_by_pid
                and (creation_ms is None or creation_ms >= tracked_min_ms_by_pid[ppid_i])
            )
            parent_alive = False
            if ppid_i > 0 and ppid_i in alive_ms_by_pid:
                parent_ms = alive_ms_by_pid[ppid_i]
                if parent_ms is None or creation_ms is None or parent_ms <= creation_ms:
                    parent_alive = True
            if is_child_of_tracked or (ppid_i > 0 and not parent_alive):
                orphans.append(p)
    return orphans


def run_preflight() -> Dict[str, Any]:
    node_ver = _get_node_version()
    wv2_ver = _get_webview2_version()
    existing = list_knowstar_related_processes()
    existing_knowstar = [p for p in existing if str(p.get("Name", "")).lower() == "knowstar.exe"]
    if existing_knowstar:
        raise SmokeError(
            "An existing knowstar.exe process is already running "
            f"({existing_knowstar}). Close it before running desktop_smoke.py "
            "(tauri_plugin_single_instance causes a second instance to exit)."
        )
    return {
        "platform": sys.platform,
        "node": node_ver,
        "webview2": wv2_ver,
        "models_dir": str(MODELS_DIR),
        "models_dir_exists": MODELS_DIR.is_dir(),
        "preexisting_sidecar_pids": [int(p["ProcessId"]) for p in existing if p.get("ProcessId") is not None],
    }


def _make_smoke_tmp_dir() -> Path:
    override = os.environ.get("KNOWSTAR_SMOKE_TMP")
    if override:
        base = Path(override)
        base.mkdir(parents=True, exist_ok=True)
    # Never clean up the directory supplied by the caller, only our unique child.
    return Path(tempfile.mkdtemp(prefix="knowstar_smoke_", dir=override or None))


def _cleanup_tmp_dir(tmp_dir: Path) -> None:
    if not tmp_dir.exists():
        return
    for attempt in range(6):
        try:
            shutil.rmtree(tmp_dir)
            return
        except OSError:
            if attempt == 5:
                shutil.rmtree(tmp_dir, ignore_errors=True)
                return
            time.sleep(0.25)


def _create_smoke_pdf(target_dir: Path, multi_page_for_concurrency: bool = False) -> Path:
    pdf_path = target_dir / "smoke_sample.pdf"
    if multi_page_for_concurrency:
        pages: List[Dict[str, Any]] = []
        for idx in range(1, 5):
            w, h, rgb = _render_rgb_for_pdf([f"KNOWSTAR SMOKE PAGE {idx}", "EIGENVALUE LAMBDA", "CONCURRENCY TEST"])
            pages.append({"text_lines": [f"KnowStar Smoke Page {idx}: linear algebra."], "image_rgb": (w, h, rgb)})
        pdf_bytes = _build_pdf(pages)
    else:
        pdf_bytes = _build_pdf(
            pages=[
                {
                    "text_lines": [
                        "KnowStar Smoke Test Document",
                        "Section 1: Eigenvalues and Eigenvectors",
                        "Definition: A v = lambda v for nonzero vector v.",
                    ]
                },
                {
                    "text_lines": [
                        "Section 2: Spectral Theorem",
                        "Symmetric real matrices admit orthogonal eigenbases.",
                    ]
                },
            ]
        )
    pdf_path.write_bytes(pdf_bytes)
    return pdf_path


def run_sidecar_smoke(
    *,
    release: bool = False,
    check_r2_concurrency: bool = False,
    timeout: float = 60.0,
    work_dir: Optional[Path] = None,
) -> SidecarSmokeResult:
    created_tmp = work_dir is None
    tmp_dir = work_dir or _make_smoke_tmp_dir()
    client: Optional[_StdioJsonRpcClient] = None
    try:
        if release:
            exe = _release_sidecar_path()
            cmd = [str(exe)]
            cwd = exe.parent
        else:
            uv_exe = shutil.which("uv") or "uv"
            cmd = [uv_exe, "run", "--project", str(SIDECAR_DIR), "python", "-m", "ks_sidecar"]
            cwd = SIDECAR_DIR

        env = os.environ.copy()
        env["KNOWSTAR_MODELS_DIR"] = str(MODELS_DIR)

        pdf_path = _create_smoke_pdf(tmp_dir, multi_page_for_concurrency=check_r2_concurrency)
        preexisting_procs = _snapshot_preexisting_procs()
        run_start_ms = int(time.time() * 1000)
        client = _StdioJsonRpcClient(cmd, cwd=cwd, env=env)
        tracked_procs = _collect_descendant_pids(
            client._proc.pid,
            preexisting_procs=preexisting_procs,
            min_creation_ms=run_start_ms,
        )
        root_creation_ms = next(
            (ms for pid, ms in tracked_procs if pid == client._proc.pid and ms is not None),
            None,
        )
        effective_start_ms = root_creation_ms if root_creation_ms is not None else run_start_ms

        ping_res = client.call("ping", {}, timeout=min(timeout, 20.0))
        tracked_procs |= _collect_descendant_pids(
            client._proc.pid,
            preexisting_procs=preexisting_procs,
            root_creation_ms=root_creation_ms,
            min_creation_ms=effective_start_ms,
        )
        if not isinstance(ping_res, dict) or not ping_res.get("version") or not ping_res.get("python"):
            raise SmokeError(f"Unexpected sidecar ping payload: {ping_res!r}")

        concurrent_ping_sec: Optional[float] = None
        if check_r2_concurrency:
            parse_box: Dict[str, Any] = {}
            parse_err: List[BaseException] = []

            def _do_parse() -> None:
                try:
                    parse_box["res"] = client.call(
                        "parse",
                        {"path": str(pdf_path), "ocr": "force"},
                        timeout=timeout,
                    )
                except BaseException as exc:  # noqa: BLE001
                    parse_err.append(exc)

            t = threading.Thread(target=_do_parse, daemon=True)
            t.start()
            time.sleep(0.08)
            t0 = time.monotonic()
            conc_ping = client.call("ping", {}, timeout=2.0)
            concurrent_ping_sec = round(time.monotonic() - t0, 3)
            if not isinstance(conc_ping, dict) or not conc_ping.get("version"):
                raise SmokeError(f"Concurrent ping returned invalid payload: {conc_ping!r}")
            if concurrent_ping_sec >= 2.0:
                raise SmokeError(f"Concurrent ping took {concurrent_ping_sec}s (>= 2.0s)")
            t.join(timeout=timeout)
            if parse_err:
                raise parse_err[0]
            parse_res = parse_box.get("res")
        else:
            parse_res = client.call("parse", {"path": str(pdf_path), "ocr": "auto"}, timeout=timeout)

        if not isinstance(parse_res, dict) or "doctree" not in parse_res:
            raise SmokeError(f"Unexpected sidecar parse result: {parse_res!r}")
        doctree = parse_res["doctree"]
        page_count = int(doctree.get("page_count") or 0)
        sections = doctree.get("sections") or []
        if page_count <= 0 or not sections:
            raise SmokeError(f"Sidecar parse produced invalid doctree: {doctree!r}")

        tracked_procs |= _collect_descendant_pids(
            client._proc.pid,
            preexisting_procs=preexisting_procs,
            root_creation_ms=root_creation_ms,
            min_creation_ms=effective_start_ms,
        )
        rc = client.shutdown(timeout=10.0)
        client = None
        if rc != 0:
            raise SmokeError(f"Sidecar exited with non-zero code after shutdown: {rc}")

        # Allow brief OS process-table settlement then assert 0 orphans spawned by this run
        deadline = time.monotonic() + 5.0
        sidecar_orphans = _find_orphan_processes(
            tracked_procs,
            include_knowstar=False,
            preexisting_procs=preexisting_procs,
            run_start_ms=effective_start_ms,
        )
        while sidecar_orphans and time.monotonic() < deadline:
            time.sleep(0.2)
            sidecar_orphans = _find_orphan_processes(
                tracked_procs,
                include_knowstar=False,
                preexisting_procs=preexisting_procs,
                run_start_ms=effective_start_ms,
            )
        if sidecar_orphans:
            raise SmokeError(f"Orphan sidecar processes detected after shutdown: {sidecar_orphans}")

        return SidecarSmokeResult(
            command=cmd,
            ping=ping_res,
            parse_pages=page_count,
            parse_sections=len(sections),
            concurrency_checked=check_r2_concurrency,
            concurrent_ping_sec=concurrent_ping_sec,
            shutdown_returncode=rc,
            orphan_processes=sidecar_orphans,
        )
    finally:
        if client is not None:
            client.force_kill()
        if created_tmp:
            _cleanup_tmp_dir(tmp_dir)


def _desktop_exe_path(release: bool) -> Path:
    profile = "release" if release else "debug"
    cargo = shutil.which("cargo") or "cargo"
    metadata = subprocess.run(
        [cargo, "metadata", "--no-deps", "--format-version", "1",
         "--manifest-path", str(SRC_TAURI_DIR / "Cargo.toml")],
        cwd=REPO_ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
    )
    if metadata.returncode:
        raise SmokeError(f"Cannot resolve the Cargo target directory: {metadata.stderr[-1500:]}")
    target = Path(json.loads(metadata.stdout)["target_directory"])
    return target / profile / "knowstar.exe"


def _release_sidecar_path() -> Path:
    # Match SidecarManager's two resource layouts next to the release executable.
    bundle = _desktop_exe_path(release=True).parent / "sidecar"
    for exe in (bundle / "ks-sidecar.exe", bundle / "ks-sidecar" / "ks-sidecar.exe"):
        if exe.is_file():
            return exe
    raise SmokeError(f"Release sidecar executable not found under {bundle}")


def _build_desktop_artifacts(release: bool) -> None:
    pnpm_exe = shutil.which("pnpm") or "pnpm"
    fe_proc = subprocess.run(
        [pnpm_exe, "--filter", "@knowstar/desktop", "build"],
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if fe_proc.returncode != 0:
        raise SmokeError(f"Frontend build failed (rc={fe_proc.returncode}):\n{fe_proc.stderr[-1500:]}")

    cargo_exe = shutil.which("cargo") or "cargo"
    cargo_cmd = [cargo_exe, "build", "--manifest-path", str(SRC_TAURI_DIR / "Cargo.toml")]
    if release:
        cargo_cmd.extend(["--release", "--features", "tauri/custom-protocol"])
    rs_proc = subprocess.run(
        cargo_cmd,
        cwd=str(REPO_ROOT),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if rs_proc.returncode != 0:
        raise SmokeError(f"Cargo build failed (rc={rs_proc.returncode}):\n{rs_proc.stderr[-1500:]}")


def _query_uia_window(pid: int) -> Optional[Dict[str, Any]]:
    ps_script = (
        "Add-Type -AssemblyName UIAutomationClient; "
        "Add-Type -AssemblyName UIAutomationTypes; "
        "$root = [System.Windows.Automation.AutomationElement]::RootElement; "
        f"$cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty, [int]{pid}); "
        "$wins = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $cond); "
        "$best = $null; "
        "foreach ($w in $wins) { "
        "  $r = $w.Current.BoundingRectangle; "
        "  $area = [double]$r.Width * [double]$r.Height; "
        "  if ($r.Width -ge 200 -and $r.Height -ge 200) { "
        "    if ($null -eq $best -or ($best.title -ne 'KnowStar' -and ($w.Current.Name -eq 'KnowStar' -or $area -gt $best.area))) { "
        "      $best = @{ title = $w.Current.Name; hwnd = [int64]$w.Current.NativeWindowHandle; width = [int]$r.Width; height = [int]$r.Height; area = $area }; "
        "    } "
        "  } "
        "} "
        "if ($null -eq $best) { '' } else { $best | ConvertTo-Json -Compress }"
    )
    proc = subprocess.run(
        ["powershell", "-NoProfile", "-Command", ps_script],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    raw = (proc.stdout or "").strip()
    if not raw:
        return None
    try:
        info = json.loads(raw)
        if info.get("title") or info.get("hwnd"):
            return dict(info)
    except json.JSONDecodeError:
        pass
    return None


def _port_open(host: str, port: int) -> bool:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.settimeout(0.4)
        return sock.connect_ex((host, port)) == 0


class _QuietStaticHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        return


def _start_dist_server(dist_dir: Path, port: int = 1420) -> http.server.ThreadingHTTPServer:
    handler = functools.partial(_QuietStaticHandler, directory=str(dist_dir))
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server


def _urlopen_no_proxy(url: str, timeout: float):
    """Open a loopback HTTP URL directly without routing through http_proxy/https_proxy."""
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return opener.open(url, timeout=timeout)


def _verify_knowstar_frontend_http(port: int = 1420) -> None:
    url = f"http://127.0.0.1:{port}/"
    try:
        with _urlopen_no_proxy(url, timeout=2.0) as resp:
            status = getattr(resp, "status", 200)
            body = resp.read(65536).decode("utf-8", errors="replace")
    except (OSError, urllib.error.URLError, ValueError) as exc:
        raise SmokeError(
            f"Port {port} is already open on 127.0.0.1, but HTTP GET {url} failed ({exc}). "
            "Free port 1420 or stop the unrelated service occupying it."
        ) from exc
    if status != 200 or ("<title>KnowStar</title>" not in body and 'id="root"' not in body):
        raise SmokeError(
            f"Port {port} is already occupied by a non-KnowStar service (status={status}). "
            "Stop the unrelated/stale server on 127.0.0.1:1420 before running desktop_smoke.py."
        )


def _poll_cdp_ws_url(port: int) -> Optional[str]:
    url = f"http://127.0.0.1:{port}/json/list"
    try:
        with _urlopen_no_proxy(url, timeout=1.5) as resp:
            targets = json.loads(resp.read().decode("utf-8"))
    except (OSError, urllib.error.URLError, json.JSONDecodeError):
        return None
    if not isinstance(targets, list):
        return None
    for tgt in targets:
        tgt_url = str(tgt.get("url") or "")
        if tgt.get("type") == "page" and tgt.get("webSocketDebuggerUrl") and tgt_url not in ("", "about:blank"):
            return str(tgt["webSocketDebuggerUrl"])
    return None


_CDP_PROBE_MJS = r"""
const wsUrl = process.argv[2];
if (!wsUrl) {
  console.error("Missing WebSocket URL");
  process.exit(2);
}

const ws = new WebSocket(wsUrl);
let seq = 1;
const pending = new Map();
const runtimeExceptions = [];
const consoleErrors = [];

function send(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = seq++;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(new Error(`CDP timeout on ${method}`));
    }, 35000);
    pending.set(id, { resolve, reject, timer });
    ws.send(JSON.stringify({ id, method, params }));
  });
}

ws.addEventListener("message", (event) => {
  const msg = JSON.parse(String(event.data));
  if (msg.id !== undefined) {
    const entry = pending.get(msg.id);
    if (!entry) return;
    pending.delete(msg.id);
    clearTimeout(entry.timer);
    if (msg.error) {
      entry.reject(new Error(`${msg.error.message || JSON.stringify(msg.error)}`));
    } else {
      entry.resolve(msg.result);
    }
    return;
  }
  if (msg.method === "Runtime.exceptionThrown") {
    const det = msg.params?.exceptionDetails;
    runtimeExceptions.push(det?.exception?.description || det?.text || JSON.stringify(det));
  } else if (msg.method === "Log.entryAdded" && msg.params?.entry?.level === "error") {
    consoleErrors.push(msg.params.entry.text || JSON.stringify(msg.params.entry));
  } else if (msg.method === "Runtime.consoleAPICalled" && msg.params?.type === "error") {
    const txt = (msg.params.args || []).map((a) => a.value ?? a.description ?? "").join(" ");
    consoleErrors.push(txt || "console.error");
  }
});

async function evaluate(expression, awaitPromise = true) {
  const deadline = Date.now() + 20000;
  while (true) {
    try {
      const res = await send("Runtime.evaluate", {
        expression,
        awaitPromise,
        returnByValue: true,
      });
      if (res.exceptionDetails) {
        throw new Error(res.exceptionDetails.exception?.description || res.exceptionDetails.text || "Evaluate failed");
      }
      return res.result?.value;
    } catch (err) {
      const msg = String(err?.message || err);
      if (
        Date.now() < deadline &&
        (msg.includes("Execution context was destroyed") || msg.includes("Cannot find context"))
      ) {
        await new Promise((r) => setTimeout(r, 200));
        continue;
      }
      throw err;
    }
  }
}

ws.addEventListener("open", async () => {
  try {
    await send("Runtime.enable");
    await send("Log.enable");

    const ready = await evaluate(`(async () => {
      const deadline = Date.now() + 20000;
      while (Date.now() < deadline) {
        const root = document.querySelector("#root");
        const hasTauri = Boolean(window.__TAURI_INTERNALS__ && typeof window.__TAURI_INTERNALS__.invoke === "function");
        if (root && root.children.length > 0 && (root.innerText || "").trim().length > 0 && hasTauri) {
          return { mounted: true, preview: (root.innerText || "").slice(0, 200) };
        }
        await new Promise((r) => setTimeout(r, 150));
      }
      const root = document.querySelector("#root");
      return {
        mounted: Boolean(root && root.children.length > 0),
        hasTauri: Boolean(window.__TAURI_INTERNALS__ && typeof window.__TAURI_INTERNALS__.invoke === "function"),
        preview: root ? (root.innerText || "").slice(0, 200) : null,
      };
    })()`);

    if (!ready?.mounted) {
      throw new Error(`#root failed to mount inside WebView2: ${JSON.stringify(ready)}`);
    }

    const appInfo = await evaluate(`window.__TAURI_INTERNALS__.invoke("app_info")`);
    const sidecarPing = await evaluate(`window.__TAURI_INTERNALS__.invoke("sidecar_ping")`);
    const exportCheckTools = await evaluate(`window.__TAURI_INTERNALS__.invoke("export_check_tools")`);
    const domSummary = await evaluate(`(() => {
      const root = document.querySelector("#root");
      const navLinks = Array.from(document.querySelectorAll("aside a, nav a, [role='navigation'] a"));
      const navHrefs = navLinks.map((a) => a.getAttribute("href") || "");
      const text = (root?.innerText || "").trim();
      return {
        title: document.title || "",
        navLinksCount: navLinks.length,
        hasResearchNavLink: navHrefs.some((h) => h.includes("/research")),
        hasMainContent: Boolean(document.querySelector("main") || text.length > 0),
        bodyTextLength: text.length,
      };
    })()`);

    console.log(JSON.stringify({
      rootMounted: true,
      rootTextPreview: ready.preview,
      domSummary,
      appInfo,
      sidecarPing,
      exportCheckTools,
      runtimeExceptions,
      consoleErrors,
    }));
    ws.close();
    process.exit(0);
  } catch (err) {
    console.error(err?.stack || String(err));
    try { ws.close(); } catch {}
    process.exit(1);
  }
});

ws.addEventListener("error", (err) => {
  console.error("CDP WebSocket error:", err?.message || String(err));
  process.exit(1);
});
"""


def _run_cdp_probe(ws_url: str, probe_script: Path, timeout: float) -> Dict[str, Any]:
    node_exe = shutil.which("node") or "node"
    proc = subprocess.run(
        [node_exe, str(probe_script), ws_url],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        check=False,
    )
    if proc.returncode != 0:
        raise SmokeError(
            f"WebView2 CDP probe failed (rc={proc.returncode}):\n{proc.stderr.strip()}\n{proc.stdout.strip()}"
        )
    try:
        return json.loads(proc.stdout.strip())
    except json.JSONDecodeError as exc:
        raise SmokeError(f"Invalid JSON from CDP probe: {proc.stdout!r}") from exc


def _close_main_window_ps(pid: int) -> tuple[bool, int]:
    """Attempt Process.CloseMainWindow() via PowerShell; returns (ok, main_hwnd)."""
    ps = (
        f"$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; "
        "if ($null -eq $p) { Write-Output 'EXITED:0'; exit 0 } "
        "$mh = [int64]$p.MainWindowHandle; "
        "$ok = $p.CloseMainWindow(); "
        "if ($ok) { Write-Output \"CLOSED:$mh\"; exit 0 } "
        "else { Write-Output \"FALSE:$mh\"; exit 2 }"
    )
    proc = subprocess.run(
        ["powershell", "-NoProfile", "-Command", ps],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    out = (proc.stdout or "").strip()
    err = (proc.stderr or "").strip()
    main_hwnd = 0
    if ":" in out:
        try:
            main_hwnd = int(out.rsplit(":", 1)[-1])
        except ValueError:
            main_hwnd = 0
    ok = proc.returncode == 0 and not err and (out.startswith("CLOSED:") or out.startswith("EXITED:"))
    return ok, main_hwnd


def _post_wm_close_ps(hwnd: int) -> bool:
    """Send WM_CLOSE (0x0010) via Win32 PostMessage and verify boolean result and PowerShell status."""
    if hwnd <= 0:
        return False
    ps = (
        "Add-Type -TypeDefinition '"
        "using System; using System.Runtime.InteropServices; "
        "public static class Win32Close { "
        "[DllImport(\"user32.dll\", SetLastError=true)] "
        "public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam); "
        "}'; "
        f"$ok = [Win32Close]::PostMessage([IntPtr]{hwnd}, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero); "
        "if ($ok) { Write-Output 'POSTED'; exit 0 } else { Write-Output 'POST_FALSE'; exit 2 }"
    )
    proc = subprocess.run(
        ["powershell", "-NoProfile", "-Command", ps],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    out = (proc.stdout or "").strip()
    err = (proc.stderr or "").strip()
    return proc.returncode == 0 and not err and out == "POSTED"


def _send_wm_close(pid: int, hwnd: int = 0, *, prefer_close_main: bool = False) -> bool:
    target_hwnd = int(hwnd or 0)
    if prefer_close_main:
        ok, main_hwnd = _close_main_window_ps(pid)
        if ok:
            return True
        if target_hwnd <= 0:
            uia = _query_uia_window(pid)
            target_hwnd = int((uia or {}).get("hwnd") or 0) or main_hwnd
        elif main_hwnd > 0 and main_hwnd != target_hwnd:
            if _post_wm_close_ps(main_hwnd):
                return True
        return _post_wm_close_ps(target_hwnd)

    if target_hwnd <= 0:
        uia = _query_uia_window(pid)
        target_hwnd = int((uia or {}).get("hwnd") or 0)

    if target_hwnd > 0 and _post_wm_close_ps(target_hwnd):
        return True

    ok, main_hwnd = _close_main_window_ps(pid)
    if ok:
        return True
    if main_hwnd > 0 and main_hwnd != target_hwnd:
        return _post_wm_close_ps(main_hwnd)
    return False


def _taskkill_pid(pid: int) -> None:
    subprocess.run(["taskkill", "/PID", str(pid), "/T", "/F"], capture_output=True, check=False)


def run_desktop_smoke(
    *,
    release: bool = False,
    skip_build: bool = False,
    timeout: float = 90.0,
    work_dir: Optional[Path] = None,
) -> DesktopSmokeResult:
    created_tmp = work_dir is None
    tmp_dir = work_dir or _make_smoke_tmp_dir()
    proc: Optional[subprocess.Popen[str]] = None
    dist_server: Optional[http.server.ThreadingHTTPServer] = None
    stdout_tail: deque[str] = deque(maxlen=200)
    stderr_tail: deque[str] = deque(maxlen=200)
    stdout_thread: Optional[threading.Thread] = None
    stderr_thread: Optional[threading.Thread] = None
    uia_hwnd = 0

    def _pipe_diag() -> str:
        out = "\n".join(stdout_tail)[-800:]
        err = "\n".join(stderr_tail)[-800:]
        return f"\nstdout={out}\nstderr={err}"

    try:
        if not skip_build:
            _build_desktop_artifacts(release=release)

        exe = _desktop_exe_path(release=release)
        if not exe.is_file():
            raise SmokeError(
                f"Target desktop executable not found: {exe}. "
                "Re-run without --skip-build or build it first."
            )

        if not release:
            if _port_open("127.0.0.1", 1420):
                _verify_knowstar_frontend_http(1420)
            else:
                dist_dir = DIST_DIR
                if not (dist_dir / "index.html").is_file():
                    raise SmokeError(
                        f"Debug binary loads http://localhost:1420 and {dist_dir / 'index.html'} is missing. "
                        "Build frontend or run without --skip-build."
                    )
                dist_server = _start_dist_server(dist_dir, 1420)

        wv2_dir = tmp_dir / "webview2_profile"
        data_dir = tmp_dir / "knowstar_data"
        wv2_dir.mkdir(parents=True, exist_ok=True)
        data_dir.mkdir(parents=True, exist_ok=True)

        probe_script = tmp_dir / "cdp_probe.mjs"
        probe_script.write_text(_CDP_PROBE_MJS, encoding="utf-8")

        cdp_port = _find_free_port()
        env = os.environ.copy()
        env["WEBVIEW2_USER_DATA_FOLDER"] = str(wv2_dir)
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = f"--remote-debugging-port={cdp_port}"
        env["KNOWSTAR_MODELS_DIR"] = str(MODELS_DIR)
        env["KNOWSTAR_DATA_DIR"] = str(data_dir)
        preexisting_procs = _before_desktop_launch()
        run_start_ms = int(time.time() * 1000)
        proc = subprocess.Popen(
            [str(exe)],
            cwd=str(exe.parent),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        tracked_procs = _collect_descendant_pids(
            proc.pid,
            preexisting_procs=preexisting_procs,
            min_creation_ms=run_start_ms,
        )
        root_creation_ms = next(
            (ms for pid, ms in tracked_procs if pid == proc.pid and ms is not None),
            None,
        )
        effective_start_ms = root_creation_ms if root_creation_ms is not None else run_start_ms

        def _drain_stream(stream: Optional[Any], buf: deque[str]) -> None:
            if stream is None:
                return
            try:
                for line in stream:
                    buf.append(line.rstrip("\r\n"))
            except (OSError, ValueError):
                pass

        stdout_thread = threading.Thread(
            target=_drain_stream, args=(proc.stdout, stdout_tail), daemon=True
        )
        stderr_thread = threading.Thread(
            target=_drain_stream, args=(proc.stderr, stderr_tail), daemon=True
        )
        stdout_thread.start()
        stderr_thread.start()

        deadline = time.monotonic() + min(float(timeout), 60.0)
        uia_info: Optional[Dict[str, Any]] = None
        ws_url: Optional[str] = None

        while time.monotonic() < deadline:
            if proc.poll() is not None:
                stdout_thread.join(timeout=1.5)
                stderr_thread.join(timeout=1.5)
                raise SmokeError(
                    f"knowstar.exe exited prematurely with rc={proc.returncode}.{_pipe_diag()}"
                )
            if not uia_info:
                uia_info = _query_uia_window(proc.pid)
                if uia_info:
                    uia_hwnd = int(uia_info.get("hwnd") or 0)
            if not ws_url:
                ws_url = _poll_cdp_ws_url(cdp_port)
            if uia_info and ws_url:
                break
            time.sleep(0.35)

        if not uia_info:
            raise SmokeError(f"Main window did not mount in UIA within {timeout}s (pid={proc.pid}).{_pipe_diag()}")
        if not ws_url:
            raise SmokeError(f"WebView2 CDP endpoint http://127.0.0.1:{cdp_port}/json/list did not become ready.{_pipe_diag()}")
        uia_title = str(uia_info.get("title") or "KnowStar")

        cdp_res = _run_cdp_probe(ws_url, probe_script, timeout=max(25.0, float(timeout) / 2.0))
        tracked_procs |= _collect_descendant_pids(
            proc.pid,
            preexisting_procs=preexisting_procs,
            root_creation_ms=root_creation_ms,
            min_creation_ms=effective_start_ms,
        )
        if root_creation_ms is None:
            root_creation_ms = next(
                (ms for pid, ms in tracked_procs if pid == proc.pid and ms is not None),
                None,
            )
            if root_creation_ms is not None:
                effective_start_ms = root_creation_ms

        runtime_exceptions = list(cdp_res.get("runtimeExceptions") or [])
        console_errors = list(cdp_res.get("consoleErrors") or [])
        app_info = dict(cdp_res.get("appInfo") or {})
        sidecar_ping = dict(cdp_res.get("sidecarPing") or {})
        export_tools = dict(cdp_res.get("exportCheckTools") or {})

        if not cdp_res.get("rootMounted"):
            raise SmokeError(f"React #root did not mount: {cdp_res!r}")
        if runtime_exceptions:
            raise SmokeError(f"Uncaught WebView2 runtime exceptions: {runtime_exceptions}")
        if console_errors:
            raise SmokeError(f"WebView2 console errors detected: {console_errors}")
        if not app_info.get("version") or not app_info.get("dataDir"):
            raise SmokeError(f"Invalid app_info IPC response: {app_info!r}")
        if not sidecar_ping.get("version") or not sidecar_ping.get("python"):
            raise SmokeError(f"Invalid sidecar_ping IPC response: {sidecar_ping!r}")
        if "typstAvailable" not in export_tools or "pandocAvailable" not in export_tools:
            raise SmokeError(f"Invalid export_check_tools IPC response: {export_tools!r}")

        # Graceful WM_CLOSE teardown so Tauri RunEvent::Exit triggers sidecar.shutdown()
        _send_wm_close(proc.pid, hwnd=uia_hwnd)
        graceful_exit = True
        try:
            exit_code = proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            if proc.poll() is None:
                refreshed_uia = _query_uia_window(proc.pid)
                refreshed_hwnd = int((refreshed_uia or {}).get("hwnd") or uia_hwnd or 0)
                _send_wm_close(proc.pid, hwnd=refreshed_hwnd, prefer_close_main=True)
                if proc.poll() is None and refreshed_hwnd > 0:
                    _post_wm_close_ps(refreshed_hwnd)
            try:
                exit_code = proc.wait(timeout=10.0)
            except subprocess.TimeoutExpired:
                graceful_exit = False
                _taskkill_pid(proc.pid)
                exit_code = proc.wait(timeout=5.0)

        # Wait briefly for Windows process table to settle and verify 0 orphans spawned by this run
        orphan_deadline = time.monotonic() + 5.0
        orphans = _find_orphan_processes(
            tracked_procs,
            include_knowstar=True,
            preexisting_procs=preexisting_procs,
            run_start_ms=effective_start_ms,
        )
        while orphans and time.monotonic() < orphan_deadline:
            time.sleep(0.25)
            orphans = _find_orphan_processes(
                tracked_procs,
                include_knowstar=True,
                preexisting_procs=preexisting_procs,
                run_start_ms=effective_start_ms,
            )

        if not graceful_exit:
            raise SmokeError(
                f"knowstar.exe did not exit cleanly within 15s on WM_CLOSE (had to taskkill).{_pipe_diag()}"
            )
        if orphans:
            raise SmokeError(f"Orphan processes remain after desktop exit: {orphans}")

        stdout_thread.join(timeout=1.0)
        stderr_thread.join(timeout=1.0)
        proc = None
        data_dir_existed = bool(
            app_info and app_info.get("dataDir") and Path(str(app_info["dataDir"])).is_dir()
        )
        return DesktopSmokeResult(
            executable=str(exe),
            release=release,
            cdp_port=cdp_port,
            uia_window_title=uia_title,
            root_mounted=bool(cdp_res.get("rootMounted")),
            app_info=app_info,
            sidecar_ping=sidecar_ping,
            export_check_tools=export_tools,
            runtime_exceptions=runtime_exceptions,
            console_errors=console_errors,
            graceful_exit=graceful_exit,
            exit_code=exit_code,
            orphan_processes=orphans,
            data_dir_existed=data_dir_existed,
            root_text_preview=str(cdp_res.get("rootTextPreview") or ""),
            dom_summary=dict(cdp_res.get("domSummary") or {}),
        )
    finally:
        if proc is not None and proc.poll() is None:
            _send_wm_close(proc.pid, hwnd=uia_hwnd)
            try:
                proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                _taskkill_pid(proc.pid)
                try:
                    proc.wait(timeout=3.0)
                except subprocess.TimeoutExpired:
                    pass
        if stdout_thread is not None:
            stdout_thread.join(timeout=1.0)
        if stderr_thread is not None:
            stderr_thread.join(timeout=1.0)
        if proc is not None:
            for stream in (proc.stdout, proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
        if dist_server is not None:
            dist_server.shutdown()
            dist_server.server_close()
        if created_tmp:
            _cleanup_tmp_dir(tmp_dir)


def run_full_smoke(
    *,
    release: bool = False,
    skip_build: bool = False,
    check_r2_concurrency: bool = False,
    timeout: float = 90.0,
) -> FullSmokeReport:
    tmp_dir = _make_smoke_tmp_dir()
    errors: List[str] = []
    preflight: Dict[str, Any] = {}
    stage1: Optional[SidecarSmokeResult] = None
    stage2: Optional[DesktopSmokeResult] = None

    try:
        preflight = run_preflight()
        if release and not skip_build:
            _build_desktop_artifacts(release=True)
            skip_build = True
        stage1 = run_sidecar_smoke(
            release=release,
            check_r2_concurrency=check_r2_concurrency,
            timeout=float(timeout),
            work_dir=tmp_dir,
        )
        stage2 = run_desktop_smoke(
            release=release,
            skip_build=skip_build,
            timeout=float(timeout),
            work_dir=tmp_dir,
        )
    except Exception as exc:  # noqa: BLE001
        errors.append(str(exc))
    finally:
        _cleanup_tmp_dir(tmp_dir)

    return FullSmokeReport(
        passed=(len(errors) == 0 and stage1 is not None and stage2 is not None),
        preflight=preflight,
        stage1_sidecar=stage1,
        stage2_desktop=stage2,
        errors=errors,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="KnowStar Live Windows Tauri + Sidecar Desktop Smoke Harness")
    parser.add_argument("--release", action="store_true", help="Test release knowstar.exe and bundled ks-sidecar.exe")
    parser.add_argument("--skip-build", action="store_true", help="Do not run frontend/cargo build before launching")
    parser.add_argument(
        "--check-r2-concurrency",
        action="store_true",
        help="Verify sidecar ping responds <2s while parse is actively running",
    )
    parser.add_argument("--timeout", type=int, default=90, help="Overall timeout in seconds (default: 90)")
    parser.add_argument("--json", action="store_true", help="Emit JSON report to stdout")
    args = parser.parse_args()

    report = run_full_smoke(
        release=args.release,
        skip_build=args.skip_build,
        check_r2_concurrency=args.check_r2_concurrency,
        timeout=float(args.timeout),
    )

    if args.json:
        print(json.dumps(asdict(report), indent=2, ensure_ascii=False))
    else:
        status = "PASSED" if report.passed else "FAILED"
        print(f"KnowStar Desktop Smoke: {status}")
        if report.stage1_sidecar:
            print(
                f"  Stage 1 (Sidecar): ping={report.stage1_sidecar.ping.get('version')} "
                f"pages={report.stage1_sidecar.parse_pages} "
                f"conc_ping={report.stage1_sidecar.concurrent_ping_sec}s "
                f"orphans={len(report.stage1_sidecar.orphan_processes)}"
            )
        if report.stage2_desktop:
            print(
                f"  Stage 2 (Desktop): window={report.stage2_desktop.uia_window_title!r} "
                f"sidecar_ping={report.stage2_desktop.sidecar_ping.get('version')} "
                f"typst={report.stage2_desktop.export_check_tools.get('typstAvailable')} "
                f"graceful={report.stage2_desktop.graceful_exit} "
                f"orphans={len(report.stage2_desktop.orphan_processes)}"
            )
        for err in report.errors:
            print(f"  ERROR: {err}", file=sys.stderr)

    return 0 if report.passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
