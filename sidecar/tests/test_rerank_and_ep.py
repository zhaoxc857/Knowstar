from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from ks_sidecar.embed import (
    create_onnx_session_with_fallback,
    resolve_onnx_providers,
)
from ks_sidecar.rpc import METHODS, handle_line


def test_resolve_onnx_providers_auto_and_explicit_modes() -> None:
    assert resolve_onnx_providers(
        ["DmlExecutionProvider", "CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="auto",
    ) == ["DmlExecutionProvider", "CPUExecutionProvider"]

    assert resolve_onnx_providers(
        ["CoreMLExecutionProvider", "CPUExecutionProvider"],
        platform_name="darwin",
        machine="arm64",
        device_pref="auto",
    ) == ["CoreMLExecutionProvider", "CPUExecutionProvider"]

    assert resolve_onnx_providers(
        ["CoreMLExecutionProvider", "CPUExecutionProvider"],
        platform_name="darwin",
        machine="x86_64",
        device_pref="auto",
    ) == ["CPUExecutionProvider"]

    assert resolve_onnx_providers(
        ["DmlExecutionProvider", "CUDAExecutionProvider", "CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="cpu",
    ) == ["CPUExecutionProvider"]

    assert resolve_onnx_providers(
        ["CPUExecutionProvider"],
        platform_name="win32",
        machine="AMD64",
        device_pref="dml",
    ) == ["CPUExecutionProvider"]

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
            _ = sess_options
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

    attempts.clear()

    class FakeSessionFailSmoke:
        def __init__(self, _path: str, sess_options: Any = None, providers: list[str] | None = None) -> None:
            _ = sess_options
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


def test_ping_reports_execution_provider_and_backward_compat_readiness_flags(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", str(tmp_path))
    assert "rerank" not in METHODS

    ping_resp, _ = handle_line(json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
    assert ping_resp is not None
    res = ping_resp["result"]
    assert isinstance(res["execution_provider"], str) and res["execution_provider"]
    assert res["bge_m3_ready"] is False
    assert res["rapidocr_ready"] is False
    assert res["reranker_ready"] is False
