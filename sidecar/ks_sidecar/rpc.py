from __future__ import annotations

from dataclasses import dataclass
import json
import logging
import platform
from typing import Any, Callable

from ks_sidecar import __version__
from ks_sidecar.paths import get_model_diagnostics

logger = logging.getLogger(__name__)

ProgressFn = Callable[[str, int, int], None]
NotifyFn = Callable[[dict[str, Any]], None]
RpcHandler = Callable[[dict[str, Any], ProgressFn | None], dict[str, Any]]


@dataclass(frozen=True)
class ParsedRequest:
    req_id: Any
    has_id: bool
    method: str
    params: dict[str, Any]


def is_inline_method(method: str) -> bool:
    return method == "ping"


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
    from ks_sidecar.embed import get_execution_provider  # noqa: PLC0415

    diag = get_model_diagnostics()
    return {
        "version": __version__,
        "python": platform.python_version(),
        "models_dir": diag["models_dir"],
        "bge_m3_ready": diag["bge_m3_ready"],
        "rapidocr_ready": diag["rapidocr_ready"],
        "reranker_ready": diag["reranker_ready"],
        "execution_provider": get_execution_provider(),
        "searched_model_paths": diag["searched_paths"],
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


def _handle_rerank(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.rerank import handle_rerank  # noqa: PLC0415

    return handle_rerank(params, emit_progress)


def _handle_export_anki(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.anki import handle_export_anki  # noqa: PLC0415

    return handle_export_anki(params, emit_progress)


def _handle_prepare_image(
    params: dict[str, Any],
    _emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.parsers import handle_prepare_image  # noqa: PLC0415

    return handle_prepare_image(params)


def handle_download_models(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.model_downloader import download_models_bundle  # noqa: PLC0415

    models_dir = params.get("models_dir")
    if models_dir is not None and not isinstance(models_dir, str):
        raise RpcException(
            -32602,
            "Invalid params: 'models_dir' must be a string or null",
            {"error_code": "invalid_input"},
        )

    only = params.get("only", "all")
    if not isinstance(only, str) or only not in ("all", "bge-m3", "rapidocr"):
        raise RpcException(
            -32602,
            "Invalid params: 'only' must be 'all', 'bge-m3', or 'rapidocr'",
            {"error_code": "invalid_input"},
        )

    force = params.get("force", False)
    if not isinstance(force, bool):
        raise RpcException(
            -32602,
            "Invalid params: 'force' must be a boolean",
            {"error_code": "invalid_input"},
        )

    try:
        return download_models_bundle(
            models_dir=models_dir,
            only=only,
            force=force,
            emit_progress=emit_progress,
        )
    except RpcException:
        raise
    except Exception as exc:  # noqa: BLE001
        raise RpcException(
            -32017,
            f"Model download failed: {exc}",
            {"error_code": "model_download_failed"},
        ) from exc


def _handle_release_memory(
    _params: dict[str, Any],
    _emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    from ks_sidecar.memory import release_idle_resources  # noqa: PLC0415

    res = release_idle_resources(force=True)
    return {"ok": True, **res}


METHODS: dict[str, RpcHandler] = {
    "ping": _handle_ping,
    "shutdown": _handle_shutdown,
    "release_memory": _handle_release_memory,
    "parse": _handle_parse,
    "ocr": _handle_ocr,
    "embed": _handle_embed,
    "rerank": _handle_rerank,
    "export_anki": _handle_export_anki,
    "prepare_image": _handle_prepare_image,
    "download_models": handle_download_models,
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


def parse_rpc_line(raw: str) -> tuple[ParsedRequest | None, dict[str, Any] | None]:
    stripped = raw.strip()
    if not stripped:
        return None, None

    try:
        req = json.loads(stripped)
    except json.JSONDecodeError as exc:
        return None, _error_response(None, -32700, f"Parse error: {exc}")

    if not isinstance(req, dict):
        return None, _error_response(None, -32600, "Invalid Request")

    req_id = req.get("id")
    has_id = "id" in req
    jsonrpc_ver = req.get("jsonrpc")
    if jsonrpc_ver is not None and jsonrpc_ver != "2.0":
        return None, _error_response(req_id, -32600, "Invalid Request: unsupported jsonrpc version")

    method = req.get("method")
    if not isinstance(method, str) or not method:
        return None, _error_response(req_id, -32600, "Invalid Request: missing method")

    params = req.get("params")
    if params is None:
        params = {}
    elif not isinstance(params, dict):
        return None, _error_response(req_id, -32600, "Invalid Request: params must be an object")

    handler = METHODS.get(method)
    if handler is None:
        if not has_id:
            return None, None
        return None, _error_response(req_id, -32601, f"Method not found: {method}")

    return ParsedRequest(req_id=req_id, has_id=has_id, method=method, params=params), None


def execute_parsed_request(
    req: ParsedRequest,
    notify: NotifyFn | None = None,
) -> tuple[dict[str, Any] | None, bool]:
    handler = METHODS[req.method]

    def emit_progress(stage: str, done: int, total: int) -> None:
        if notify is None or not req.has_id or req.req_id is None:
            return
        notify(
            {
                "jsonrpc": "2.0",
                "method": "progress",
                "params": {
                    "id": str(req.req_id),
                    "stage": stage,
                    "done": int(done),
                    "total": int(total),
                },
            }
        )

    should_exit = req.method == "shutdown"
    try:
        result = handler(req.params, emit_progress)
    except RpcException as exc:
        if not req.has_id:
            return None, should_exit
        return _error_response(req.req_id, exc.code, exc.message, exc.data), should_exit
    except Exception as exc:  # noqa: BLE001
        logger.exception("Unhandled error in RPC method %s", req.method)
        if not req.has_id:
            return None, should_exit
        return _error_response(req.req_id, -32603, f"Internal error: {exc}"), should_exit

    if not req.has_id:
        return None, should_exit

    return {
        "jsonrpc": "2.0",
        "id": req.req_id,
        "result": result,
    }, should_exit


def handle_line(
    raw: str,
    notify: NotifyFn | None = None,
) -> tuple[dict[str, Any] | None, bool]:
    parsed, error_resp = parse_rpc_line(raw)
    if parsed is None:
        return error_resp, False
    return execute_parsed_request(parsed, notify=notify)
