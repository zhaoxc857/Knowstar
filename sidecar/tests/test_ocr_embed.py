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
from ks_sidecar.ocr import ocr_image
from ks_sidecar.paths import has_bge_m3_weights, has_rapidocr_weights
from ks_sidecar.rpc import RpcException

FIXTURES_DIR = Path(__file__).resolve().parent / "fixtures"


def _require_models_flag() -> bool:
    return os.environ.get("KNOWSTAR_REQUIRE_MODELS", "").strip().lower() in ("1", "true", "yes")


def _ensure_weights_or_skip(available: bool, name: str) -> None:
    if available:
        return
    if _require_models_flag():
        pytest.fail(
            f"KNOWSTAR_REQUIRE_MODELS=1 is set, but {name} weights are missing. "
            "Run `uv run python scripts/download_models.py`."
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


def test_real_rapidocr_on_bilingual_image() -> None:
    _ensure_weights_or_skip(has_rapidocr_weights(), "RapidOCR")

    resp, progress = _rpc_call(
        "ocr",
        {"images": [{"path": str(FIXTURES_DIR / "ocr_sample.png"), "page": 1}]},
    )
    assert "result" in resp, resp
    results = resp["result"]["results"]
    assert len(results) == 1
    page_res = results[0]
    assert page_res["page"] == 1
    text = page_res["text"]
    assert "KnowStar" in text or "OCR" in text
    assert "机器学习" in text or "向量" in text
    assert len(page_res["blocks"]) >= 2
    for blk in page_res["blocks"]:
        assert len(blk["bbox"]) == 4
        assert blk["bbox"][2] > blk["bbox"][0]
        assert blk["bbox"][3] > blk["bbox"][1]
        assert 0.0 < blk["confidence"] <= 1.0

    assert len(progress) >= 2
    assert progress[-1]["params"]["stage"] == "ocr"
    assert progress[-1]["params"]["done"] == 1


def test_real_rapidocr_on_scanned_pdf_via_parse() -> None:
    _ensure_weights_or_skip(has_rapidocr_weights(), "RapidOCR")

    resp, progress = _rpc_call(
        "parse",
        {"path": str(FIXTURES_DIR / "scanned.pdf"), "ocr": "auto"},
    )
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    assert doctree["kind"] == "pdf"
    assert doctree["page_count"] == 2

    ocr_blocks = [
        blk
        for sec in doctree["sections"]
        for blk in sec["blocks"]
        if blk.get("source") == "ocr"
    ]
    assert len(ocr_blocks) >= 2
    combined = "\n".join(blk.get("text") or "" for blk in ocr_blocks)
    assert "Gradient" in combined or "Scanned" in combined
    assert "机器学习" in combined or "梯度下降" in combined
    assert any(blk.get("bbox") is not None and len(blk["bbox"]) == 4 for blk in ocr_blocks)
    assert any(evt["params"]["stage"] == "ocr" for evt in progress)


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


def test_missing_weights_raise_structured_errors(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    monkeypatch.setenv("KNOWSTAR_MODELS_DIR", str(tmp_path))

    with pytest.raises(RpcException) as embed_exc:
        embed_texts(["hello"])
    assert embed_exc.value.code == -32013
    assert embed_exc.value.data == {"error_code": "embed_failed"}

    with pytest.raises(RpcException) as ocr_exc:
        ocr_image(FIXTURES_DIR / "ocr_sample.png")
    assert ocr_exc.value.code == -32012
    assert ocr_exc.value.data == {"error_code": "ocr_failed"}
