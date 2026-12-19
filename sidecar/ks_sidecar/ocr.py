from __future__ import annotations

from collections import OrderedDict
import hashlib
import logging
import os
import sys
import threading
from pathlib import Path
from typing import Any

import numpy as np

from ks_sidecar import ONNX_INFER_LOCK
from ks_sidecar.memory import touch_activity
from ks_sidecar.paths import find_rapidocr_files, format_searched_paths, get_rapidocr_dir
from ks_sidecar.rpc import ProgressFn, RpcException

OCR_CACHE_MAX_ENTRIES = 256

_engine_lock = threading.Lock()
_ocr_infer_lock = ONNX_INFER_LOCK
_engine: Any = None
_engine_key: tuple[str, ...] | None = None
_engine_epoch: int = 0
_last_engine_ref: Any = None

_ocr_cache_lock = threading.Lock()
_ocr_cache: OrderedDict[tuple[int, str], dict[str, Any]] = OrderedDict()


def get_ocr_engine_epoch() -> int:
    with _engine_lock:
        return _engine_epoch


def clear_ocr_cache() -> None:
    with _ocr_cache_lock:
        _ocr_cache.clear()


def unload_ocr_engine() -> bool:
    """Release cached RapidOCR ONNX sessions (det/cls/rec) to reclaim ~300-600 MB RAM."""
    global _engine, _engine_key, _last_engine_ref
    with _engine_lock:
        if _engine is None and _last_engine_ref is None:
            return False
        with _ocr_infer_lock:
            _engine = None
            _engine_key = None
            _last_engine_ref = None
        return True


def _resolve_engine_epoch(engine: Any) -> int:
    global _engine_epoch, _last_engine_ref
    with _engine_lock:
        if engine is not _last_engine_ref:
            _engine_epoch += 1
            _last_engine_ref = engine
        return _engine_epoch


def _copy_ocr_result(res: dict[str, Any]) -> dict[str, Any]:
    return {
        "text": res["text"],
        "blocks": [
            {
                "text": blk["text"],
                "bbox": list(blk["bbox"]),
                "confidence": blk["confidence"],
            }
            for blk in res["blocks"]
        ],
    }


def _ensure_rapidocr_stderr_logging() -> None:
    rapidocr_logger = logging.getLogger("RapidOCR")
    for handler in rapidocr_logger.handlers:
        if type(handler) is logging.StreamHandler:
            handler.setStream(sys.stderr)


def _get_engine() -> Any:
    global _engine, _engine_key, _engine_epoch, _last_engine_ref

    model_files = find_rapidocr_files()
    if model_files is None:
        rapidocr_dir = get_rapidocr_dir()
        searched = format_searched_paths("rapidocr")
        raise RpcException(
            -32012,
            f"RapidOCR models not found in {rapidocr_dir} (searched: {searched}; set KNOWSTAR_MODELS_DIR or run scripts/download_models.py).",
            {"error_code": "ocr_failed"},
        )

    key = tuple(f"{k}={v}" for k, v in sorted(model_files.items()))
    with _engine_lock:
        if _engine is not None and _engine_key == key:
            return _engine

        try:
            from rapidocr import RapidOCR  # noqa: PLC0415
            from ks_sidecar.embed import resolve_onnx_providers  # noqa: PLC0415

            _ensure_rapidocr_stderr_logging()
            cpu_count = os.cpu_count() or 4
            intra_threads = max(1, min(4, cpu_count // 2 if cpu_count >= 4 else cpu_count))
            preferred_eps = resolve_onnx_providers()
            use_dml = bool(preferred_eps and preferred_eps[0] == "DmlExecutionProvider")
            params: dict[str, Any] = {
                "Global.use_det": True,
                "Global.use_rec": True,
                "Global.use_cls": "cls" in model_files,
                "Global.log_level": "warning",
                "Global.model_root_dir": str(model_files["det"].parent),
                "EngineConfig.onnxruntime.intra_op_num_threads": intra_threads,
                "EngineConfig.onnxruntime.inter_op_num_threads": 1,
                "EngineConfig.onnxruntime.enable_cpu_mem_arena": False,
                "EngineConfig.onnxruntime.enable_mem_pattern": False,
                "Det.model_path": str(model_files["det"]),
                "Rec.model_path": str(model_files["rec"]),
            }
            if use_dml:
                params["EngineConfig.onnxruntime.use_dml"] = True
            if "cls" in model_files:
                params["Cls.model_path"] = str(model_files["cls"])
            if "dict" in model_files:
                params["Rec.rec_keys_path"] = str(model_files["dict"])

            try:
                _engine = RapidOCR(params=params)
            except Exception:  # noqa: BLE001
                # Fallback if installed RapidOCR version rejects DML or arena config keys.
                params.pop("EngineConfig.onnxruntime.use_dml", None)
                params.pop("EngineConfig.onnxruntime.enable_cpu_mem_arena", None)
                params.pop("EngineConfig.onnxruntime.enable_mem_pattern", None)
                _engine = RapidOCR(params=params)
            _engine_key = key
            _engine_epoch += 1
            _last_engine_ref = _engine
            _ensure_rapidocr_stderr_logging()
            return _engine
        except RpcException:
            raise
        except Exception as exc:  # noqa: BLE001
            raise RpcException(
                -32012,
                f"Failed to initialize RapidOCR engine: {exc}",
                {"error_code": "ocr_failed"},
            ) from exc


def _quad_to_bbox(box: Any) -> list[float]:
    xs: list[float] = []
    ys: list[float] = []
    for pt in box:
        xs.append(float(pt[0]))
        ys.append(float(pt[1]))
    if not xs or not ys:
        return [0.0, 0.0, 0.0, 0.0]
    return [min(xs), min(ys), max(xs), max(ys)]


def ocr_image(
    image_input: str | Path | bytes | np.ndarray | Any,
    *,
    color_format: str = "rgb",
) -> dict[str, Any]:
    engine = _get_engine()
    touch_activity("ocr")
    engine_key = _resolve_engine_epoch(engine)
    cache_digest: str | None = None

    if isinstance(image_input, (str, Path)):
        img_path = Path(image_input)
        try:
            raw_bytes = img_path.read_bytes()
            cache_digest = hashlib.sha256(raw_bytes).hexdigest()
            arg: Any = raw_bytes
        except OSError:
            arg = str(image_input)
    elif isinstance(image_input, (bytes, bytearray, memoryview)):
        raw_bytes = bytes(image_input)
        cache_digest = hashlib.sha256(raw_bytes).hexdigest()
        arg = raw_bytes
    elif isinstance(image_input, np.ndarray):
        if image_input.ndim == 3 and image_input.shape[2] == 3 and color_format == "rgb":
            arg = np.ascontiguousarray(image_input[:, :, ::-1])
        elif image_input.ndim == 3 and image_input.shape[2] == 4:
            if color_format == "rgb":
                arg = np.ascontiguousarray(image_input[:, :, 2::-1])
            else:
                arg = np.ascontiguousarray(image_input[:, :, :3])
        else:
            arg = np.ascontiguousarray(image_input)
        hasher = hashlib.sha256()
        hasher.update(f"{arg.shape}:{arg.dtype.str}:".encode("ascii"))
        hasher.update(memoryview(arg))
        cache_digest = hasher.hexdigest()
    else:
        arg = image_input

    if cache_digest is not None:
        cache_key = (engine_key, cache_digest)
        with _ocr_cache_lock:
            cached = _ocr_cache.get(cache_key)
            if cached is not None:
                _ocr_cache.move_to_end(cache_key)
                return _copy_ocr_result(cached)

    try:
        with _ocr_infer_lock:
            output = engine(arg)
    except Exception as exc:  # noqa: BLE001
        raise RpcException(
            -32012,
            f"RapidOCR inference failed: {exc}",
            {"error_code": "ocr_failed"},
        ) from exc
    finally:
        touch_activity("ocr")

    blocks: list[dict[str, Any]] = []
    texts: list[str] = []

    if output is None:
        result: dict[str, Any] = {"text": "", "blocks": []}
        if cache_digest is not None:
            cache_key = (engine_key, cache_digest)
            with _ocr_cache_lock:
                _ocr_cache[cache_key] = _copy_ocr_result(result)
                _ocr_cache.move_to_end(cache_key)
                while len(_ocr_cache) > OCR_CACHE_MAX_ENTRIES:
                    _ocr_cache.popitem(last=False)
        return result

    # RapidOCR v3 returns RapidOCROutput(boxes=..., txts=..., scores=...)
    if hasattr(output, "txts") and hasattr(output, "boxes"):
        raw_boxes = output.boxes
        raw_txts = output.txts
        raw_scores = getattr(output, "scores", None)
        if raw_txts is not None and raw_boxes is not None:
            for idx, txt in enumerate(raw_txts):
                text_str = str(txt).strip()
                if not text_str:
                    continue
                box = raw_boxes[idx] if idx < len(raw_boxes) else []
                conf = float(raw_scores[idx]) if raw_scores is not None and idx < len(raw_scores) else 0.0
                blocks.append(
                    {
                        "text": text_str,
                        "bbox": _quad_to_bbox(box),
                        "confidence": conf,
                    }
                )
                texts.append(text_str)
    elif isinstance(output, tuple) and len(output) >= 1:
        # Legacy tuple format: ([[box, text, conf], ...], elapse)
        items = output[0] or []
        for item in items:
            if not isinstance(item, (list, tuple)) or len(item) < 3:
                continue
            box, txt, conf = item[0], item[1], item[2]
            text_str = str(txt).strip()
            if not text_str:
                continue
            blocks.append(
                {
                    "text": text_str,
                    "bbox": _quad_to_bbox(box),
                    "confidence": float(conf),
                }
            )
            texts.append(text_str)

    result = {
        "text": "\n".join(texts),
        "blocks": blocks,
    }
    if cache_digest is not None:
        cache_key = (engine_key, cache_digest)
        with _ocr_cache_lock:
            _ocr_cache[cache_key] = _copy_ocr_result(result)
            _ocr_cache.move_to_end(cache_key)
            while len(_ocr_cache) > OCR_CACHE_MAX_ENTRIES:
                _ocr_cache.popitem(last=False)
    return result


def handle_ocr(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    images = params.get("images")
    if not isinstance(images, list):
        raise RpcException(
            -32602,
            "Invalid params: 'images' must be a list",
            {"error_code": "invalid_input"},
        )

    validated: list[tuple[Path, int | None]] = []
    for idx, entry in enumerate(images):
        if not isinstance(entry, dict):
            raise RpcException(
                -32602,
                f"Invalid params: images[{idx}] must be an object",
                {"error_code": "invalid_input"},
            )
        raw_path = entry.get("path")
        if not isinstance(raw_path, str) or not raw_path.strip():
            raise RpcException(
                -32602,
                f"Invalid params: images[{idx}].path must be a non-empty string",
                {"error_code": "invalid_input"},
            )
        img_path = Path(raw_path).expanduser()
        if not img_path.is_file():
            raise RpcException(
                -32011,
                f"Image file not found: {img_path}",
                {"error_code": "file_not_found"},
            )
        page_val = entry.get("page")
        if page_val is not None and (isinstance(page_val, bool) or not isinstance(page_val, int)):
            raise RpcException(
                -32602,
                f"Invalid params: images[{idx}].page must be an integer",
                {"error_code": "invalid_input"},
            )
        validated.append((img_path, page_val))

    total = len(validated)
    if emit_progress is not None:
        emit_progress("ocr", 0, total)

    results: list[dict[str, Any]] = []
    for idx, (img_path, page_val) in enumerate(validated, start=1):
        res = ocr_image(img_path)
        item: dict[str, Any] = {
            "text": res["text"],
            "blocks": res["blocks"],
        }
        if page_val is not None:
            item["page"] = page_val
        results.append(item)
        if emit_progress is not None:
            emit_progress("ocr", idx, total)

    return {"results": results}
