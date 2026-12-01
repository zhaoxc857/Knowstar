from __future__ import annotations

import json
import logging
import platform
from typing import Any, Callable

from ks_sidecar import __version__

logger = logging.getLogger(__name__)

RpcHandler = Callable[[dict[str, Any]], dict[str, Any]]


def _handle_ping(_params: dict[str, Any]) -> dict[str, Any]:
    return {
        "version": __version__,
        "python": platform.python_version(),
    }


def _handle_shutdown(_params: dict[str, Any]) -> dict[str, Any]:
    return {"ok": True}


METHODS: dict[str, RpcHandler] = {
    "ping": _handle_ping,
    "shutdown": _handle_shutdown,
}


def _error_response(req_id: Any, code: int, message: str) -> dict[str, Any]:
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {"code": code, "message": message},
    }


def handle_line(raw: str) -> tuple[dict[str, Any] | None, bool]:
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
        if "id" not in req:
            return None, False
        return _error_response(req_id, -32601, f"Method not found: {method}"), False

    should_exit = method == "shutdown"
    try:
        result = handler(params)
    except Exception as exc:
        logger.exception("Unhandled error in RPC method %s", method)
        if "id" not in req:
            return None, should_exit
        return _error_response(req_id, -32603, f"Internal error: {exc}"), should_exit

    if "id" not in req:
        return None, should_exit

    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "result": result,
    }, should_exit
