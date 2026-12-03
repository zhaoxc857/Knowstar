from __future__ import annotations

import json
import logging
import platform
from typing import Any, Callable

from ks_sidecar import __version__

logger = logging.getLogger(__name__)

ProgressFn = Callable[[str, int, int], None]
NotifyFn = Callable[[dict[str, Any]], None]
RpcHandler = Callable[[dict[str, Any], ProgressFn | None], dict[str, Any]]


class RpcException(Exception):
    def __init__(
        self,
        code: int,
        message: str,
        data: dict[str, Any] | None = None,
    ) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.data = data


def _handle_ping(
    _params: dict[str, Any],
    _emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    return {
        "version": __version__,
        "python": platform.python_version(),
    }


def _handle_shutdown(
    _params: dict[str, Any],
    _emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    return {"ok": True}


def _handle_parse(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.parsers import handle_parse  # noqa: PLC0415

    return handle_parse(params, emit_progress)


def _handle_ocr(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.ocr import handle_ocr  # noqa: PLC0415

    return handle_ocr(params, emit_progress)


def _handle_embed(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.embed import handle_embed  # noqa: PLC0415

    return handle_embed(params, emit_progress)


def _handle_export_anki(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.anki import handle_export_anki  # noqa: PLC0415

    return handle_export_anki(params, emit_progress)


METHODS: dict[str, RpcHandler] = {
    "ping": _handle_ping,
    "shutdown": _handle_shutdown,
    "parse": _handle_parse,
    "ocr": _handle_ocr,
    "embed": _handle_embed,
    "export_anki": _handle_export_anki,
}


def _error_response(
    req_id: Any,
    code: int,
    message: str,
    data: dict[str, Any] | None = None,
) -> dict[str, Any]:
    error_obj: dict[str, Any] = {"code": code, "message": message}
    if data is not None:
        error_obj["data"] = data
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": error_obj,
    }


def handle_line(
    raw: str,
    notify: NotifyFn | None = None,
) -> tuple[dict[str, Any] | None, bool]:
    stripped = raw.strip()
    if not stripped:
        return None, False

    try:
        req = json.loads(stripped)
    except json.JSONDecodeError as exc:
        return _error_response(None, -32700, f"Parse error: {exc}"), False

    if not isinstance(req, dict):
        return _error_response(None, -32600, "Invalid Request"), False

    req_id = req.get("id")
    has_id = "id" in req
    jsonrpc_ver = req.get("jsonrpc")
    if jsonrpc_ver is not None and jsonrpc_ver != "2.0":
        return _error_response(req_id, -32600, "Invalid Request: unsupported jsonrpc version"), False

    method = req.get("method")
    if not isinstance(method, str) or not method:
        return _error_response(req_id, -32600, "Invalid Request: missing method"), False

    params = req.get("params")
    if params is None:
        params = {}
    elif not isinstance(params, dict):
        return _error_response(req_id, -32600, "Invalid Request: params must be an object"), False

    handler = METHODS.get(method)
    if handler is None:
        if not has_id:
            return None, False
        return _error_response(req_id, -32601, f"Method not found: {method}"), False

    def emit_progress(stage: str, done: int, total: int) -> None:
        if notify is None or not has_id or req_id is None:
            return
        notify(
            {
                "jsonrpc": "2.0",
                "method": "progress",
                "params": {
                    "id": str(req_id),
                    "stage": stage,
                    "done": int(done),
                    "total": int(total),
                },
            }
        )

    should_exit = method == "shutdown"
    try:
        result = handler(params, emit_progress)
    except RpcException as exc:
        if not has_id:
            return None, should_exit
        return _error_response(req_id, exc.code, exc.message, exc.data), should_exit
    except Exception as exc:  # noqa: BLE001
        logger.exception("Unhandled error in RPC method %s", method)
        if not has_id:
            return None, should_exit
        return _error_response(req_id, -32603, f"Internal error: {exc}"), should_exit

    if not has_id:
        return None, should_exit

    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "result": result,
    }, should_exit
