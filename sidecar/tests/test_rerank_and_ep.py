from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import numpy as np
import pytest

from ks_sidecar.embed import (
    create_onnx_session_with_fallback,
    resolve_onnx_providers,
)
from ks_sidecar.memory import release_idle_resources, reset_activity, touch_activity
from ks_sidecar.rerank import (
    lexical_fallback_scores,
    rerank_documents,
    unload_rerank_model,
)
from ks_sidecar.rpc import METHODS, handle_line


def test_resolve_onnx_providers_auto_and_explicit_modes() -> None:
    # Windows auto picks DirectML when available
    assert resolve_onnx_providers(
        ["DmlExecutionProvider", "CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="auto",
    ) == ["DmlExecutionProvider", "CPUExecutionProvider"]

    # Apple Silicon macOS auto picks CoreML when available
    assert resolve_onnx_providers(
        ["CoreMLExecutionProvider", "CPUExecutionProvider"],
        platform_name="darwin",
        machine="arm64",
        device_pref="auto",
    ) == ["CoreMLExecutionProvider", "CPUExecutionProvider"]

    # Intel macOS stays on CPU under auto
    assert resolve_onnx_providers(
        ["CoreMLExecutionProvider", "CPUExecutionProvider"],
        platform_name="darwin",
        machine="x86_64",
        device_pref="auto",
    ) == ["CPUExecutionProvider"]

    # Explicit CPU always overrides GPU availability
    assert resolve_onnx_providers(
        ["DmlExecutionProvider", "CUDAExecutionProvider", "CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="cpu",
    ) == ["CPUExecutionProvider"]

    # Explicit unavailable EP falls back safely to CPU
    assert resolve_onnx_providers(
        ["CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="dml",
    ) == ["CPUExecutionProvider"]

    # Explicit CUDA when available
    assert resolve_onnx_providers(
        ["CUDAExecutionProvider", "CPUExecutionProvider"],
        platform_name="linux",
        machine="x86_64",
        device_pref="cuda",
    ) == ["CUDAExecutionProvider", "CPUExecutionProvider"]


def test_create_onnx_session_falls_back_to_cpu_on_init_or_smoke_failure(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import onnxruntime as ort  # noqa: PLC0415

    model_path = tmp_path / "dummy.onnx"
    model_path.write_bytes(b"fake")
    attempts: list[list[str]] = []

    class FakeSessionFailDmlInit:
        def __init__(self, _path: str, sess_options: Any = None, providers: list[str] | None = None) -> None:
            provs = list(providers or [])
            attempts.append(provs)
            if provs and provs[0] == "DmlExecutionProvider":
                raise RuntimeError("DirectML adapter unavailable")
            self._provs = provs

        def get_providers(self) -> list[str]:
            return list(self._provs)

    monkeypatch.setattr(ort, "InferenceSession", FakeSessionFailDmlInit)
    sess, active_ep = create_onnx_session_with_fallback(
        model_path,
        ort.SessionOptions(),
        available_providers=["DmlExecutionProvider", "CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="auto",
    )
    assert active_ep == "CPUExecutionProvider"
    assert sess.get_providers() == ["CPUExecutionProvider"]
    assert attempts == [
        ["DmlExecutionProvider", "CPUExecutionProvider"],
        ["CPUExecutionProvider"],
    ]

    # Now test smoke-test failure fallback (init succeeds, smoke test raises)
    attempts.clear()

    class FakeSessionFailSmoke:
        def __init__(self, _path: str, sess_options: Any = None, providers: list[str] | None = None) -> None:
            provs = list(providers or [])
            attempts.append(provs)
            self._provs = provs

        def get_providers(self) -> list[str]:
            return list(self._provs)

    def failing_smoke(session: Any) -> None:
        if session.get_providers()[0] == "CoreMLExecutionProvider":
            raise RuntimeError("CoreML NaN activation")

    monkeypatch.setattr(ort, "InferenceSession", FakeSessionFailSmoke)
    sess2, active_ep2 = create_onnx_session_with_fallback(
        model_path,
        ort.SessionOptions(),
        smoke_test_fn=failing_smoke,
        available_providers=["CoreMLExecutionProvider", "CPUExecutionProvider"],
        platform_name="darwin",
        machine="arm64",
        device_pref="auto",
    )
    assert active_ep2 == "CPUExecutionProvider"
    assert sess2.get_providers() == ["CPUExecutionProvider"]
    assert attempts == [
        ["CoreMLExecutionProvider", "CPUExecutionProvider"],
        ["CPUExecutionProvider"],
    ]


def test_rerank_rpc_fallback_when_model_absent_and_ping_reports_ep(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", str(tmp_path))
    unload_rerank_model()
    assert "rerank" in METHODS

    # Ping reports execution_provider and reranker_ready
    ping_resp, _ = handle_line(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
    assert ping_resp is not None
    assert isinstance(ping_resp["result"]["execution_provider"], str)
    assert ping_resp["result"]["execution_provider"]
    assert ping_resp["result"]["reranker_ready"] is False

    # Rerank without model files returns deterministic lexical fallback with used_model=False
    docs = [
        "Cooking recipe for tomato soup.",
        "矩阵的特征值分解与特征向量定理说明",
        "Linear algebra eigenvalue decomposition theorem",
    ]
    rr_resp, _ = handle_line(
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "rerank",
                "params": {"query": "特征值分解", "documents": docs},
            }
        )
    )
    assert rr_resp is not None
    result = rr_resp["result"]
    assert result["used_model"] is False
    scores = result["scores"]
    assert len(scores) == 3
    assert all(0.0 <= s <= 1.0 for s in scores)
    assert scores[1] > scores[0]
    assert scores[1] > scores[2]

    # Deterministic repeat
    assert lexical_fallback_scores("特征值分解", docs) == scores

    # Validation errors return -32602
    bad_resp, _ = handle_line(
        json.dumps(
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "rerank",
                "params": {"query": 123, "documents": docs},
            }
        )
    )
    assert bad_resp is not None
    assert bad_resp["error"]["code"] == -32602
    assert bad_resp["error"]["data"]["error_code"] == "invalid_input"


def test_rerank_uses_onnx_model_when_available_and_unloads_on_idle(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import onnxruntime as ort  # noqa: PLC0415
    from tokenizers import Tokenizer  # noqa: PLC0415

    import ks_sidecar.rerank as rerank_mod  # noqa: PLC0415

    unload_rerank_model()
    reset_activity()

    rerank_dir = tmp_path / "bge-reranker"
    rerank_dir.mkdir(parents=True)
    onnx_path = rerank_dir / "model_int8.onnx"
    tok_path = rerank_dir / "tokenizer.json"
    onnx_path.write_bytes(b"fake-reranker-onnx")
    tok_path.write_text('{"version":"1.0"}', encoding="utf-8")

    class FakeTokenizer:
        def enable_truncation(self, max_length: int) -> None:
            self.max_length = max_length

        def token_to_id(self, _tok: str) -> int:
            return 1

        def enable_padding(self, **_kwargs: Any) -> None:
            pass

        def encode_batch(self, pairs: list[tuple[str, str]]) -> list[Any]:
            return [
                type(
                    "Enc",
                    (),
                    {
                        "ids": [1, 2, 3 if "eigen" in doc else 4],
                        "attention_mask": [1, 1, 1],
                        "type_ids": [0, 0, 1],
                    },
                )()
                for _q, doc in pairs
            ]

    class FakeRerankSession:
        def __init__(self, *_args: Any, **_kwargs: Any) -> None:
            pass

        def get_providers(self) -> list[str]:
            return ["CPUExecutionProvider"]

        def get_inputs(self) -> list[Any]:
            return [
                type("IO", (), {"name": "input_ids"})(),
                type("IO", (), {"name": "attention_mask"})(),
            ]

        def get_outputs(self) -> list[Any]:
            return [type("IO", (), {"name": "logits"})()]

        def run(self, _out_names: list[str], feed: dict[str, Any]) -> list[Any]:
            ids = feed["input_ids"]
            logits = np.asarray(
                [[3.0] if int(row[-1]) == 3 else [-2.0] for row in ids],
                dtype=np.float32,
            )
            return [logits]

    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", str(tmp_path))
    monkeypatch.setattr(Tokenizer, "from_file", staticmethod(lambda _p: FakeTokenizer()))
    monkeypatch.setattr(ort, "InferenceSession", FakeRerankSession)

    res = rerank_documents("eigenvalues", ["unrelated cooking", "eigenvalue proof"])
    assert res["used_model"] is True
    assert len(res["scores"]) == 2
    assert res["scores"][1] > 0.9
    assert res["scores"][0] < 0.2
    assert rerank_mod._cached_session is not None

    # Force idle memory release unloads reranker cleanly
    touch_activity("rerank")
    released = release_idle_resources(force=True)
    assert released["unloaded_rerank"] is True
    assert rerank_mod._cached_session is None
    assert unload_rerank_model() is False
