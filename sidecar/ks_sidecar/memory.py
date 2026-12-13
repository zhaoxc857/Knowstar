from __future__ import annotations

import ctypes
import gc
import logging
import os
import sys
import threading
import time
from typing import Callable

logger = logging.getLogger(__name__)

DEFAULT_IDLE_UNLOAD_SECS = 45.0

_activity_lock = threading.Lock()
_last_activity: dict[str, float] = {}


def touch_activity(component: str) -> None:
    """Record monotonic timestamp of recent activity for a sidecar subsystem."""
    now = time.monotonic()
    with _activity_lock:
        _last_activity[component] = now


def get_last_activity(component: str) -> float | None:
    with _activity_lock:
        return _last_activity.get(component)


def reset_activity(component: str | None = None) -> None:
    with _activity_lock:
        if component is None:
            _last_activity.clear()
        else:
            _last_activity.pop(component, None)


def get_idle_unload_secs() -> float:
    raw = os.environ.get("KNOWSTAR_SIDECAR_IDLE_UNLOAD_SECS", "").strip()
    if not raw:
        return DEFAULT_IDLE_UNLOAD_SECS
    try:
        return float(raw)
    except ValueError:
        return DEFAULT_IDLE_UNLOAD_SECS


def seconds_until_next_idle_deadline(idle_secs: float) -> float | None:
    """Return seconds remaining until the earliest tracked component becomes idle."""
    if idle_secs <= 0:
        return None
    now = time.monotonic()
    with _activity_lock:
        if not _last_activity:
            return None
        earliest = min(_last_activity.values())
    return max(0.0, (earliest + idle_secs) - now)


def trim_process_memory() -> None:
    """Run Python GC and hint the OS allocator to release freed heap pages."""
    gc.collect()
    try:
        if sys.platform == "win32":
            # Best-effort CRT heap minimization followed by working set trim.
            for crt_name in ("ucrtbase", "msvcrt"):
                try:
                    crt = ctypes.CDLL(crt_name)
                    heapmin = getattr(crt, "_heapmin", None)
                    if heapmin is not None:
                        heapmin()
                        break
                except OSError:
                    continue
            try:
                kernel32 = ctypes.windll.kernel32  # type: ignore[attr-defined]
                get_current_process = kernel32.GetCurrentProcess
                get_current_process.restype = ctypes.c_void_p
                set_ws = kernel32.SetProcessWorkingSetSize
                set_ws.argtypes = [ctypes.c_void_p, ctypes.c_ssize_t, ctypes.c_ssize_t]
                set_ws.restype = ctypes.c_int
                handle = get_current_process()
                set_ws(handle, -1, -1)
            except Exception:  # noqa: BLE001
                pass
        elif sys.platform.startswith("linux"):
            try:
                libc = ctypes.CDLL("libc.so.6")
                malloc_trim = getattr(libc, "malloc_trim", None)
                if malloc_trim is not None:
                    malloc_trim.argtypes = [ctypes.c_size_t]
                    malloc_trim.restype = ctypes.c_int
                    malloc_trim(0)
            except OSError:
                pass
    except Exception:  # noqa: BLE001
        pass


def release_idle_resources(
    *,
    force: bool = False,
    idle_secs: float | None = None,
) -> dict[str, bool]:
    """Unload heavy ONNX sessions and large parse/vision caches when idle (or forced)."""
    from ks_sidecar.embed import unload_embed_model  # noqa: PLC0415
    from ks_sidecar.ocr import unload_ocr_engine  # noqa: PLC0415
    from ks_sidecar.parsers import clear_parse_cache, clear_vision_cache  # noqa: PLC0415
    from ks_sidecar.rerank import unload_rerank_model  # noqa: PLC0415

    timeout = DEFAULT_IDLE_UNLOAD_SECS if idle_secs is None else idle_secs
    now = time.monotonic()

    unloaded_embed = False
    unloaded_ocr = False
    unloaded_rerank = False
    cleared_caches = False

    def _is_stale(component: str) -> bool:
        if force:
            return True
        if timeout <= 0:
            return False
        last = get_last_activity(component)
        return last is not None and (now - last) >= timeout

    if _is_stale("embed"):
        unloaded_embed = unload_embed_model()
        reset_activity("embed")

    if _is_stale("ocr"):
        unloaded_ocr = unload_ocr_engine()
        reset_activity("ocr")

    if _is_stale("rerank"):
        unloaded_rerank = unload_rerank_model()
        reset_activity("rerank")

    if _is_stale("caches"):
        clear_parse_cache()
        clear_vision_cache()
        reset_activity("caches")
        cleared_caches = True

    if force or unloaded_embed or unloaded_ocr or unloaded_rerank or cleared_caches:
        trim_process_memory()
        if unloaded_embed or unloaded_ocr or unloaded_rerank:
            logger.info(
                "Released sidecar memory (embed=%s, ocr=%s, rerank=%s, caches=%s, force=%s)",
                unloaded_embed,
                unloaded_ocr,
                unloaded_rerank,
                cleared_caches,
                force,
            )

    return {
        "unloaded_embed": unloaded_embed,
        "unloaded_ocr": unloaded_ocr,
        "unloaded_rerank": unloaded_rerank,
        "cleared_caches": cleared_caches,
    }


class IdleMemoryReaper:
    """Background daemon thread that periodically unloads idle ONNX models & caches."""

    def __init__(
        self,
        *,
        idle_secs: float | None = None,
        is_busy: Callable[[], bool] | None = None,
    ) -> None:
        self._idle_secs = get_idle_unload_secs() if idle_secs is None else idle_secs
        self._is_busy = is_busy
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        if self._idle_secs <= 0 or self._thread is not None:
            return
        self._thread = threading.Thread(
            target=self._run,
            name="ks-idle-reaper",
            daemon=True,
        )
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=1.0)
            self._thread = None

    def _run(self) -> None:
        idle_poll = max(0.5, min(5.0, self._idle_secs / 2.0))
        retry_poll = max(0.2, min(1.0, self._idle_secs / 4.0))
        while not self._stop.is_set():
            remaining = seconds_until_next_idle_deadline(self._idle_secs)
            if remaining is None:
                wait_secs = idle_poll
            elif remaining <= 0.0:
                wait_secs = retry_poll
            else:
                # Sleep to just past the earliest idle deadline so unloading triggers
                # promptly (~idle_secs + 50ms) rather than overshooting by up to 10s.
                wait_secs = min(idle_poll, remaining + 0.05)

            if self._stop.wait(wait_secs):
                break

            if self._is_busy is not None and self._is_busy():
                continue

            try:
                release_idle_resources(force=False, idle_secs=self._idle_secs)
            except Exception:  # noqa: BLE001
                logger.debug("Idle memory reaper sweep failed", exc_info=True)
