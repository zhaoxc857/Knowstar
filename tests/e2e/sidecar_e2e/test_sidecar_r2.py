"""Opaque-box sidecar E2E tests for R2 concurrency, PDF dict parse, OCR threshold, and shutdown."""

from __future__ import annotations

import math
import threading
import time
from pathlib import Path
from typing import Any, Dict, List, Tuple

import pytest

from sidecar_e2e.rpc_client import RpcCallResult, SidecarClient
from sidecar_e2e.test_sidecar_parse import _assert_valid_doctree, _collect_text, _iter_blocks


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_r2_02_1_concurrent_ping_during_parse(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-R2-02-1: ping responds in <1.0s while a multi-page force-raster PDF parse is actively running."""
    warmup = sidecar.call("ping", timeout=30.0)
    assert "result" in warmup

    stage_dir = tmp_path / "r2_stage"
    parse_holder: List[RpcCallResult] = []
    parse_errors: List[BaseException] = []
    started = threading.Event()

    def _run_parse() -> None:
        started.set()
        try:
            res = sidecar.call_with_notifications(
                "parse",
                {
                    "path": str(e2e_fixtures["calculus_pdf"]),
                    "kind": "pdf",
                    "ocr": "force",
                    "ocr_staging_dir": str(stage_dir),
                },
                timeout=120.0,
            )
            parse_holder.append(res)
        except BaseException as exc:  # noqa: BLE001
            parse_errors.append(exc)

    t = threading.Thread(target=_run_parse, daemon=True)
    t.start()
    assert started.wait(timeout=5.0)
    time.sleep(0.03)

    t0 = time.monotonic()
    ping_resp = sidecar.call("ping", timeout=5.0)
    ping_elapsed = time.monotonic() - t0

    t.join(timeout=120.0)
    assert not parse_errors, f"Concurrent parse failed: {parse_errors[0]}"
    assert len(parse_holder) == 1

    assert "result" in ping_resp, ping_resp
    assert ping_resp["result"]["version"]
    assert ping_elapsed < 1.0, f"ping blocked behind parse ({ping_elapsed:.2f}s >= 1.0s)"

    doctree = parse_holder[0].response["result"]["doctree"]
    _assert_valid_doctree(doctree, "pdf")
    assert doctree["page_count"] == 5
    assert len(parse_holder[0].response["result"]["pending_ocr_pages"]) == 5
    assert sidecar.shutdown() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_r2_02_2_concurrent_ping_during_embed_batch(sidecar: SidecarClient) -> None:
    """T1-R2-02-2: ping responds in <1.0s while an embed batch is actively running on the worker pool."""
    warmup = sidecar.call("ping", timeout=30.0)
    assert "result" in warmup
    warmup_emb = sidecar.call("embed", {"texts": ["Warm up bge-m3 ONNX session."]}, timeout=90.0)
    assert "result" in warmup_emb

    embed_holder: List[Dict[str, Any]] = []
    embed_errors: List[BaseException] = []
    started = threading.Event()
    texts = [
        f"Spectral decomposition theorem statement {i} with orthogonal eigenvectors and Rayleigh quotient bounds."
        for i in range(32)
    ]

    def _run_embed() -> None:
        started.set()
        try:
            resp = sidecar.call("embed", {"texts": texts, "batch_size": 4}, timeout=120.0)
            embed_holder.append(resp)
        except BaseException as exc:  # noqa: BLE001
            embed_errors.append(exc)

    t = threading.Thread(target=_run_embed, daemon=True)
    t.start()
    assert started.wait(timeout=5.0)
    time.sleep(0.05)

    t0 = time.monotonic()
    ping_resp = sidecar.call("ping", timeout=5.0)
    ping_elapsed = time.monotonic() - t0

    t.join(timeout=120.0)
    assert not embed_errors, f"Concurrent embed failed: {embed_errors[0]}"
    assert len(embed_holder) == 1
    assert "result" in ping_resp, ping_resp
    assert ping_elapsed < 1.0, f"ping blocked behind embed ({ping_elapsed:.2f}s >= 1.0s)"
    assert len(embed_holder[0]["result"]["embeddings"]) == 32
    assert sidecar.shutdown() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_r2_02_3_embed_early_progress_before_ready(sidecar: SidecarClient) -> None:
    """T1-R2-02-3: embed emits (stage='embed', done=0, total=N) early before model load finishes."""
    # Ensure sidecar process is already spawned and ready before timing cold embed load
    assert "result" in sidecar.call("ping", timeout=30.0)

    events: List[Tuple[float, Dict[str, Any]]] = []
    t0 = time.monotonic()

    def _on_note(msg: Dict[str, Any]) -> None:
        if msg.get("method") == "progress":
            events.append((time.monotonic() - t0, msg["params"]))

    res = sidecar.call_with_notifications(
        "embed",
        {"texts": ["Eigenvalue spectral decomposition early progress check."]},
        timeout=120.0,
        on_notification=_on_note,
    )
    total_elapsed = time.monotonic() - t0
    assert "result" in res.response, res.response
    assert res.response["result"]["dim"] == 1024

    embed_notes = [(ts, p) for ts, p in events if p.get("stage") == "embed"]
    assert len(embed_notes) >= 2, f"Expected >=2 embed progress events, got {embed_notes}"
    t_zero, p_zero = embed_notes[0]
    t_done, p_done = embed_notes[-1]
    assert p_zero["done"] == 0 and p_zero["total"] == 1
    assert p_done["done"] == 1 and p_done["total"] == 1
    assert t_zero < 0.5, f"Initial embed done=0 arrived too late ({t_zero:.2f}s / total {total_elapsed:.2f}s)"
    assert (t_done - t_zero) > t_zero or t_zero < 0.25, (
        f"done=0 ({t_zero:.2f}s) should arrive before cold model load completes (done=1 at {t_done:.2f}s)"
    )
    assert sidecar.shutdown() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_r2_02_1_bounded_shutdown_clean_exit(sidecar: SidecarClient) -> None:
    """T2-R2-02-1: shutdown exits cleanly with code 0 within a bounded 5s deadline even after concurrent pings."""
    ping_results: List[Dict[str, Any]] = []
    lock = threading.Lock()

    def _ping_worker() -> None:
        resp = sidecar.call("ping", timeout=10.0)
        with lock:
            ping_results.append(resp)

    threads = [threading.Thread(target=_ping_worker) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join(timeout=15.0)
    assert len(ping_results) == 4
    assert all("result" in r for r in ping_results)

    t0 = time.monotonic()
    rc = sidecar.shutdown(timeout=5.0)
    elapsed = time.monotonic() - t0
    assert rc == 0
    assert elapsed < 5.0
    assert sidecar.proc.poll() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_r2_04_1_single_pass_pdf_dict_parse_parity(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path]
) -> None:
    """T1-R2-04-1: Single-pass PDF dict parse preserves multi-page text, outline titles, and native source."""
    resp = sidecar.call(
        "parse",
        {"path": str(e2e_fixtures["digital_pdf"]), "kind": "pdf", "ocr": "auto"},
        timeout=60.0,
    )
    assert "result" in resp, resp
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "pdf")
    assert doctree["page_count"] == 4
    full_text = _collect_text(doctree)
    for token in (
        "KS_PDF_PAGE1_BST",
        "KS_PDF_PAGE2_BELLMAN",
        "KS_PDF_PAGE3_DIJKSTRA",
        "KS_PDF_PAGE4_EIGEN",
    ):
        assert token in full_text, f"Missing PDF token after single-pass parse: {token}"
    blocks = list(_iter_blocks(doctree))
    assert any(b.get("source") == "native" for b in blocks)
    assert all(b.get("source") != "ocr" for b in blocks)
    assert sidecar.shutdown() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier1
def test_t1_r2_04_2_hybrid_ocr_threshold_and_bbox_bounds(
    sidecar: SidecarClient, e2e_fixtures: Dict[str, Path], tmp_path: Path
) -> None:
    """T1-R2-04-2: Hybrid PDF stages 150-DPI PNG only for sparse/scanned page 2 with valid page-point dimensions."""
    stage_dir = tmp_path / "hybrid_stage"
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
    doctree = resp["result"]["doctree"]
    _assert_valid_doctree(doctree, "pdf")
    assert doctree["page_count"] == 2
    blocks = list(_iter_blocks(doctree))

    p1_native = [b for b in blocks if b["page"] == 1 and b.get("source") == "native"]
    assert p1_native and "KS_HYBRID_NATIVE_P1" in _collect_text(doctree)

    pending = resp["result"]["pending_ocr_pages"]
    assert [p["page"] for p in pending] == [2], "Only scanned page 2 should be staged for host OCR"
    entry = pending[0]
    assert Path(entry["image_path"]).is_file()
    assert 0.0 < entry["page_width_pt"] <= 650.0
    assert 0.0 < entry["page_height_pt"] <= 850.0
    assert 0 < entry["pix_width"] <= 1800 and 0 < entry["pix_height"] <= 1800
    assert math.isfinite(entry["page_width_pt"]) and math.isfinite(entry["page_height_pt"])
    assert sidecar.shutdown() == 0


@pytest.mark.r2
@pytest.mark.sidecar
@pytest.mark.tier2
def test_t2_r2_04_1_corrupt_or_empty_pdf_graceful_error(
    sidecar: SidecarClient, tmp_path: Path
) -> None:
    """T2-R2-04-1: Corrupt or 0-byte PDFs return structured JSON-RPC errors without crashing the sidecar."""
    corrupt_pdf = tmp_path / "corrupt.pdf"
    corrupt_pdf.write_bytes(b"%PDF-1.4\n%%NOT_A_VALID_PDF_STREAM")
    empty_pdf = tmp_path / "empty.pdf"
    empty_pdf.write_bytes(b"")

    for bad_path in (corrupt_pdf, empty_pdf):
        resp = sidecar.call(
            "parse",
            {"path": str(bad_path), "kind": "pdf", "ocr": "auto"},
            timeout=30.0,
        )
        assert "error" in resp, f"Expected JSON-RPC error for {bad_path.name}, got {resp}"
        assert isinstance(resp["error"].get("code"), int)

    ping_after = sidecar.call("ping", timeout=10.0)
    assert "result" in ping_after
    assert sidecar.shutdown() == 0
