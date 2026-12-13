from __future__ import annotations

import logging
import math
import os
import re
import threading
from pathlib import Path
from typing import Any

import numpy as np

from ks_sidecar import ONNX_INFER_LOCK
from ks_sidecar.embed import create_onnx_session_with_fallback
from ks_sidecar.memory import touch_activity, trim_process_memory
from ks_sidecar.paths import find_reranker_files
from ks_sidecar.rpc import ProgressFn, RpcException

logger = logging.getLogger(__name__)

MAX_RERANK_TOKEN_LENGTH = 512
MAX_RERANK_BATCH_SIZE = 16

_model_lock = threading.Lock()
_cached_session: Any = None
_cached_tokenizer: Any = None
_cached_input_names: list[str] = []
_cached_output_names: list[str] = []
_cached_key: tuple[Path, Path] | None = None
_active_reranker_ep: str | None = None

_ASCII_WORD_RE = re.compile(r"[a-z0-9]+")
_CJK_RUN_RE = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]+")


def unload_rerank_model() -> bool:
    """Release the cached cross-encoder reranker ONNX session & tokenizer."""
    global _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names, _cached_key, _active_reranker_ep
    with _model_lock:
        if _cached_session is None and _cached_tokenizer is None:
            return False
        with ONNX_INFER_LOCK:
            _cached_session = None
            _cached_tokenizer = None
            _cached_input_names = []
            _cached_output_names = []
            _cached_key = None
            _active_reranker_ep = None
        return True


def _extract_lexical_units(text: str) -> set[str]:
    lower = text.lower()
    units: set[str] = set(_ASCII_WORD_RE.findall(lower))
    for run in _CJK_RUN_RE.findall(lower):
        if len(run) == 1:
            units.add(run)
        else:
            for ch in run:
                units.add(ch)
            for idx in range(len(run) - 1):
                units.add(run[idx : idx + 2])
    return units


def _compact_lower(text: str) -> str:
    return "".join(ch for ch in text.lower() if ch.isalnum())


def lexical_fallback_scores(query: str, documents: list[str]) -> list[float]:
    """Deterministic lightweight lexical-overlap + exact-phrase scorer used when reranker weights are absent."""
    trimmed_q = query.strip()
    if not trimmed_q:
        return [0.0 for _ in documents]

    q_lower = trimmed_q.lower()
    q_compact = _compact_lower(trimmed_q)
    q_units = _extract_lexical_units(trimmed_q)

    scores: list[float] = []
    for doc in documents:
        if not doc or not doc.strip():
            scores.append(0.0)
            continue
        d_lower = doc.lower()
        d_compact = _compact_lower(doc)
        d_units = _extract_lexical_units(doc)

        overlap = len(q_units & d_units) if q_units else 0
        recall = (overlap / len(q_units)) if q_units else 0.0
        union_len = len(q_units | d_units)
        jaccard = (overlap / union_len) if union_len else 0.0

        exact_bonus = 0.0
        if q_lower in d_lower:
            exact_bonus = 0.30
        elif len(q_compact) >= 2 and q_compact in d_compact:
            exact_bonus = 0.22

        raw_score = 0.55 * recall + 0.15 * jaccard + exact_bonus
        scores.append(round(max(0.0, min(1.0, float(raw_score))), 6))
    return scores


def _reranker_smoke_test(session: Any) -> None:
    in_names = [inp.name for inp in session.get_inputs()]
    out_names = [out.name for out in session.get_outputs()]
    input_ids = np.asarray([[0, 1, 2, 2]], dtype=np.int64)
    attention_mask = np.ones((1, 4), dtype=np.int64)
    feed: dict[str, np.ndarray] = {}
    for name in in_names:
        if name == "input_ids":
            feed[name] = input_ids
        elif name == "attention_mask":
            feed[name] = attention_mask
        elif name == "token_type_ids":
            feed[name] = np.zeros_like(input_ids, dtype=np.int64)
    outputs = session.run(out_names, feed)
    if not outputs:
        raise RuntimeError("Reranker smoke test returned empty outputs")
    arr = np.asarray(outputs[0], dtype=np.float32)
    if not np.all(np.isfinite(arr)):
        raise RuntimeError("Reranker smoke test produced non-finite output")


def _get_reranker() -> tuple[Any, Any, list[str], list[str]] | None:
    global _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names, _cached_key, _active_reranker_ep

    files = find_reranker_files()
    if files is None:
        return None

    with _model_lock:
        if _cached_session is not None and _cached_key == files:
            return _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names

        onnx_path, tokenizer_path = files
        import onnxruntime as ort  # noqa: PLC0415
        from tokenizers import Tokenizer  # noqa: PLC0415

        tokenizer = Tokenizer.from_file(str(tokenizer_path))
        tokenizer.enable_truncation(max_length=MAX_RERANK_TOKEN_LENGTH)
        pad_id = tokenizer.token_to_id("<pad>")
        if pad_id is None:
            pad_id = tokenizer.token_to_id("[PAD]")
        tokenizer.enable_padding(
            pad_id=1 if pad_id is None else int(pad_id),
            pad_token="<pad>" if tokenizer.token_to_id("<pad>") is not None else "[PAD]",
            length=None,
        )

        sess_opts = ort.SessionOptions()
        sess_opts.log_severity_level = 3
        sess_opts.enable_cpu_mem_arena = False
        sess_opts.enable_mem_pattern = False
        sess_opts.enable_mem_reuse = True
        sess_opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_BASIC
        cpu_count = os.cpu_count() or 4
        sess_opts.intra_op_num_threads = max(
            1, min(4, cpu_count // 2 if cpu_count >= 4 else cpu_count)
        )
        sess_opts.inter_op_num_threads = 1
        sess_opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL

        session, active_ep = create_onnx_session_with_fallback(
            onnx_path,
            sess_opts,
            smoke_test_fn=_reranker_smoke_test,
        )
        input_names = [inp.name for inp in session.get_inputs()]
        output_names = [out.name for out in session.get_outputs()]

        _cached_session = session
        _cached_tokenizer = tokenizer
        _cached_input_names = input_names
        _cached_output_names = output_names
        _cached_key = files
        _active_reranker_ep = active_ep
        return session, tokenizer, input_names, output_names


def _sigmoid(x: float) -> float:
    clamped = max(-50.0, min(50.0, float(x)))
    return 1.0 / (1.0 + math.exp(-clamped))


def _logits_to_scores(raw_output: Any, expected_count: int) -> list[float]:
    arr = np.asarray(raw_output, dtype=np.float32)
    if arr.ndim == 2:
        if arr.shape[1] == 1:
            logits = arr[:, 0]
        elif arr.shape[1] >= 2:
            logits = arr[:, 1]
        else:
            raise ValueError(f"Unexpected reranker output shape: {arr.shape}")
    elif arr.ndim == 1:
        logits = arr
    else:
        raise ValueError(f"Unexpected reranker output shape: {arr.shape}")

    if len(logits) != expected_count:
        raise ValueError(f"Reranker output length {len(logits)} != batch size {expected_count}")
    return [round(_sigmoid(float(v)), 6) for v in logits]


def rerank_documents(
    query: str,
    documents: list[str],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    total = len(documents)
    if total == 0:
        return {"scores": [], "used_model": False}

    load_err: str | None = None
    try:
        loaded = _get_reranker()
    except Exception as exc:  # noqa: BLE001
        load_err = str(exc)
        loaded = None
    if load_err is not None:
        logger.warning(
            "Failed to load bge-reranker ONNX model (%s); falling back to lexical scorer",
            load_err,
        )

    if loaded is None:
        return {
            "scores": lexical_fallback_scores(query, documents),
            "used_model": False,
        }

    session, tokenizer, input_names, output_names = loaded
    touch_activity("rerank")

    scores: list[float] = []
    try:
        for start in range(0, total, MAX_RERANK_BATCH_SIZE):
            batch_docs = documents[start : start + MAX_RERANK_BATCH_SIZE]
            pairs = [(query, doc) for doc in batch_docs]
            encodings = tokenizer.encode_batch(pairs)
            input_ids = np.asarray([enc.ids for enc in encodings], dtype=np.int64)
            attention_mask = np.asarray([enc.attention_mask for enc in encodings], dtype=np.int64)

            feed_dict: dict[str, np.ndarray] = {}
            for name in input_names:
                if name == "input_ids":
                    feed_dict[name] = input_ids
                elif name == "attention_mask":
                    feed_dict[name] = attention_mask
                elif name == "token_type_ids":
                    type_ids = getattr(encodings[0], "type_ids", None)
                    if type_ids is not None:
                        feed_dict[name] = np.asarray([enc.type_ids for enc in encodings], dtype=np.int64)
                    else:
                        feed_dict[name] = np.zeros_like(input_ids, dtype=np.int64)

            with ONNX_INFER_LOCK:
                outputs = session.run(output_names, feed_dict)

            output_map = dict(zip(output_names, outputs))
            raw_logits = output_map.get("logits", outputs[0])
            scores.extend(_logits_to_scores(raw_logits, len(batch_docs)))

            del outputs, output_map, feed_dict, input_ids, attention_mask, encodings
            if emit_progress is not None:
                emit_progress("rerank", min(start + len(batch_docs), total), total)
    except Exception as exc:  # noqa: BLE001
        infer_err = str(exc)
        logger.warning(
            "bge-reranker ONNX inference failed (%s); falling back to lexical scorer",
            infer_err,
        )
        return {
            "scores": lexical_fallback_scores(query, documents),
            "used_model": False,
        }

    touch_activity("rerank")
    if total >= 16:
        trim_process_memory()
    return {
        "scores": scores,
        "used_model": True,
    }


def handle_rerank(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    query = params.get("query")
    if not isinstance(query, str):
        raise RpcException(
            -32602,
            "Invalid params: 'query' must be a string",
            {"error_code": "invalid_input"},
        )

    documents = params.get("documents")
    if not isinstance(documents, list) or not all(isinstance(d, str) for d in documents):
        raise RpcException(
            -32602,
            "Invalid params: 'documents' must be a list of strings",
            {"error_code": "invalid_input"},
        )

    return rerank_documents(query, documents, emit_progress=emit_progress)
