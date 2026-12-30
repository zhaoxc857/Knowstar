from __future__ import annotations

import hashlib
import math
import shutil
import threading
import time
from pathlib import Path
from typing import Any

import numpy as np
import pytest

from ks_sidecar.embed import clear_embed_cache, embed_texts
from ks_sidecar.parsers import (
    PARSE_CACHE_MAX_ENTRIES,
    _PARSE_CACHE,
    clear_parse_cache,
    parse_document,
)
from ks_sidecar.paths import has_bge_m3_weights

FIXTURES_DIR = Path(__file__).resolve().parent / "fixtures"


def _cosine(a: list[float], b: list[float]) -> float:
    dot = sum(x * y for x, y in zip(a, b, strict=True))
    na = math.sqrt(sum(x * x for x in a))
    nb = math.sqrt(sum(y * y for y in b))
    return dot / max(1e-12, na * nb)


def test_embed_within_batch_dedup_and_100pct_cache_hit_progress(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    clear_embed_cache()
    calls: list[list[str]] = []

    class FakeEncoding:
        ids = [1, 2, 3]
        attention_mask = [1, 1, 1]

    class FakeTokenizer:
        def encode_batch(self, batch: list[str]) -> list[FakeEncoding]:
            calls.append(list(batch))
            return [FakeEncoding() for _ in batch]

    class FakeSession:
        def run(self, _output_names: list[str], feed_dict: dict[str, Any]) -> list[Any]:
            bsz = feed_dict["input_ids"].shape[0]
            vecs = np.zeros((bsz, 1024), dtype=np.float32)
            for row in range(bsz):
                vecs[row, row % 16] = float(row + 1)
                vecs[row, 100] = 0.5
            return [vecs]

    fake_session = FakeSession()
    fake_tokenizer = FakeTokenizer()
    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (fake_session, fake_tokenizer, ["input_ids", "attention_mask"], ["dense_vecs"]),
    )

    events_1: list[tuple[str, int, int]] = []
    res_1 = embed_texts(
        ["alpha", "beta", "alpha", "alpha"],
        batch_size=8,
        emit_progress=lambda stage, done, total: events_1.append((stage, done, total)),
    )
    assert len(calls) == 1
    assert len(calls[0]) == 2
    assert set(calls[0]) == {"alpha", "beta"}
    assert len(res_1["embeddings"]) == 4
    assert res_1["embeddings"][0] == res_1["embeddings"][2] == res_1["embeddings"][3]
    assert res_1["embeddings"][0] != res_1["embeddings"][1]
    assert events_1[0] == ("embed", 0, 4)
    assert events_1[-1] == ("embed", 4, 4)

    events_2: list[tuple[str, int, int]] = []
    res_2 = embed_texts(
        ["beta", "alpha"],
        batch_size=8,
        emit_progress=lambda stage, done, total: events_2.append((stage, done, total)),
    )
    assert len(calls) == 1
    assert res_2["embeddings"][0] == res_1["embeddings"][1]
    assert res_2["embeddings"][1] == res_1["embeddings"][0]
    assert events_2 == [("embed", 0, 2), ("embed", 2, 2)]


def test_embed_length_sorted_minibatching_minimizes_padding_and_preserves_order(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    clear_embed_cache()
    observed_batches: list[list[str]] = []
    total_padded_tokens = 0

    class DynamicPadTokenizer:
        def encode_batch(self, batch: list[str]) -> list[Any]:
            nonlocal total_padded_tokens
            observed_batches.append(list(batch))
            raw_token_lens = [max(1, len(text)) for text in batch]
            max_len = max(raw_token_lens)
            total_padded_tokens += max_len * len(batch)
            out: list[Any] = []
            for text, tok_len in zip(batch, raw_token_lens, strict=True):
                digest_byte = hashlib.sha256(text.encode("utf-8")).digest()[0] + 2
                ids = [digest_byte] * tok_len + [1] * (max_len - tok_len)
                mask = [1] * tok_len + [0] * (max_len - tok_len)
                enc = type("Enc", (), {"ids": ids, "attention_mask": mask})()
                out.append(enc)
            return out

    class DeterministicTextSession:
        def run(self, _output_names: list[str], feed_dict: dict[str, Any]) -> list[Any]:
            input_ids = feed_dict["input_ids"]
            attention_mask = feed_dict["attention_mask"]
            bsz = input_ids.shape[0]
            vecs = np.zeros((bsz, 1024), dtype=np.float32)
            for row in range(bsz):
                true_len = int(np.sum(attention_mask[row]))
                token_tag = int(input_ids[row, 0])
                vecs[row, 0] = float(true_len)
                vecs[row, 1] = float(token_tag)
                vecs[row, (true_len + token_tag) % 512 + 2] = 1.0
            return [vecs]

    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (
            DeterministicTextSession(),
            DynamicPadTokenizer(),
            ["input_ids", "attention_mask"],
            ["dense_vecs"],
        ),
    )

    texts = [
        "L" * 240,
        "ab",
        "M" * 60,
        "xy",
        "H" * 500,
        "ab",
        "S" * 10,
    ]

    expected_per_idx: list[list[float]] = []
    for item in texts:
        clear_embed_cache()
        single = embed_texts([item], batch_size=1)["embeddings"][0]
        expected_per_idx.append(single)

    clear_embed_cache()
    observed_batches.clear()
    total_padded_tokens = 0

    batched_res = embed_texts(texts, batch_size=2)
    got_embeddings = batched_res["embeddings"]

    assert observed_batches == [
        ["ab", "xy"],
        ["S" * 10, "M" * 60],
        ["L" * 240, "H" * 500],
    ]
    assert total_padded_tokens == 1124

    assert len(got_embeddings) == len(texts)
    assert got_embeddings[1] == got_embeddings[5]
    for idx, (got, expected) in enumerate(zip(got_embeddings, expected_per_idx, strict=True)):
        assert got == expected, f"Order invariance broken at index {idx}"


def test_embed_float32_tolist_numerical_parity(monkeypatch: pytest.MonkeyPatch) -> None:
    clear_embed_cache()
    rng = np.random.default_rng(42)
    raw_vecs = rng.normal(size=(3, 1024)).astype(np.float32)

    class FakeEncoding:
        ids = [1, 2, 3]
        attention_mask = [1, 1, 1]

    class FakeTokenizer:
        def encode_batch(self, batch: list[str]) -> list[FakeEncoding]:
            return [FakeEncoding() for _ in batch]

    class FakeSession:
        def run(self, _output_names: list[str], _feed_dict: dict[str, Any]) -> list[Any]:
            return [raw_vecs]

    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (FakeSession(), FakeTokenizer(), ["input_ids", "attention_mask"], ["dense_vecs"]),
    )

    res = embed_texts(["t0", "t1", "t2"], batch_size=16)
    norms64 = np.maximum(np.linalg.norm(raw_vecs, axis=-1, keepdims=True), 1e-12)
    legacy = (raw_vecs / norms64).astype(float).tolist()

    for got, ref in zip(res["embeddings"], legacy, strict=True):
        assert _cosine(got, ref) >= 0.9999999


def test_parse_cache_content_hash_hit_speedup_and_deepcopy_isolation(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import ks_sidecar.parsers as parsers_mod  # noqa: PLC0415

    clear_parse_cache()
    pdf_a = tmp_path / "paper_original.pdf"
    pdf_b = tmp_path / "paper_duplicate_copy.pdf"
    shutil.copyfile(FIXTURES_DIR / "sample.pdf", pdf_a)
    shutil.copyfile(FIXTURES_DIR / "sample.pdf", pdf_b)

    real_parse_pdf = parsers_mod._parse_pdf
    pdf_parse_calls = 0

    def spy_parse_pdf(*args: Any, **kwargs: Any) -> dict[str, Any]:
        nonlocal pdf_parse_calls
        pdf_parse_calls += 1
        return real_parse_pdf(*args, **kwargs)

    monkeypatch.setattr(parsers_mod, "_parse_pdf", spy_parse_pdf)

    t0 = time.perf_counter()
    tree_1 = parse_document(pdf_a, ocr="off")
    miss_ms = (time.perf_counter() - t0) * 1000.0
    assert pdf_parse_calls == 1

    orig_title = tree_1["title"]
    orig_first_sec_title = tree_1["sections"][0]["title"]
    tree_1["title"] = "CORRUPTED_TITLE"
    tree_1["warnings"].append("injected_warning")
    tree_1["sections"][0]["title"] = "CORRUPTED_SECTION"
    if tree_1["sections"][0]["blocks"]:
        tree_1["sections"][0]["blocks"][0]["text"] = "CORRUPTED_BLOCK_TEXT"

    hit_events: list[tuple[str, int, int]] = []
    t1 = time.perf_counter()
    tree_2 = parse_document(
        pdf_b,
        ocr="off",
        emit_progress=lambda stage, done, total: hit_events.append((stage, done, total)),
    )
    hit_ms = (time.perf_counter() - t1) * 1000.0

    assert pdf_parse_calls == 1
    assert hit_ms < miss_ms
    assert tree_2["title"] == orig_title
    assert tree_2["warnings"] == []
    assert tree_2["sections"][0]["title"] == orig_first_sec_title
    if tree_2["sections"][0]["blocks"]:
        assert tree_2["sections"][0]["blocks"][0]["text"] != "CORRUPTED_BLOCK_TEXT"
    assert hit_events == [
        ("parse", 0, tree_2["page_count"]),
        ("parse", tree_2["page_count"], tree_2["page_count"]),
    ]


def test_parse_cache_invalidates_when_extracted_image_or_staged_ocr_png_deleted(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import pymupdf  # noqa: PLC0415
    import ks_sidecar.parsers as parsers_mod  # noqa: PLC0415

    clear_parse_cache()
    images_dir = tmp_path / "images_out"
    staging_dir = tmp_path / "ocr_staging"

    # Build a 2-page PDF: page 1 has a high-variance embedded figure + body text;
    # page 2 is blank/scanned so `pending_ocr_pages` stages a 150-DPI PNG.
    rng = np.random.default_rng(7)
    rgb_noise = rng.integers(0, 256, size=(180, 240, 3), dtype=np.uint8).tobytes()
    fig_pix = pymupdf.Pixmap(pymupdf.csRGB, 240, 180, rgb_noise, False)
    fig_png = fig_pix.tobytes("png")

    pdf_path = tmp_path / "figure_and_scan.pdf"
    with pymupdf.open() as doc:
        p1 = doc.new_page(width=600, height=800)
        p1.insert_text(
            (50, 60),
            "Chapter 1 Digital Page With Figure. " * 6,
            fontsize=11,
        )
        p1.insert_image(pymupdf.Rect(60, 120, 300, 300), stream=fig_png)
        _p2 = doc.new_page(width=600, height=800)
        doc.save(str(pdf_path))

    real_parse_pdf = parsers_mod._parse_pdf
    pdf_calls = 0

    def spy_parse_pdf(*args: Any, **kwargs: Any) -> dict[str, Any]:
        nonlocal pdf_calls
        pdf_calls += 1
        return real_parse_pdf(*args, **kwargs)

    monkeypatch.setattr(parsers_mod, "_parse_pdf", spy_parse_pdf)

    tree_1 = parse_document(
        pdf_path,
        ocr="auto",
        images_out_dir=images_dir,
        ocr_staging_dir=staging_dir,
    )
    assert pdf_calls == 1

    image_paths = [
        Path(blk["image_path"])
        for sec in tree_1["sections"]
        for blk in sec["blocks"]
        if blk.get("image_path")
    ]
    staged_paths = [Path(p["image_path"]) for p in tree_1["pending_ocr_pages"]]
    assert len(image_paths) == 1 and image_paths[0].is_file()
    assert len(staged_paths) == 1 and staged_paths[0].is_file()

    # Cache hit when both artifacts exist
    _ = parse_document(
        pdf_path,
        ocr="auto",
        images_out_dir=images_dir,
        ocr_staging_dir=staging_dir,
    )
    assert pdf_calls == 1

    # Delete extracted figure -> cache invalidated & regenerated
    image_paths[0].unlink()
    _ = parse_document(
        pdf_path,
        ocr="auto",
        images_out_dir=images_dir,
        ocr_staging_dir=staging_dir,
    )
    assert pdf_calls == 2
    assert image_paths[0].is_file()

    # Delete staged OCR PNG -> cache invalidated & regenerated
    staged_paths[0].unlink()
    _ = parse_document(
        pdf_path,
        ocr="auto",
        images_out_dir=images_dir,
        ocr_staging_dir=staging_dir,
    )
    assert pdf_calls == 3
    assert staged_paths[0].is_file()

    import json

    manifest = images_dir / "source-v1.json"
    figure = images_dir / json.loads(manifest.read_text(encoding="utf-8"))["pages"][0]["figures"][0]["file"]
    figure.unlink()
    parse_document(pdf_path, images_out_dir=images_dir, ocr_staging_dir=staging_dir)
    assert pdf_calls == 4 and figure.is_file()
    manifest.write_text('{"version":0,"pages":[]}', encoding="utf-8")
    parse_document(pdf_path, images_out_dir=images_dir, ocr_staging_dir=staging_dir)
    assert pdf_calls == 5 and json.loads(manifest.read_text(encoding="utf-8"))["version"] == 1


def test_parse_cache_lru_eviction_cap_and_clear(tmp_path: Path) -> None:
    import pymupdf  # noqa: PLC0415

    clear_parse_cache()
    assert len(_PARSE_CACHE) == 0

    def _make_tiny_pdf(idx_label: str) -> Path:
        p = tmp_path / f"doc_{idx_label}.pdf"
        with pymupdf.open() as doc:
            pg = doc.new_page(width=300, height=200)
            pg.insert_text((30, 60), f"Document #{idx_label} body content for LRU eviction test.")
            doc.save(str(p))
        return p

    first_file = _make_tiny_pdf("0")
    parse_document(first_file, ocr="off")

    doc1_file = _make_tiny_pdf("1")
    parse_document(doc1_file, ocr="off")

    for idx in range(2, PARSE_CACHE_MAX_ENTRIES):
        parse_document(_make_tiny_pdf(str(idx)), ocr="off")

    assert len(_PARSE_CACHE) == PARSE_CACHE_MAX_ENTRIES

    # Touch doc_0 so it moves to MRU; doc_1 becomes LRU victim when overflow entry arrives.
    parse_document(first_file, ocr="off")
    overflow_file = _make_tiny_pdf("overflow")
    parse_document(overflow_file, ocr="off")

    assert len(_PARSE_CACHE) == PARSE_CACHE_MAX_ENTRIES
    doc0_sha = hashlib.sha256(first_file.read_bytes()).hexdigest()
    doc1_sha = hashlib.sha256(doc1_file.read_bytes()).hexdigest()
    cached_shas = {key[0] for key in _PARSE_CACHE}
    assert doc0_sha in cached_shas
    assert doc1_sha not in cached_shas

    clear_parse_cache()
    assert len(_PARSE_CACHE) == 0


def test_real_embed_cache_speedup_and_parity() -> None:
    if not has_bge_m3_weights():
        pytest.skip("bge-m3 weights not downloaded for real speedup measurement")

    clear_embed_cache()
    texts = [
        f"KnowStar benchmark chunk #{i}: hybrid retrieval and citation verification."
        for i in range(12)
    ] + [
        "KnowStar benchmark chunk #0: hybrid retrieval and citation verification.",
        "KnowStar benchmark chunk #1: hybrid retrieval and citation verification.",
    ]

    _ = embed_texts(["warmup text"])
    clear_embed_cache()

    t0 = time.perf_counter()
    uncached_emb = embed_texts(texts, batch_size=16)
    uncached_ms = (time.perf_counter() - t0) * 1000.0

    t1 = time.perf_counter()
    cached_emb = embed_texts(texts, batch_size=16)
    cached_ms = (time.perf_counter() - t1) * 1000.0

    assert uncached_emb == cached_emb
    assert cached_ms < uncached_ms


def test_monotonic_epoch_cache_keys_and_shared_onnx_infer_lock(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    from ks_sidecar import ONNX_INFER_LOCK  # noqa: PLC0415
    from ks_sidecar.embed import _embed_cache, get_embed_model_epoch  # noqa: PLC0415

    clear_embed_cache()

    active_runners = 0
    max_concurrent_runners = 0
    counter_lock = threading.Lock()

    class FakeEncoding:
        ids = [1, 2, 3]
        attention_mask = [1, 1, 1]

    class FakeTokenizer:
        def encode_batch(self, batch: list[str]) -> list[FakeEncoding]:
            return [FakeEncoding() for _ in batch]

    class FakeSession:
        def __init__(self, bias: float) -> None:
            self.bias = bias

        def run(self, _output_names: list[str], feed_dict: dict[str, Any]) -> list[Any]:
            nonlocal active_runners, max_concurrent_runners
            assert ONNX_INFER_LOCK.locked()
            with counter_lock:
                active_runners += 1
                max_concurrent_runners = max(max_concurrent_runners, active_runners)
            time.sleep(0.03)
            with counter_lock:
                active_runners -= 1
            bsz = feed_dict["input_ids"].shape[0]
            vecs = np.zeros((bsz, 1024), dtype=np.float32)
            vecs[:, 0] = 1.0
            vecs[:, 1] = self.bias
            return [vecs]

    sess_a = FakeSession(0.25)
    sess_b = FakeSession(3.0)
    tok = FakeTokenizer()

    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (sess_a, tok, ["input_ids", "attention_mask"], ["dense_vecs"]),
    )
    out_a = embed_texts(["same_query"])["embeddings"][0]
    epoch_a = get_embed_model_epoch()

    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (sess_b, tok, ["input_ids", "attention_mask"], ["dense_vecs"]),
    )
    out_b = embed_texts(["same_query"])["embeddings"][0]
    epoch_b = get_embed_model_epoch()
    assert epoch_b == epoch_a + 1
    assert out_a != out_b
    assert all(isinstance(k[0], int) and k[0] in (epoch_a, epoch_b) for k in _embed_cache)

    errors: list[BaseException] = []

    def _embed_worker(prefix: str) -> None:
        try:
            embed_texts([f"{prefix}_1", f"{prefix}_2"], batch_size=1)
        except BaseException as exc:  # noqa: BLE001
            errors.append(exc)

    t1 = threading.Thread(target=_embed_worker, args=("worker_a",))
    t2 = threading.Thread(target=_embed_worker, args=("worker_b",))
    t1.start()
    t2.start()
    t1.join(timeout=5.0)
    t2.join(timeout=5.0)
    assert not errors
    assert max_concurrent_runners == 1
