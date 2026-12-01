from __future__ import annotations

import logging
import sys
import threading
from pathlib import Path
from typing import Any

from ks_sidecar.paths import find_rapidocr_files, get_rapidocr_dir
from ks_sidecar.rpc import ProgressFn, RpcException

_engine_lock = threading.Lock()
_engine: Any = None
_engine_key: tuple[str, ...] | None = None


def _ensure_rapidocr_stderr_logging() -> None:
    rapidocr_logger = logging.getLogger("RapidOCR")
    for handler in rapidocr_logger.handlers:
        if isinstance(handler, logging.StreamHandler):
            handler.setStream(sys.stderr)


def _get_engine() -> Any:
    global _engine, _engine_key

    model_files = find_rapidocr_files()
    if model_files is None:
        rapidocr_dir = get_rapidocr_dir()
        raise RpcException(
            -32012,
            f"RapidOCR models not found in {rapidocr_dir}. Run scripts/download_models.py.",
            {"error_code": "ocr_failed"},
        )

    key = tuple(f"{k}={v}" for k, v in sorted(model_files.items()))
    with _engine_lock:
        if _engine is not None and _engine_key == key:
            return _engine

        try:
            from rapidocr import RapidOCR  # noqa: PLC0415

            _ensure_rapidocr_stderr_logging()
            params: dict[str, Any] = {
                "Global.use_det": True,
                "Global.use_rec": True,
                "Global.use_cls": "cls" in model_files,
                "Global.log_level": "warning",
                "Det.model_path": str(model_files["det"]),
                "Rec.model_path": str(model_files["rec"]),
            }
            if "cls" in model_files:
                params["Cls.model_path"] = str(model_files["cls"])
            if "dict" in model_files:
                params["Rec.rec_keys_path"] = str(model_files["dict"])

            _engine = RapidOCR(params=params)
            _engine_key = key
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


def ocr_image(image_input: str | Path | bytes | Any) -> dict[str, Any]:
    engine = _get_engine()
    arg = str(image_input) if isinstance(image_input, Path) else image_input

    try:
        output = engine(arg)
    except Exception as exc:  # noqa: BLE001
        raise RpcException(
            -32012,
            f"RapidOCR inference failed: {exc}",
            {"error_code": "ocr_failed"},
        ) from exc

    blocks: list[dict[str, Any]] = []
    texts: list[str] = []

    if output is None:
        return {"text": "", "blocks": []}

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

    return {
        "text": "\n".join(texts),
        "blocks": blocks,
    }


def handle_ocr(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    images = params.get("images")
    if not isinstance(images, list):
        raise RpcException(-32602, "Invalid params: 'images' must be a list")

    validated: list[tuple[Path, int | None]] = []
    for idx, entry in enumerate(images):
        if not isinstance(entry, dict):
            raise RpcException(-32602, f"Invalid params: images[{idx}] must be an object")
        raw_path = entry.get("path")
        if not isinstance(raw_path, str) or not raw_path.strip():
            raise RpcException(-32602, f"Invalid params: images[{idx}].path must be a non-empty string")
        img_path = Path(raw_path).expanduser()
        if not img_path.is_file():
            raise RpcException(
                -32011,
                f"Image file not found: {img_path}",
                {"error_code": "file_not_found"},
            )
        page_val = entry.get("page")
        if page_val is not None and (isinstance(page_val, bool) or not isinstance(page_val, int)):
            raise RpcException(-32602, f"Invalid params: images[{idx}].page must be an integer")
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
