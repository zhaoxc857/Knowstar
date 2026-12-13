from __future__ import annotations

from concurrent.futures import Future, ThreadPoolExecutor, wait
import json
import logging
import os
import sys
import threading
from typing import Any

# Ensure OpenBLAS thread cap is set prior to any numpy import even if invoked directly.
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")

from ks_sidecar.memory import IdleMemoryReaper
from ks_sidecar.rpc import (
    execute_parsed_request,
    handle_download_models as download_models,
    is_inline_method,
    parse_rpc_line,
)


def _prewarm_sidecar_modules() -> None:
    # Import numpy-backed modules on the main thread before entering the stdin
    # read loop to avoid Windows import/stdio deadlocks inside worker threads.
    import ks_sidecar.anki  # noqa: F401, PLC0415
    import ks_sidecar.embed  # noqa: F401, PLC0415
    import ks_sidecar.model_downloader  # noqa: F401, PLC0415
    import ks_sidecar.ocr  # noqa: F401, PLC0415
    import ks_sidecar.parsers  # noqa: F401, PLC0415
    import ks_sidecar.rerank  # noqa: F401, PLC0415


def main() -> int:
    if hasattr(sys.stdin, "reconfigure"):
        sys.stdin.reconfigure(encoding="utf-8")
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)

    # Reserve the real stdout exclusively for JSON-RPC 2.0 frames and redirect
    # global sys.stdout to sys.stderr so third-party library banners (such as
    # pymupdf4llm layout notices) never corrupt the JSON-RPC pipe.
    rpc_stdout = sys.stdout
    sys.stdout = sys.stderr

    logging.basicConfig(
        stream=sys.stderr,
        level=logging.INFO,
        format="[ks-sidecar] %(levelname)s %(message)s",
    )

    _prewarm_sidecar_modules()

    emit_lock = threading.Lock()
    futures_lock = threading.Lock()
    active_futures: set[Future[None]] = set()
    # Cap worker concurrency to 2 so heavy PDF/OCR jobs never multiply peak RAM 4x.
    executor = ThreadPoolExecutor(max_workers=2, thread_name_prefix="ks-rpc")
    explicit_shutdown = False

    def _has_active_jobs() -> bool:
        with futures_lock:
            return bool(active_futures)

    reaper = IdleMemoryReaper(is_busy=_has_active_jobs)
    reaper.start()

    def emit(payload: dict[str, Any]) -> None:
        line = json.dumps(payload, ensure_ascii=False) + "\n"
        with emit_lock:
            try:
                rpc_stdout.write(line)
                rpc_stdout.flush()
            except BrokenPipeError:
                pass

    def run_worker(req: Any) -> None:
        response, _ = execute_parsed_request(req, notify=emit)
        if response is not None:
            emit(response)

    try:
        while True:
            raw_line = sys.stdin.readline()
            if not raw_line:
                break
            parsed, error_resp = parse_rpc_line(raw_line)
            if parsed is None:
                if error_resp is not None:
                    emit(error_resp)
                continue

            if parsed.method == "shutdown":
                explicit_shutdown = True
                with futures_lock:
                    pending = set(active_futures)
                if pending:
                    wait(pending, timeout=1.5)
                response, _ = execute_parsed_request(parsed, notify=emit)
                if response is not None:
                    emit(response)
                break

            if is_inline_method(parsed.method):
                response, _ = execute_parsed_request(parsed, notify=emit)
                if response is not None:
                    emit(response)
                continue

            future = executor.submit(run_worker, parsed)
            with futures_lock:
                active_futures.add(future)

            def _cleanup(done_future: Future[None]) -> None:
                with futures_lock:
                    active_futures.discard(done_future)

            future.add_done_callback(_cleanup)
    finally:
        reaper.stop()
        with futures_lock:
            remaining = set(active_futures)
        if remaining:
            _, not_done = wait(remaining, timeout=1.5)
        else:
            not_done = set()

        if explicit_shutdown and not_done:
            executor.shutdown(wait=False, cancel_futures=True)
            try:
                rpc_stdout.flush()
                sys.stderr.flush()
            except Exception:  # noqa: BLE001
                pass
            os._exit(0)

        executor.shutdown(wait=True)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
