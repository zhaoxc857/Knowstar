"""Opaque-box sidecar E2E tests for M1-04 (RapidOCR) and M1-07 (local bge-m3 INT8 embeddings)."""

from __future__ import annotations

import math
from pathlib import Path
from typing import Dict, List

import pytest

from sidecar_e2e.rpc_client import SidecarClient
from sidecar_e2e.test_sidecar_parse import _collect_text, _iter_blocks


def _cosine(a: List[float], b: List[float]) -> float:
    dot = sum(x * y for x, y in zip(a, b))
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    if na == 0.0 or nb == 0.0:
        return 0.0
    return dot / (na * nb)


# ---------------------------------------------------------------------------
# Tier 1 & Tier 2: M1-04 RapidOCR
# ---------------------------------------------------------------------------


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_1_ocr_english_image(sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]) -> None:
    """T1-M1-04-1: Sidecar ocr RPC recognizes English raster text with valid bbox and confidence."""
    resp = sidecar.call("ocr", {"images": [{"path": str(e2e_fixtures["ocr_english_png"]), "page": 1}]}, timeout=90.0)
    assert "result" in resp, resp
    results = resp["result"]["results"]
    assert len(results) == 1
    item = results[0]
    assert item["page"] == 1
    assert "KNOWSTAR" in item["text"].upper() or "EIGENVALUE" in item["text"].upper()
    assert len(item["blocks"]) >= 1
    blk = item["blocks"][0]
    assert len(blk["bbox"]) == 4 and all(isinstance(v, (int, float)) for v in blk["bbox"])
    assert 0.0 < blk["confidence"] <= 1.0


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_2_ocr_chinese_image(sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]) -> None:
    """T1-M1-04-2: Sidecar ocr RPC recognizes Chinese CJK text accurately with valid bbox."""
    resp = sidecar.call("ocr", {"images": [{"path": str(e2e_fixtures["ocr_chinese_png"]), "page": 1}]}, timeout=90.0)
    assert "result" in resp, resp
    item = resp["result"]["results"][0]
    text = item["text"]
    assert text.strip() != ""
    has_cjk = any("\u4e00" <= ch <= "\u9fff" for ch in text)
    if not has_cjk and ("FALLBACK" in text.upper() or "EIGENVALUE" in text.upper()):
        pytest.skip("CJK font unavailable in environment; fixture used ASCII fallback")
    assert has_cjk, f"Expected recognized Chinese CJK characters, got: {text!r}"
    assert len(item["blocks"]) >= 1


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_3_ocr_batch_preserves_page_indices(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-04-3: Batch ocr preserves page association across multiple images."""
    resp = sidecar.call(
        "ocr",
        {
            "images": [
                {"path": str(e2e_fixtures["ocr_english_png"]), "page": 2},
                {"path": str(e2e_fixtures["ocr_chinese_png"]), "page": 5},
            ]
        },
        timeout=90.0,
    )
    assert "result" in resp, resp
    assert [r["page"] for r in resp["result"]["results"]] == [2, 5]


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_4_parse_scanned_pdf_triggers_ocr_auto(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-04-4: Scanned image-only PDF with ocr='auto' triggers RapidOCR and sets source='ocr' + bbox."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["scanned_pdf"]), "kind": "pdf", "ocr": "auto"}, timeout=90.0)
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    ocr_blocks = [b for b in _iter_blocks(doctree) if b.get("source") == "ocr"]
    assert ocr_blocks, "Expected OCR blocks in scanned PDF"
    assert "EIGENVALUE" in _collect_text(doctree).upper() or "SCANNED" in _collect_text(doctree).upper()


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_5_parse_hybrid_pdf_preserves_native_and_ocrs_scan(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-M1-04-5: Hybrid PDF keeps page 1 native and runs OCR on scanned page 2."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["hybrid_pdf"]), "kind": "pdf", "ocr": "auto"}, timeout=90.0)
    assert "result" in resp, resp
    blocks = list(_iter_blocks(resp["result"]["doctree"]))
    assert any(b["page"] == 1 and b.get("source") == "native" for b in blocks)
    assert any(b["page"] == 2 and b.get("source") == "ocr" for b in blocks)


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_1_ocr_blank_image_returns_empty(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-04-1: Blank white image returns empty text and empty blocks without error."""
    resp = sidecar.call("ocr", {"images": [{"path": str(e2e_fixtures["ocr_blank_png"]), "page": 1}]})
    assert "result" in resp, resp
    item = resp["result"]["results"][0]
    assert item["text"].strip() == ""
    assert item["blocks"] == []


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_2_ocr_missing_image_path_returns_error(
    sidecar: SidecarClient, tmp_path: Path
) -> None:
    """T2-M1-04-2: Missing image path in ocr RPC returns structured error and keeps worker alive."""
    resp = sidecar.call("ocr", {"images": [{"path": str(tmp_path / "missing.png"), "page": 1}]})
    assert "error" in resp
    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_3_ocr_corrupt_png_returns_error(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-04-3: Corrupt PNG bytes in ocr RPC return structured error without crashing worker."""
    resp = sidecar.call("ocr", {"images": [{"path": str(e2e_fixtures["corrupt_png"]), "page": 1}]})
    assert "error" in resp
    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_4_parse_ocr_off_skips_ocr_on_scanned_pdf(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-04-4: ocr='off' skips RapidOCR on scanned PDF and produces 0 OCR blocks."""
    resp = sidecar.call("parse", {"path": str(e2e_fixtures["scanned_pdf"]), "kind": "pdf", "ocr": "off"})
    assert "result" in resp, resp
    assert not [b for b in _iter_blocks(resp["result"]["doctree"]) if b.get("source") == "ocr"]


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_5_parse_ocr_force_runs_ocr_on_digital_pdf(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T2-M1-04-5: ocr='force' executes OCR pass even on digital PDF pages."""
    res = sidecar.call_with_notifications(
        "parse", {"path": str(e2e_fixtures["digital_pdf"]), "kind": "pdf", "ocr": "force"}, timeout=120.0
    )
    assert "result" in res.response, res.response
    doctree = res.response["result"]["doctree"]
    assert doctree["page_count"] == 4
    blocks = list(_iter_blocks(doctree))
    ocr_blocks = [b for b in blocks if b.get("source") == "ocr"]
    assert ocr_blocks, "Expected OCR blocks when ocr='force'"
    assert {b["page"] for b in ocr_blocks} == {1, 2, 3, 4}
    assert any("BELLMAN" in (b.get("text") or "").upper() or "EIGEN" in (b.get("text") or "").upper() for b in ocr_blocks)
    assert any(b.get("source") == "native" for b in blocks)
    ocr_notes = [n for n in res.notifications if n.get("method") == "progress" and n["params"].get("stage") == "ocr"]
    assert len(ocr_notes) == 4


# ---------------------------------------------------------------------------
# Tier 1 & Tier 2: M1-07 Local bge-m3 INT8 Embeddings
# ---------------------------------------------------------------------------


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_07_1_embed_english_1024_dim(sidecar: SidecarClient) -> None:
    """T1-M1-07-1: Single English sentence returns 1 finite 1024-dim embedding."""
    resp = sidecar.call("embed", {"texts": ["Binary search trees support logarithmic lookup."]}, timeout=120.0)
    assert "result" in resp, resp
    assert resp["result"]["dim"] == 1024
    embs = resp["result"]["embeddings"]
    assert len(embs) == 1 and len(embs[0]) == 1024
    assert all(math.isfinite(x) for x in embs[0])
    assert any(abs(x) > 1e-6 for x in embs[0])


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_07_2_embed_chinese_1024_dim(sidecar: SidecarClient) -> None:
    """T1-M1-07-2: Single Chinese sentence returns 1 finite 1024-dim embedding."""
    resp = sidecar.call("embed", {"texts": ["二叉搜索树支持对数时间复杂度的查找操作。"]}, timeout=120.0)
    assert "result" in resp, resp
    assert resp["result"]["dim"] == 1024
    embs = resp["result"]["embeddings"]
    assert len(embs) == 1 and len(embs[0]) == 1024
    assert all(math.isfinite(x) for x in embs[0])


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_07_3_embed_batch_preserves_order_and_count(sidecar: SidecarClient) -> None:
    """T1-M1-07-3: Batch of 5 texts with batch_size=2 returns 5 ordered 1024-dim vectors."""
    texts = [f"Algorithm topic {i}: sorting and graph theory" for i in range(5)]
    resp = sidecar.call("embed", {"texts": texts, "batch_size": 2}, timeout=120.0)
    assert "result" in resp, resp
    embs = resp["result"]["embeddings"]
    assert len(embs) == 5 and all(len(v) == 1024 for v in embs)
    assert _cosine(embs[0], embs[1]) > 0.7


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_07_4_semantic_similarity_ranking(sidecar: SidecarClient) -> None:
    """T1-M1-07-4: Related technical concepts have higher cosine similarity than unrelated topic."""
    resp = sidecar.call(
        "embed",
        {
            "texts": [
                "binary search tree balanced traversal",
                "BST tree search and insertion algorithm",
                "French Renaissance lyrical poetry and sonnets",
            ]
        },
        timeout=120.0,
    )
    q, rel, unrel = resp["result"]["embeddings"]
    assert _cosine(q, rel) > _cosine(q, unrel)


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_07_5_cross_lingual_en_zh_alignment(sidecar: SidecarClient) -> None:
    """T1-M1-07-5: bge-m3 aligns EN query with ZH equivalent above unrelated ZH sentence."""
    resp = sidecar.call(
        "embed",
        {
            "texts": [
                "eigenvalue and eigenvector of a square matrix",
                "方阵的特征值和特征向量",
                "西红柿炒鸡蛋的家常做法",
            ]
        },
        timeout=120.0,
    )
    en_vec, zh_rel, zh_unrel = resp["result"]["embeddings"]
    assert _cosine(en_vec, zh_rel) > _cosine(en_vec, zh_unrel)


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_07_1_empty_list_returns_empty(sidecar: SidecarClient) -> None:
    """T2-M1-07-1: Empty list texts=[] returns {embeddings: [], dim: 1024}."""
    resp = sidecar.call("embed", {"texts": []})
    assert resp["result"] == {"embeddings": [], "dim": 1024}


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_07_2_whitespace_and_empty_string_finite(sidecar: SidecarClient) -> None:
    """T2-M1-07-2: Empty/whitespace strings return finite 1024-dim vectors with no NaN/Inf."""
    resp = sidecar.call("embed", {"texts": ["", "   \n\t  "]}, timeout=120.0)
    embs = resp["result"]["embeddings"]
    assert len(embs) == 2
    for vec in embs:
        assert len(vec) == 1024 and all(math.isfinite(x) for x in vec)


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_07_3_long_text_truncation(sidecar: SidecarClient) -> None:
    """T2-M1-07-3: >3000-word text exceeding max sequence length truncates cleanly."""
    long_text = " ".join(["eigenvalue decomposition gradient descent"] * 900)
    resp = sidecar.call("embed", {"texts": [long_text]}, timeout=120.0)
    embs = resp["result"]["embeddings"]
    assert len(embs) == 1 and len(embs[0]) == 1024 and all(math.isfinite(x) for x in embs[0])


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_07_4_batch_size_invariance(sidecar: SidecarClient) -> None:
    """T2-M1-07-4: Embeddings computed with batch_size=1 match batch_size=8 (cosine > 0.97 INT8 tolerance)."""
    texts = ["Deadlock prevention in operating systems", "Taylor series expansion"]
    r1 = sidecar.call("embed", {"texts": texts, "batch_size": 1}, timeout=120.0)["result"]["embeddings"]
    r8 = sidecar.call("embed", {"texts": texts, "batch_size": 8}, timeout=120.0)["result"]["embeddings"]
    for v1, v8 in zip(r1, r8):
        assert _cosine(v1, v8) > 0.97


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_07_5_special_chars_control_emoji_latex(sidecar: SidecarClient) -> None:
    """T2-M1-07-5: Special characters, LaTeX, control chars, emoji, and CJK punctuation embed cleanly."""
    special = "LaTeX $\\alpha + \\beta = \\sum_{i=1}^n x_i$ \t\x00 🚀 中文标点：《》"
    resp = sidecar.call("embed", {"texts": [special]}, timeout=120.0)
    embs = resp["result"]["embeddings"]
    assert len(embs) == 1 and len(embs[0]) == 1024 and all(math.isfinite(x) for x in embs[0])
