from __future__ import annotations

import gc
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time
from typing import Any
import weakref

import numpy as np
import pytest

from ks_sidecar.embed import (
    MAX_BATCH_TOKEN_BUDGET,
    MAX_EFFECTIVE_BATCH_SIZE,
    _embed_cache,
    clear_embed_cache,
    embed_texts,
    unload_embed_model,
)
from ks_sidecar.memory import (
    IdleMemoryReaper,
    release_idle_resources,
    reset_activity,
    seconds_until_next_idle_deadline,
    touch_activity,
)
from ks_sidecar.ocr import unload_ocr_engine
from ks_sidecar.parsers import (
    _PARSE_CACHE,
    _is_garbled_pdf_text,
    clear_parse_cache,
    clear_vision_cache,
    parse_document,
)
from ks_sidecar.rpc import METHODS, handle_line


def test_garbled_pdf_text_detection_and_clean_text_exclusion() -> None:
    # 1. Broken CMap / PUA / replacement char corruption -> garbled
    raw_pua = "\ue123\ue456\ufffd\ufffd\x01\x02\ue789\ue011\ue012\ue013\ue014\ue015abc"
    assert _is_garbled_pdf_text(raw_pua, "abc") is True

    # 2. Classic GBK-as-Latin1 PDF mojibake -> garbled
    mojibake = "ÐÅÏ¢ÂÛÃû³Æ ÄÚÈÝ¸ÅÊö ÏµÍ³¸´Ï°Ö¸ÄÏ ¡¢£¤¥¦§¨"
    assert _is_garbled_pdf_text(mojibake, mojibake) is True

    # 3. CID symbol-font remapping -> garbled
    cid_noise = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~!\"#$%&'()*+,-./"
    assert _is_garbled_pdf_text(cid_noise, cid_noise) is True

    # 4. Normal Chinese textbook prose -> NOT garbled
    clean_zh = "第二章 特征值与特征向量。若存在标量 λ 和非零向量 v 满足 Av = λv，则称 λ 为特征值。"
    assert _is_garbled_pdf_text(clean_zh, clean_zh) is False

    # 5. Normal English + French/German accented academic text -> NOT garbled
    clean_eu = (
        "Schrödinger's equation and Poincaré's theorem were analyzed by Müller and Lévy "
        "in café experiments on résumé classification."
    )
    assert _is_garbled_pdf_text(clean_eu, clean_eu) is False


def test_garbled_pdf_triggers_ocr_and_replaces_native_garbage(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    pdf_path = tmp_path / "broken_cmap.pdf"
    doc = pymupdf.open()
    page = doc.new_page(width=595, height=842)
    # Insert GBK-as-Latin1 mojibake text (>150 chars so length-based OCR would NEVER fire!)
    garbled_line = "ÐÅÏ¢ÂÛÃû³Æ ÄÚÈÝ¸ÅÊö ÏµÍ³¸´Ï°Ö¸ÄÏ " * 8
    page.insert_text((40, 80), garbled_line, fontsize=11)
    doc.save(str(pdf_path))
    doc.close()

    ocr_calls = 0

    def fake_ocr(_img: Any) -> dict[str, Any]:
        nonlocal ocr_calls
        ocr_calls += 1
        return {
            "text": "第一章 操作系统进程调度与死锁避免",
            "blocks": [
                {
                    "text": "第一章 操作系统进程调度与死锁避免",
                    "bbox": [40.0, 60.0, 420.0, 95.0],
                    "confidence": 0.98,
                }
            ],
        }

    monkeypatch.setattr("ks_sidecar.ocr.ocr_image", fake_ocr)

    tree = parse_document(pdf_path, ocr="auto")
    assert ocr_calls == 1
    assert "garbled_pdf_text_ocr_fallback" in tree["warnings"]

    all_block_texts = [
        blk.get("text", "")
        for sec in tree["sections"]
        for blk in sec.get("blocks", [])
    ]
    joined = "\n".join(all_block_texts)
    assert "操作系统进程调度与死锁避免" in joined
    assert "ÐÅÏ¢ÂÛ" not in joined


def test_utf16_bom_text_file_decodes_cleanly(tmp_path: Path) -> None:
    clear_parse_cache()
    txt_path = tmp_path / "notes_utf16.txt"
    txt_path.write_bytes("第一章 离散数学\n\n命题逻辑与谓词逻辑核心定理。".encode("utf-16"))

    tree = parse_document(txt_path)
    joined = "\n".join(
        blk.get("text", "") for sec in tree["sections"] for blk in sec.get("blocks", [])
    )
    assert "命题逻辑与谓词逻辑核心定理" in joined
    assert tree["lang"] == "zh"


def test_embed_token_budget_microbatching_and_compact_float32_cache(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    clear_embed_cache()
    observed_batch_sizes: list[int] = []
    observed_token_budgets: list[int] = []

    class FakeTokenizer:
        def encode_batch(self, batch: list[str]) -> list[Any]:
            max_len = min(512, max(len(t) for t in batch))
            observed_batch_sizes.append(len(batch))
            observed_token_budgets.append(len(batch) * max_len)
            return [
                type("Enc", (), {"ids": [2] * max_len, "attention_mask": [1] * max_len})()
                for _ in batch
            ]

    class FakeSession:
        def run(self, _output_names: list[str], feed_dict: dict[str, Any]) -> list[Any]:
            bsz = feed_dict["input_ids"].shape[0]
            vecs = np.ones((bsz, 1024), dtype=np.float32)
            return [vecs]

    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (FakeSession(), FakeTokenizer(), ["input_ids", "attention_mask"], ["dense_vecs"]),
    )

    # Caller requests batch_size=32 on 16 long 450-char chunks -> must split into <= 3-item micro-batches!
    texts = [f"chunk_{i:02d}_" + ("x" * 440) for i in range(16)]
    res = embed_texts(texts, batch_size=32)

    assert len(res["embeddings"]) == 16
    assert len(observed_batch_sizes) > 2
    assert all(b <= MAX_EFFECTIVE_BATCH_SIZE for b in observed_batch_sizes)
    assert all(tok <= MAX_BATCH_TOKEN_BUDGET for tok in observed_token_budgets)
    # Cache entries must be compact float32 numpy arrays (4 KB) rather than boxed Python lists (32 KB)
    assert len(_embed_cache) == 16
    assert all(
        isinstance(vec, np.ndarray) and vec.dtype == np.float32 for vec in _embed_cache.values()
    )


def test_idle_memory_release_and_force_eviction(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import ks_sidecar.embed as embed_mod  # noqa: PLC0415
    import ks_sidecar.ocr as ocr_mod  # noqa: PLC0415

    assert "release_memory" not in METHODS
    clear_parse_cache()
    clear_vision_cache()
    reset_activity()

    # Seed fake resident models & parse cache
    monkeypatch.setattr(embed_mod, "_cached_session", object())
    monkeypatch.setattr(embed_mod, "_cached_tokenizer", object())
    monkeypatch.setattr(ocr_mod, "_engine", object())

    md_file = tmp_path / "cached_note.md"
    md_file.write_text("# Memory Test\n\nContent", encoding="utf-8")
    parse_document(md_file)
    assert len(_PARSE_CACHE) == 1

    touch_activity("embed")
    touch_activity("ocr")

    # Freshly touched -> idle release with 60s timeout must NOT unload yet
    fresh_res = release_idle_resources(force=False, idle_secs=60.0)
    assert fresh_res["unloaded_embed"] is False
    assert fresh_res["unloaded_ocr"] is False
    assert embed_mod._cached_session is not None
    assert ocr_mod._engine is not None

    # Unused release_memory RPC method is no longer exposed
    unknown_resp, should_exit = handle_line(
        json.dumps({"jsonrpc": "2.0", "id": 77, "method": "release_memory"})
    )
    assert should_exit is False
    assert unknown_resp is not None
    assert unknown_resp["error"]["code"] == -32601

    # Forced idle release immediately unloads resident models & evicts caches
    forced_res = release_idle_resources(force=True)
    assert forced_res["unloaded_embed"] is True
    assert forced_res["unloaded_ocr"] is True
    assert forced_res["cleared_caches"] is True
    assert embed_mod._cached_session is None
    assert ocr_mod._engine is None
    assert len(_PARSE_CACHE) == 0

    # Re-calling unload when already empty is a safe no-op returning False
    assert unload_embed_model() is False
    assert unload_ocr_engine() is False


def test_unload_embed_model_releases_last_session_ref_and_keeps_epoch_monotonic(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import onnxruntime as ort  # noqa: PLC0415
    from tokenizers import Tokenizer  # noqa: PLC0415

    import ks_sidecar.embed as embed_mod  # noqa: PLC0415

    unload_embed_model()

    onnx_path = tmp_path / "model.onnx"
    tok_path = tmp_path / "tokenizer.json"
    onnx_path.write_bytes(b"fake-onnx")
    tok_path.write_text("{}", encoding="utf-8")

    class FakeTokenizer:
        def enable_truncation(self, max_length: int) -> None:
            self.max_length = max_length

        def token_to_id(self, _token: str) -> int:
            return 1

        def enable_padding(self, **_kwargs: Any) -> None:
            pass

    class FakeSession:
        def __init__(self, *_args: Any, **_kwargs: Any) -> None:
            pass

        def get_inputs(self) -> list[Any]:
            return [type("IO", (), {"name": "input_ids"})()]

        def get_outputs(self) -> list[Any]:
            return [type("IO", (), {"name": "dense_vecs"})()]

    monkeypatch.setattr(embed_mod, "find_bge_m3_files", lambda: (onnx_path, tok_path))
    monkeypatch.setattr(Tokenizer, "from_file", staticmethod(lambda _p: FakeTokenizer()))
    monkeypatch.setattr(ort, "InferenceSession", FakeSession)

    def _load_once() -> tuple[weakref.ref[Any], weakref.ref[Any], int]:
        sess, tok, _in_names, _out_names = embed_mod._get_model()
        epoch = embed_mod._resolve_session_epoch(sess)
        assert epoch == embed_mod.get_embed_model_epoch()
        return weakref.ref(sess), weakref.ref(tok), epoch

    sess1_ref, tok1_ref, epoch1 = _load_once()
    assert sess1_ref() is not None
    assert tok1_ref() is not None

    assert unload_embed_model() is True
    gc.collect()
    assert embed_mod._last_session_ref is None
    assert sess1_ref() is None
    assert tok1_ref() is None
    assert unload_embed_model() is False

    sess2_ref, _tok2_ref, epoch2 = _load_once()
    assert sess2_ref() is not None
    assert epoch2 > epoch1
    assert unload_embed_model() is True
    gc.collect()
    assert sess2_ref() is None


def test_unload_embed_model_releases_sessions_after_accelerated_ep_fallback(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    """Regression: CoreML/DML smoke-test failure logging must not retain traceback frame refs."""
    import onnxruntime as ort  # noqa: PLC0415
    from tokenizers import Tokenizer  # noqa: PLC0415

    import ks_sidecar.embed as embed_mod  # noqa: PLC0415

    unload_embed_model()

    onnx_path = tmp_path / "model.onnx"
    tok_path = tmp_path / "tokenizer.json"
    onnx_path.write_bytes(b"fake-onnx")
    tok_path.write_text("{}", encoding="utf-8")

    created_refs: list[weakref.ref[Any]] = []

    class FakeTokenizer:
        def enable_truncation(self, max_length: int) -> None:
            self.max_length = max_length

        def token_to_id(self, _token: str) -> int:
            return 1

        def enable_padding(self, **_kwargs: Any) -> None:
            pass

    class FakeSessionNoRun:
        def __init__(self, *_args: Any, **_kwargs: Any) -> None:
            created_refs.append(weakref.ref(self))

        def get_inputs(self) -> list[Any]:
            return [type("IO", (), {"name": "input_ids"})()]

        def get_outputs(self) -> list[Any]:
            return [type("IO", (), {"name": "dense_vecs"})()]

    monkeypatch.setenv("KNOWSTAR_ONNX_DEVICE", "auto")
    monkeypatch.setattr(embed_mod, "_available_providers_cache", None)
    monkeypatch.setattr(embed_mod.sys, "platform", "darwin")
    monkeypatch.setattr(embed_mod.platform, "machine", lambda: "arm64")
    monkeypatch.setattr(
        ort,
        "get_available_providers",
        lambda: ["CoreMLExecutionProvider", "CPUExecutionProvider"],
    )
    monkeypatch.setattr(embed_mod, "find_bge_m3_files", lambda: (onnx_path, tok_path))
    monkeypatch.setattr(Tokenizer, "from_file", staticmethod(lambda _p: FakeTokenizer()))
    monkeypatch.setattr(ort, "InferenceSession", FakeSessionNoRun)

    def _load() -> weakref.ref[Any]:
        sess, _tok, _ins, _outs = embed_mod._get_model()
        return weakref.ref(sess)

    cpu_ref = _load()
    assert len(created_refs) == 2
    assert embed_mod.get_execution_provider() == "CPUExecutionProvider"
    assert cpu_ref() is not None

    assert unload_embed_model() is True
    gc.collect()
    assert created_refs[0]() is None
    assert created_refs[1]() is None
    assert cpu_ref() is None


def test_unload_ocr_engine_releases_last_engine_ref_and_keeps_epoch_monotonic(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import rapidocr  # noqa: PLC0415

    import ks_sidecar.ocr as ocr_mod  # noqa: PLC0415

    unload_ocr_engine()

    det_path = tmp_path / "det.onnx"
    rec_path = tmp_path / "rec.onnx"
    det_path.write_bytes(b"fake-det")
    rec_path.write_bytes(b"fake-rec")

    class FakeRapidOCR:
        def __init__(self, params: dict[str, Any] | None = None) -> None:
            self.params = params

    monkeypatch.setattr(
        ocr_mod,
        "find_rapidocr_files",
        lambda: {"det": det_path, "rec": rec_path},
    )
    monkeypatch.setattr(rapidocr, "RapidOCR", FakeRapidOCR)

    def _load_once() -> tuple[weakref.ref[Any], int]:
        eng = ocr_mod._get_engine()
        epoch = ocr_mod._resolve_engine_epoch(eng)
        assert epoch == ocr_mod.get_ocr_engine_epoch()
        return weakref.ref(eng), epoch

    eng1_ref, epoch1 = _load_once()
    assert eng1_ref() is not None

    assert unload_ocr_engine() is True
    gc.collect()
    assert ocr_mod._last_engine_ref is None
    assert eng1_ref() is None
    assert unload_ocr_engine() is False

    eng2_ref, epoch2 = _load_once()
    assert eng2_ref() is not None
    assert epoch2 > epoch1
    assert unload_ocr_engine() is True
    gc.collect()
    assert eng2_ref() is None


def test_idle_memory_reaper_fires_near_exact_deadline(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import ks_sidecar.memory as mem_mod  # noqa: PLC0415

    reset_activity()
    assert seconds_until_next_idle_deadline(45.0) is None

    fired = threading.Event()
    fired_at: list[float] = []

    def fake_release(*, force: bool = False, idle_secs: float | None = None) -> dict[str, bool]:
        if mem_mod.get_last_activity("embed") is not None:
            rem = seconds_until_next_idle_deadline(idle_secs or 0.0)
            if rem is not None and rem <= 0.0:
                reset_activity("embed")
                fired_at.append(time.monotonic())
                fired.set()
        return {"unloaded_embed": True, "unloaded_ocr": False, "cleared_caches": False}

    monkeypatch.setattr(mem_mod, "release_idle_resources", fake_release)

    touch_activity("embed")
    start = time.monotonic()
    reaper = IdleMemoryReaper(idle_secs=0.35, is_busy=lambda: False)
    reaper.start()
    try:
        assert fired.wait(timeout=2.0), "reaper did not fire near deadline"
        elapsed = fired_at[0] - start
        # Must fire promptly after 0.35s without coarse multi-second overshoot
        assert 0.30 <= elapsed < 1.2, f"unexpected reaper firing latency: {elapsed:.3f}s"
    finally:
        reaper.stop()
        reset_activity()


def test_sidecar_sets_default_openblas_thread_cap_before_numpy() -> None:
    env = {k: v for k, v in os.environ.items() if k != "OPENBLAS_NUM_THREADS"}
    proc = subprocess.run(
        [
            sys.executable,
            "-c",
            "import os, ks_sidecar; print(os.environ.get('OPENBLAS_NUM_THREADS', ''))",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    assert proc.stdout.strip() == "1"
