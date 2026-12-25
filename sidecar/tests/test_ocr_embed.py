from __future__ import annotations

import json
import math
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

from ks_sidecar.embed import embed_texts
from ks_sidecar.paths import has_bge_m3_weights
from ks_sidecar.rpc import RpcException


def _require_models_flag() -> bool:
    return os.environ.get("KNOWSTAR_REQUIRE_MODELS", "").strip().lower() in ("1", "true", "yes")


def _ensure_weights_or_skip(available: bool, name: str) -> None:
    if available:
        return
    if _require_models_flag():
        pytest.fail(
            f"KNOWSTAR_REQUIRE_MODELS=1 is set, but {name} weights are missing. "
            "Run `uv run python scripts/download_models.py --only bge-m3`."
        )
    pytest.skip(f"{name} weights not downloaded (set KNOWSTAR_REQUIRE_MODELS=1 to enforce)")


def _cosine(a: list[float], b: list[float]) -> float:
    return sum(x * y for x, y in zip(a, b, strict=True))


def _rpc_call(method: str, params: dict[str, Any]) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    proc = subprocess.Popen(
        [sys.executable, "-m", "ks_sidecar"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )
    progress: list[dict[str, Any]] = []
    try:
        assert proc.stdin is not None
        assert proc.stdout is not None
        proc.stdin.write(
            json.dumps({"jsonrpc": "2.0", "id": 99, "method": method, "params": params}) + "\n"
        )
        proc.stdin.flush()

        resp: dict[str, Any] | None = None
        while True:
            line = proc.stdout.readline()
            assert line, f"sidecar exited early; stderr={proc.stderr.read() if proc.stderr else ''}"
            msg = json.loads(line)
            if "id" not in msg and msg.get("method") == "progress":
                progress.append(msg)
                continue
            resp = msg
            break

        proc.stdin.write(json.dumps({"jsonrpc": "2.0", "id": 100, "method": "shutdown"}) + "\n")
        proc.stdin.flush()
        proc.stdout.readline()
        assert proc.wait(timeout=10) == 0
        assert resp is not None
        return resp, progress
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)


def test_real_bge_m3_int8_embeddings_and_bilingual_similarity() -> None:
    _ensure_weights_or_skip(has_bge_m3_weights(), "bge-m3 INT8")

    empty_res = embed_texts([])
    assert empty_res == {"embeddings": [], "dim": 1024}

    texts = [
        "machine learning gradient descent optimization",
        "机器学习中的梯度下降优化算法",
        "番茄炒蛋的家常做法与食谱",
        "hybrid retrieval full text search",
        "全文检索与混合搜索",
        "chocolate cake baking recipe",
    ]
    resp, progress = _rpc_call("embed", {"texts": texts, "batch_size": 2})
    assert "result" in resp, resp
    result = resp["result"]
    assert result["dim"] == 1024
    embeddings = result["embeddings"]
    assert len(embeddings) == len(texts)

    for vec in embeddings:
        assert len(vec) == 1024
        norm = math.sqrt(sum(v * v for v in vec))
        assert abs(norm - 1.0) < 1e-4

    sim_en_zh_ml = _cosine(embeddings[0], embeddings[1])
    sim_en_zh_food = _cosine(embeddings[0], embeddings[2])
    assert sim_en_zh_ml > sim_en_zh_food

    sim_en_zh_search = _cosine(embeddings[3], embeddings[4])
    sim_en_cake = _cosine(embeddings[3], embeddings[5])
    assert sim_en_zh_search > sim_en_cake

    assert len(progress) >= 3
    assert progress[-1]["params"]["stage"] == "embed"
    assert progress[-1]["params"]["done"] == len(texts)


def test_missing_weights_raise_structured_embed_error(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", str(tmp_path))

    with pytest.raises(RpcException) as embed_exc:
        embed_texts(["hello"])
    assert embed_exc.value.code == -32013
    assert embed_exc.value.data == {"error_code": "embed_failed"}
    assert "KNOWSTAR_MODELS_DIR" in embed_exc.value.message


def test_embed_emits_zero_progress_before_model_load(monkeypatch: pytest.MonkeyPatch) -> None:
    events: list[tuple[str, Any]] = []

    class FakeEncoding:
        ids = [1, 2, 3]
        attention_mask = [1, 1, 1]

    class FakeTokenizer:
        def encode_batch(self, batch: list[str]) -> list[FakeEncoding]:
            return [FakeEncoding() for _ in batch]

    class FakeSession:
        def run(self, _output_names: list[str], feed_dict: dict[str, Any]) -> list[Any]:
            import numpy as np  # noqa: PLC0415

            bsz = feed_dict["input_ids"].shape[0]
            vecs = np.ones((bsz, 1024), dtype=np.float32)
            return [vecs]

    def fake_get_model() -> tuple[Any, Any, list[str], list[str]]:
        events.append(("get_model", None))
        return FakeSession(), FakeTokenizer(), ["input_ids", "attention_mask"], ["dense_vecs"]

    monkeypatch.setattr("ks_sidecar.embed._get_model", fake_get_model)
    res = embed_texts(
        ["alpha", "beta"],
        batch_size=2,
        emit_progress=lambda stage, done, total: events.append(("progress", (stage, done, total))),
    )
    assert res["dim"] == 1024
    assert len(res["embeddings"]) == 2
    assert events[0] == ("progress", ("embed", 0, 2))
    assert events[1] == ("get_model", None)
    assert events[-1] == ("progress", ("embed", 2, 2))


@pytest.mark.parametrize("key", ["KNOWSTAR_MODELS_DIR", "KS_MODELS_DIR"])
def test_model_override_is_exclusive_and_tracks_downloads(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, key: str
) -> None:
    from ks_sidecar.paths import find_bge_m3_files, get_model_diagnostics  # noqa: PLC0415

    models = tmp_path / "custom models"
    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", " ")
    monkeypatch.setenv("KS_MODELS_DIR", str(tmp_path / "other"))
    monkeypatch.setenv(key, f" {models} ")
    diag = get_model_diagnostics()
    assert diag["models_dir"] == str(models.resolve())
    assert diag["searched_paths"] == [str(models.resolve())]
    assert diag["bge_m3_ready"] is False
    weights = models / "bge-m3"
    weights.mkdir(parents=True)
    onnx = weights / "model_int8.onnx"
    tokenizer = weights / "tokenizer.json"
    onnx.write_bytes(b"\x08\x09")
    assert find_bge_m3_files() is None
    tokenizer.write_text("{}", encoding="utf-8")
    assert find_bge_m3_files() == (onnx.resolve(), tokenizer.resolve())
    assert get_model_diagnostics()["bge_m3_ready"] is True


def test_frozen_models_search_paths_includes_appdata_and_diagnostics(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    from ks_sidecar.paths import get_model_diagnostics, get_models_search_paths  # noqa: PLC0415

    monkeypatch.delenv("KNOWSTAR_MODELS_DIR", raising=False)
    monkeypatch.delenv("KS_MODELS_DIR", raising=False)
    monkeypatch.setattr(sys, "frozen", True, raising=False)
    monkeypatch.setattr(sys, "executable", str(tmp_path / "dist" / "ks-sidecar.exe"))
    if sys.platform == "win32":
        monkeypatch.setenv("LOCALAPPDATA", str(tmp_path / "LocalAppData"))
        monkeypatch.setenv("APPDATA", str(tmp_path / "AppData"))

    paths = get_models_search_paths()
    assert paths[0] == (tmp_path / "dist" / "models").resolve()
    if sys.platform == "win32":
        assert (tmp_path / "LocalAppData" / "KnowStar" / "models") in paths
        assert (tmp_path / "AppData" / "dev.knowstar.app" / "models") in paths
    diag = get_model_diagnostics()
    assert isinstance(diag["searched_paths"], list)
    assert len(diag["searched_paths"]) >= 2
    assert diag["bge_m3_ready"] is False
    assert diag["rapidocr_ready"] is False
    assert diag["reranker_ready"] is False

    # An empty executable-adjacent directory must not hide bundled weights.
    paths[0].mkdir(parents=True)
    bundled = paths[1] / "bge-m3-int8"
    (bundled / "onnx").mkdir(parents=True)
    (bundled / "onnx" / "model.onnx").write_bytes(b"\x08\x09")
    (bundled / "tokenizer.json").write_text("{}", encoding="utf-8")
    diag = get_model_diagnostics()
    assert diag["bge_m3_ready"] is True
    assert diag["models_dir"] == str(paths[1])
