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
# Tier 1 & Tier 2: M1-04 Scanned PDF 150-DPI Staging (Host OS Native OCR Cutover)
# ---------------------------------------------------------------------------


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_1_ocr_rpc_removed_from_slimmed_sidecar(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """Direct `ocr` RPC is pruned from slimmed sidecar (handled natively by `knowstar_lib::ocr`) and returns -32601 cleanly."""
    resp = sidecar.call("ocr", {"images": [{"path": str(e2e_fixtures["ocr_english_png"]), "page": 1}]})
    assert "error" in resp
    assert resp["error"]["code"] == -32601
    assert "result" in sidecar.call("ping")


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_4_parse_scanned_pdf_stages_150dpi_pending_ocr_pages(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-M1-04-4: Scanned image-only PDF with ocr='auto' and ocr_staging_dir stages 150-DPI PNGs in pending_ocr_pages."""
    stage_dir = tmp_path / "ocr_stage_scanned"
    resp = sidecar.call(
        "parse",
        {
            "path": str(e2e_fixtures["scanned_pdf"]),
            "kind": "pdf",
            "ocr": "auto",
            "ocr_staging_dir": str(stage_dir),
        },
        timeout=90.0,
    )
    assert "result" in resp, resp
    pending = resp["result"]["pending_ocr_pages"]
    assert len(pending) >= 1, f"Expected staged pending_ocr_pages for scanned PDF, got: {resp['result']}"
    first = pending[0]
    assert first["page"] == 1
    staged_png = Path(first["image_path"])
    assert staged_png.is_file() and staged_png.stat().st_size > 100
    assert 0 < first["pix_width"] <= 1800 and 0 < first["pix_height"] <= 1800
    assert first["page_width_pt"] > 0 and first["page_height_pt"] > 0


@pytest.mark.m1_sidecar
@pytest.mark.tier1
def test_t1_m1_04_5_parse_hybrid_pdf_preserves_native_and_stages_scan(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-M1-04-5: Hybrid PDF keeps page 1 native and stages only scanned page 2 for host OS OCR."""
    stage_dir = tmp_path / "ocr_stage_hybrid"
    resp = sidecar.call(
        "parse",
        {
            "path": str(e2e_fixtures["hybrid_pdf"]),
            "kind": "pdf",
            "ocr": "auto",
            "ocr_staging_dir": str(stage_dir),
        },
        timeout=90.0,
    )
    assert "result" in resp, resp
    blocks = list(_iter_blocks(resp["result"]["doctree"]))
    assert any(b["page"] == 1 and b.get("source") == "native" for b in blocks)
    pending = resp["result"]["pending_ocr_pages"]
    assert [p["page"] for p in pending] == [2]
    assert Path(pending[0]["image_path"]).is_file()


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_4_parse_ocr_off_skips_staging_on_scanned_pdf(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T2-M1-04-4: ocr='off' skips raster staging on scanned PDF and produces 0 pending_ocr_pages."""
    stage_dir = tmp_path / "ocr_stage_off"
    resp = sidecar.call(
        "parse",
        {
            "path": str(e2e_fixtures["scanned_pdf"]),
            "kind": "pdf",
            "ocr": "off",
            "ocr_staging_dir": str(stage_dir),
        },
    )
    assert "result" in resp, resp
    assert resp["result"]["pending_ocr_pages"] == []


@pytest.mark.m1_sidecar
@pytest.mark.tier2
def test_t2_m1_04_5_parse_ocr_force_stages_all_digital_pdf_pages(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T2-M1-04-5: ocr='force' stages 150-DPI PNGs for every page even on digital PDFs."""
    stage_dir = tmp_path / "ocr_stage_force"
    res = sidecar.call_with_notifications(
        "parse",
        {
            "path": str(e2e_fixtures["digital_pdf"]),
            "kind": "pdf",
            "ocr": "force",
            "ocr_staging_dir": str(stage_dir),
        },
        timeout=120.0,
    )
    assert "result" in res.response, res.response
    doctree = res.response["result"]["doctree"]
    assert doctree["page_count"] == 4
    pending = res.response["result"]["pending_ocr_pages"]
    assert [p["page"] for p in pending] == [1, 2, 3, 4]
    assert all(Path(p["image_path"]).is_file() for p in pending)
    blocks = list(_iter_blocks(doctree))
    assert any(b.get("source") == "native" for b in blocks)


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
