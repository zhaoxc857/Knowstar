from __future__ import annotations

from collections import OrderedDict
import hashlib
import logging
import os
import platform
import sys
import threading
from pathlib import Path
from typing import Any, Callable

import numpy as np

from ks_sidecar import ONNX_INFER_LOCK
from ks_sidecar.memory import touch_activity, trim_process_memory
from ks_sidecar.paths import find_bge_m3_files, format_searched_paths, get_bge_m3_dir
from ks_sidecar.rpc import ProgressFn, RpcException

logger = logging.getLogger(__name__)

EMBEDDING_DIM = 1024
# Chunks target ~500 tokens; capping at 512 cuts O(L^2) self-attention memory by 4x
# with negligible semantic loss for RAG retrieval.
MAX_TOKEN_LENGTH = 512
# Keep ONNX Runtime per-call peak activations bounded (<150 MB) even when callers pass batch_size=32.
MAX_EFFECTIVE_BATCH_SIZE = 8
MAX_BATCH_TOKEN_BUDGET = 1536
EMBED_CACHE_MAX_ENTRIES = 512

_model_lock = threading.Lock()
_cached_session: Any = None
_cached_tokenizer: Any = None
_cached_input_names: list[str] = []
_cached_output_names: list[str] = []
_cached_key: tuple[Path, Path] | None = None
_model_epoch: int = 0
_last_session_ref: Any = None
_active_execution_provider: str | None = None
_available_providers_cache: list[str] | None = None

_embed_cache_lock = threading.Lock()
_embed_cache: OrderedDict[tuple[int, str], np.ndarray] = OrderedDict()


def get_available_onnx_providers(*, use_cache: bool = True) -> list[str]:
    global _available_providers_cache
    if use_cache and _available_providers_cache is not None:
        return list(_available_providers_cache)
    try:
        import onnxruntime as ort  # noqa: PLC0415

        providers = list(ort.get_available_providers())
    except Exception:  # noqa: BLE001
        providers = ["CPUExecutionProvider"]
    if "CPUExecutionProvider" not in providers:
        providers.append("CPUExecutionProvider")
    _available_providers_cache = list(providers)
    return providers


def resolve_onnx_providers(
    available_providers: list[str] | None = None,
    *,
    platform_name: str | None = None,
    machine: str | None = None,
    device_pref: str | None = None,
) -> list[str]:
    """Select preferred ONNX Runtime ExecutionProviders based on KNOWSTAR_ONNX_DEVICE and host platform."""
    avail = (
        list(available_providers)
        if available_providers is not None
        else get_available_onnx_providers()
    )
    plat = (platform_name if platform_name is not None else sys.platform).lower()
    mach = (machine if machine is not None else platform.machine()).lower()
    raw_pref = (
        device_pref
        if device_pref is not None
        else os.environ.get("KNOWSTAR_ONNX_DEVICE", "auto")
    )
    pref = raw_pref.strip().lower() or "auto"

    def _with_cpu(primary: str) -> list[str]:
        if primary in avail and primary != "CPUExecutionProvider":
            return [primary, "CPUExecutionProvider"]
        return ["CPUExecutionProvider"]

    if pref in ("cpu", "cpuexecutionprovider"):
        return ["CPUExecutionProvider"]
    if pref in ("dml", "directml", "dmlexecutionprovider"):
        return _with_cpu("DmlExecutionProvider")
    if pref in ("coreml", "coremlexecutionprovider", "mps"):
        return _with_cpu("CoreMLExecutionProvider")
    if pref in ("cuda", "gpu", "cudaexecutionprovider"):
        if "CUDAExecutionProvider" in avail:
            return ["CUDAExecutionProvider", "CPUExecutionProvider"]
        if plat == "win32" and "DmlExecutionProvider" in avail:
            return ["DmlExecutionProvider", "CPUExecutionProvider"]
        if plat == "darwin" and mach in ("arm64", "aarch64") and "CoreMLExecutionProvider" in avail:
            return ["CoreMLExecutionProvider", "CPUExecutionProvider"]
        return ["CPUExecutionProvider"]

    if pref == "auto":
        if plat == "win32" and "DmlExecutionProvider" in avail:
            return ["DmlExecutionProvider", "CPUExecutionProvider"]
        if plat == "darwin" and mach in ("arm64", "aarch64") and "CoreMLExecutionProvider" in avail:
            return ["CoreMLExecutionProvider", "CPUExecutionProvider"]
        return ["CPUExecutionProvider"]

    # Explicit provider name match (case-insensitive)
    for provider in avail:
        if provider.lower() == pref:
            return _with_cpu(provider)
    return ["CPUExecutionProvider"]


def _session_primary_provider(session: Any, fallback: str) -> str:
    get_providers = getattr(session, "get_providers", None)
    if callable(get_providers):
        try:
            provs = list(get_providers())
            if provs:
                return str(provs[0])
        except Exception:  # noqa: BLE001
            pass
    return fallback


def create_onnx_session_with_fallback(
    onnx_path: Path | str,
    sess_opts: Any,
    *,
    smoke_test_fn: Callable[[Any], None] | None = None,
    available_providers: list[str] | None = None,
    platform_name: str | None = None,
    machine: str | None = None,
    device_pref: str | None = None,
) -> tuple[Any, str]:
    """Create an ONNX Runtime session using the best available EP with safe CPU fallback."""
    import onnxruntime as ort  # noqa: PLC0415

    preferred = resolve_onnx_providers(
        available_providers,
        platform_name=platform_name,
        machine=machine,
        device_pref=device_pref,
    )
    if preferred and preferred[0] != "CPUExecutionProvider":
        accel_session: Any = None
        fallback_reason: str | None = None
        try:
            accel_session = ort.InferenceSession(
                str(onnx_path),
                sess_options=sess_opts,
                providers=preferred,
            )
            if smoke_test_fn is not None:
                smoke_test_fn(accel_session)
            active_ep = _session_primary_provider(accel_session, preferred[0])
            return accel_session, active_ep
        except Exception as exc:  # noqa: BLE001
            # Capture only the formatted error string and drop the failed session before exiting
            # the except block so logging handlers (e.g. pytest caplog) never retain exc.__traceback__
            # frames referencing either the failed GPU session or the subsequent CPU fallback session.
            fallback_reason = str(exc)
            accel_session = None
        if fallback_reason is not None:
            logger.warning(
                "Accelerated ONNX provider %s failed initialization/smoke test (%s); falling back to CPUExecutionProvider",
                preferred[0],
                fallback_reason,
            )

    session = ort.InferenceSession(
        str(onnx_path),
        sess_options=sess_opts,
        providers=["CPUExecutionProvider"],
    )
    return session, _session_primary_provider(session, "CPUExecutionProvider")


def get_execution_provider() -> str:
    with _model_lock:
        if _active_execution_provider is not None:
            return _active_execution_provider
    return resolve_onnx_providers()[0]


def _embed_session_smoke_test(session: Any) -> None:
    in_names = [inp.name for inp in session.get_inputs()]
    out_names = [out.name for out in session.get_outputs()]
    input_ids = np.asarray([[1, 2]], dtype=np.int64)
    attention_mask = np.ones((1, 2), dtype=np.int64)
    feed_dict: dict[str, np.ndarray] = {}
    for name in in_names:
        if name == "input_ids":
            feed_dict[name] = input_ids
        elif name == "attention_mask":
            feed_dict[name] = attention_mask
        elif name == "token_type_ids":
            feed_dict[name] = np.zeros_like(input_ids, dtype=np.int64)
    outputs = session.run(out_names, feed_dict)
    if not outputs:
        raise RuntimeError("ONNX smoke test returned empty outputs")
    arr = np.asarray(outputs[0], dtype=np.float32)
    if not np.all(np.isfinite(arr)):
        raise RuntimeError("ONNX smoke test produced non-finite output")


def get_embed_model_epoch() -> int:
    with _model_lock:
        return _model_epoch


def clear_embed_cache() -> None:
    with _embed_cache_lock:
        _embed_cache.clear()


def unload_embed_model() -> bool:
    """Release the cached bge-m3 ONNX session & tokenizer to reclaim ~0.6-1.5 GB RAM."""
    global _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names, _cached_key, _last_session_ref
    with _model_lock:
        if _cached_session is None and _cached_tokenizer is None and _last_session_ref is None:
            return False
        with ONNX_INFER_LOCK:
            _cached_session = None
            _cached_tokenizer = None
            _cached_input_names = []
            _cached_output_names = []
            _cached_key = None
            _last_session_ref = None
        return True


def _resolve_session_epoch(session: Any) -> int:
    global _model_epoch, _last_session_ref
    with _model_lock:
        if session is not _last_session_ref:
            _model_epoch += 1
            _last_session_ref = session
        return _model_epoch


def _get_model() -> tuple[Any, Any, list[str], list[str]]:
    global _cached_session, _cached_tokenizer, _cached_input_names, _cached_output_names, _cached_key, _model_epoch, _last_session_ref, _active_execution_provider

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
                length=None,
            )

            sess_opts = ort.SessionOptions()
            sess_opts.log_severity_level = 3
            # Disable CPU memory arena & static memory pattern so ONNX Runtime releases
            # intermediate transformer activation buffers immediately after each inference
            # instead of retaining multi-GB arenas for the lifetime of ks-sidecar.
            sess_opts.enable_cpu_mem_arena = False
            sess_opts.enable_mem_pattern = False
            sess_opts.enable_mem_reuse = True
            # ORT_ENABLE_BASIC keeps core fusions without duplicating 570MB+ INT8 weights via pre-packing.
            sess_opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_BASIC
            cpu_count = os.cpu_count() or 4
            sess_opts.intra_op_num_threads = max(
                1, min(4, cpu_count // 2 if cpu_count >= 4 else cpu_count)
            )
            sess_opts.inter_op_num_threads = 1
            sess_opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
            try:
                sess_opts.add_session_config_entry("session.set_denormal_as_zero", "1")
            except Exception:  # noqa: BLE001
                pass

            session, active_ep = create_onnx_session_with_fallback(
                onnx_path,
                sess_opts,
                smoke_test_fn=_embed_session_smoke_test,
            )
            input_names = [inp.name for inp in session.get_inputs()]
            output_names = [out.name for out in session.get_outputs()]

            _cached_session = session
            _cached_tokenizer = tokenizer
            _cached_input_names = input_names
            _cached_output_names = output_names
            _cached_key = files
            _model_epoch += 1
            _last_session_ref = session
            _active_execution_provider = active_ep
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
    touch_activity("embed")
    session_key = _resolve_session_epoch(session)

    text_hashes = [
        hashlib.sha256(t.encode("utf-8", errors="surrogatepass")).hexdigest()
        for t in texts
    ]
    ordered_results: list[list[float] | None] = [None] * total
    missing_by_hash: dict[str, tuple[str, list[int]]] = {}
    cache_hits = 0

    with _embed_cache_lock:
        for idx, (text, text_hash) in enumerate(zip(texts, text_hashes, strict=True)):
            cache_key = (session_key, text_hash)
            cached = _embed_cache.get(cache_key)
            if cached is not None:
                _embed_cache.move_to_end(cache_key)
                ordered_results[idx] = cached.tolist()
                cache_hits += 1
            else:
                entry = missing_by_hash.get(text_hash)
                if entry is None:
                    missing_by_hash[text_hash] = (text, [idx])
                else:
                    entry[1].append(idx)

    if not missing_by_hash:
        if emit_progress is not None:
            emit_progress("embed", total, total)
        all_embeddings = [vec for vec in ordered_results if vec is not None]
        return {
            "embeddings": all_embeddings,
            "dim": EMBEDDING_DIM,
        }

    # Sort unique cache-missed texts by character length (with first-seen index tie-breaker)
    # before slicing ONNX mini-batches to minimize transformer padding waste, then restore
    # original text indices deterministically.
    missing_items = sorted(
        missing_by_hash.items(),
        key=lambda kv: (len(kv[1][0]), kv[1][1][0]),
    )
    unique_total = len(missing_items)
    bs = max(1, min(batch_size, MAX_EFFECTIVE_BATCH_SIZE))
    completed_count = cache_hits

    # Build memory-bounded micro-batches: cap both item count (<= bs) and padded token count
    # (max_est_tokens * count <= MAX_BATCH_TOKEN_BUDGET) so peak O(L^2) attention stays tiny.
    def _estimate_item_tokens(text: str) -> int:
        return min(MAX_TOKEN_LENGTH, max(1, len(text)))

    micro_batches: list[list[tuple[str, tuple[str, list[int]]]]] = []
    cur_batch: list[tuple[str, tuple[str, list[int]]]] = []
    for item in missing_items:
        est_len = _estimate_item_tokens(item[1][0])
        # Since missing_items is sorted ascending by len, est_len >= previous items' len.
        if cur_batch and (
            len(cur_batch) >= bs or est_len * (len(cur_batch) + 1) > MAX_BATCH_TOKEN_BUDGET
        ):
            micro_batches.append(cur_batch)
            cur_batch = [item]
        else:
            cur_batch.append(item)
    if cur_batch:
        micro_batches.append(cur_batch)

    for chunk in micro_batches:
        batch = [item[1][0] for item in chunk]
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
            with ONNX_INFER_LOCK:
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
        norms = np.maximum(norms, np.float32(1e-12))
        normalized = np.ascontiguousarray(vecs / norms, dtype=np.float32)

        with _embed_cache_lock:
            for row_idx, (text_hash, (_text, orig_indices)) in enumerate(chunk):
                vec_arr = normalized[row_idx].copy()
                vec_list = vec_arr.tolist()
                cache_key = (session_key, text_hash)
                _embed_cache[cache_key] = vec_arr
                _embed_cache.move_to_end(cache_key)
                while len(_embed_cache) > EMBED_CACHE_MAX_ENTRIES:
                    _embed_cache.popitem(last=False)
                for orig_idx in orig_indices:
                    ordered_results[orig_idx] = list(vec_list)
                    completed_count += 1

        del outputs, output_map, vecs, normalized, feed_dict, input_ids, attention_mask, encodings

        if emit_progress is not None:
            emit_progress("embed", min(completed_count, total), total)

    touch_activity("embed")
    if unique_total >= 8:
        trim_process_memory()

    all_embeddings = [vec for vec in ordered_results if vec is not None]
    if len(all_embeddings) != total:
        raise RpcException(
            -32013,
            f"Internal embedding index restoration mismatch: expected {total}, got {len(all_embeddings)}",
            {"error_code": "embed_failed"},
        )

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
        raise RpcException(
            -32602,
            "Invalid params: 'texts' must be a list of strings",
            {"error_code": "invalid_input"},
        )

    batch_size_raw = params.get("batch_size", 16)
    if (
        batch_size_raw is None
        or isinstance(batch_size_raw, bool)
        or not isinstance(batch_size_raw, int)
        or batch_size_raw < 1
    ):
        raise RpcException(
            -32602,
            "Invalid params: 'batch_size' must be a positive integer",
            {"error_code": "invalid_input"},
        )

    return embed_texts(texts, batch_size=batch_size_raw, emit_progress=emit_progress)
