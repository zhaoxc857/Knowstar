from __future__ import annotations

import os
import threading
from pathlib import Path
from typing import Any

import numpy as np

from ks_sidecar.paths import find_bge_m3_files, format_searched_paths, get_bge_m3_dir
from ks_sidecar.rpc import ProgressFn, RpcException

EMBEDDING_DIM = 1024
MAX_TOKEN_LENGTH = 1024

_model_lock = threading.Lock()
_cached_session: Any = None
_cached_tokenizer: Any = None
_cached_input_names: list[str] = []
_cached_output_names: list[str] = []
_cached_key: tuple[Path, Path] | None = None


def _get_model() -> tuple[Any, Any, list[str], list[str]]:
    global _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names, _cached_key

    files = find_bge_m3_files()
    if files is None:
        model_dir = get_bge_m3_dir()
        searched = format_searched_paths("bge-m3")
        raise RpcException(
            -32013,
            f"bge-m3 INT8 weights not found in {model_dir} (searched: {searched}; set KNOWSTAR_MODELS_DIR or run scripts/download_models.py).",
            {"error_code": "embed_failed"},
        )

    with _model_lock:
        if _cached_session is not None and _cached_key == files:
            return _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names

        onnx_path, tokenizer_path = files
        try:
            import onnxruntime as ort  # noqa: PLC0415
            from tokenizers import Tokenizer  # noqa: PLC0415

            tokenizer = Tokenizer.from_file(str(tokenizer_path))
            tokenizer.enable_truncation(max_length=MAX_TOKEN_LENGTH)
            pad_id = tokenizer.token_to_id("<pad>")
            tokenizer.enable_padding(
                pad_id=1 if pad_id is None else int(pad_id),
                pad_token="<pad>",
            )

            sess_opts = ort.SessionOptions()
            sess_opts.log_severity_level = 3
            sess_opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
            cpu_count = os.cpu_count() or 4
            sess_opts.intra_op_num_threads = max(1, min(8, cpu_count // 2 if cpu_count >= 8 else cpu_count))
            sess_opts.inter_op_num_threads = 1
            sess_opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL

            session = ort.InferenceSession(
                str(onnx_path),
                sess_options=sess_opts,
                providers=["CPUExecutionProvider"],
            )
            input_names = [inp.name for inp in session.get_inputs()]
            output_names = [out.name for out in session.get_outputs()]

            _cached_session = session
            _cached_tokenizer = tokenizer
            _cached_input_names = input_names
            _cached_output_names = output_names
            _cached_key = files
            return session, tokenizer, input_names, output_names
        except RpcException:
            raise
        except Exception as exc:  # noqa: BLE001
            raise RpcException(
                -32013,
                f"Failed to load bge-m3 INT8 model: {exc}",
                {"error_code": "embed_failed"},
            ) from exc


def embed_texts(
    texts: list[str],
    batch_size: int = 16,
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    total = len(texts)
    if total == 0:
        return {"embeddings": [], "dim": EMBEDDING_DIM}

    if emit_progress is not None:
        emit_progress("embed", 0, total)

    session, tokenizer, input_names, output_names = _get_model()

    # Sort by text length to minimize transformer padding waste, then restore original order.
    order = sorted(range(total), key=lambda idx: len(texts[idx]))
    ordered_results: list[list[float] | None] = [None] * total
    bs = max(1, batch_size)

    for start in range(0, total, bs):
        batch_indices = order[start : start + bs]
        batch = [texts[idx] for idx in batch_indices]
        encodings = tokenizer.encode_batch(batch)
        input_ids = np.asarray([enc.ids for enc in encodings], dtype=np.int64)
        attention_mask = np.asarray([enc.attention_mask for enc in encodings], dtype=np.int64)

        feed_dict: dict[str, np.ndarray] = {}
        for name in input_names:
            if name == "input_ids":
                feed_dict[name] = input_ids
            elif name == "attention_mask":
                feed_dict[name] = attention_mask
            elif name == "token_type_ids":
                feed_dict[name] = np.zeros_like(input_ids, dtype=np.int64)

        try:
            outputs = session.run(output_names, feed_dict)
        except Exception as exc:  # noqa: BLE001
            raise RpcException(
                -32013,
                f"bge-m3 ONNX inference failed: {exc}",
                {"error_code": "embed_failed"},
            ) from exc

        output_map = dict(zip(output_names, outputs))
        if "dense_vecs" in output_map:
            vecs = np.asarray(output_map["dense_vecs"], dtype=np.float32)
        elif "sentence_embedding" in output_map:
            vecs = np.asarray(output_map["sentence_embedding"], dtype=np.float32)
        else:
            raw = np.asarray(outputs[0], dtype=np.float32)
            if raw.ndim == 3:
                # BAAI/bge-m3 1_Pooling/config.json: pooling_mode_cls_token = true
                vecs = raw[:, 0, :]
            elif raw.ndim == 2:
                vecs = raw
            else:
                raise RpcException(
                    -32013,
                    f"Unexpected bge-m3 output tensor shape: {raw.shape}",
                    {"error_code": "embed_failed"},
                )

        if vecs.ndim != 2 or vecs.shape[1] != EMBEDDING_DIM:
            raise RpcException(
                -32013,
                f"Expected {EMBEDDING_DIM}-dim embeddings, got shape {vecs.shape}",
                {"error_code": "embed_failed"},
            )

        norms = np.linalg.norm(vecs, axis=-1, keepdims=True)
        norms = np.maximum(norms, 1e-12)
        normalized = vecs / norms
        batch_vecs = normalized.astype(float).tolist()
        for orig_idx, vec in zip(batch_indices, batch_vecs):
            ordered_results[orig_idx] = vec

        if emit_progress is not None:
            emit_progress("embed", min(start + len(batch), total), total)

    all_embeddings = [vec for vec in ordered_results if vec is not None]

    return {
        "embeddings": all_embeddings,
        "dim": EMBEDDING_DIM,
    }


def handle_embed(
    params: dict[str, Any],
    emit_progress: ProgressFn | None = None,
) -> dict[str, Any]:
    texts = params.get("texts")
    if not isinstance(texts, list) or not all(isinstance(t, str) for t in texts):
        raise RpcException(-32602, "Invalid params: 'texts' must be a list of strings")

    batch_size_raw = params.get("batch_size", 16)
    if (
        batch_size_raw is None
        or isinstance(batch_size_raw, bool)
        or not isinstance(batch_size_raw, int)
        or batch_size_raw < 1
    ):
        raise RpcException(-32602, "Invalid params: 'batch_size' must be a positive integer")

    return embed_texts(texts, batch_size=batch_size_raw, emit_progress=emit_progress)
