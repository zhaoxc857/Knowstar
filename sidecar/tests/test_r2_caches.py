from __future__ import annotations

import hashlib
import math
import shutil
import time
from pathlib import Path
from typing import Any

import numpy as np
import pytest

from ks_sidecar.embed import clear_embed_cache, embed_texts
from ks_sidecar.ocr import clear_ocr_cache, handle_ocr, ocr_image
from ks_sidecar.parsers import (
    PARSE_CACHE_MAX_ENTRIES,
    VISION_CACHE_MAX_ENTRIES,
    _PARSE_CACHE,
    _VISION_IMAGE_CACHE,
    clear_parse_cache,
    clear_vision_cache,
    parse_document,
    prepare_vision_image,
)
from ks_sidecar.paths import has_bge_m3_weights, has_rapidocr_weights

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

    # First call: 4 items with only 2 unique strings -> tokenizer/session runs once for 2 strings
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

    # Second call: 100% cache hit -> ZERO tokenizer/session calls, STILL emits (0, 2) and (2, 2)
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
            # Simulate dynamic batch padding to the longest item in this mini-batch.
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
                # Deterministic signature strictly from unpadded active tokens (order-independent)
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

    # Interleave extreme long and very short texts plus duplicates & equal-length ties.
    texts = [
        "L" * 240,        # idx 0 (long)
        "ab",             # idx 1 (very short, len 2)
        "M" * 60,         # idx 2 (medium)
        "xy",             # idx 3 (very short tie, len 2)
        "H" * 500,        # idx 4 (very long)
        "ab",             # idx 5 (duplicate of idx 1)
        "S" * 10,         # idx 6 (short)
    ]

    # Compute ground-truth per-item embeddings individually first, then clear cache.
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

    # 6 unique strings sliced in ascending length pairs:
    # Batch 0: ["ab", "xy"] (len 2, 2) -> 2*2 = 4 tokens
    # Batch 1: ["S"*10, "M"*60] (len 10, 60) -> 60*2 = 120 tokens
    # Batch 2: ["L"*240, "H"*500] (len 240, 500) -> 500*2 = 1000 tokens
    assert observed_batches == [
        ["ab", "xy"],
        ["S" * 10, "M" * 60],
        ["L" * 240, "H" * 500],
    ]
    # Unsorted batching ([240, 2], [60, 2], [500, 10]) would have cost 480 + 120 + 1000 = 1600 tokens;
    # sorted batching costs only 4 + 120 + 1000 = 1124 tokens.
    assert total_padded_tokens == 1124

    # Original index mapping (including duplicate idx 1 == idx 5) must be 100% preserved.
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

    # Compare against legacy float64-promoted normalization
    norms64 = np.maximum(np.linalg.norm(raw_vecs, axis=-1, keepdims=True), 1e-12)
    legacy = (raw_vecs / norms64).astype(float).tolist()

    for got, ref in zip(res["embeddings"], legacy, strict=True):
        assert _cosine(got, ref) >= 0.9999999


def test_ocr_cache_invalidates_when_file_overwritten_at_same_path(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    clear_ocr_cache()
    img_path = tmp_path / "page.png"
    img_path.write_bytes(b"PNG-BYTES-V1")

    engine_calls: list[bytes] = []

    def fake_engine(arg: Any) -> tuple[list[Any], float]:
        assert isinstance(arg, bytes)
        engine_calls.append(arg)
        label = "Version One Text" if arg == b"PNG-BYTES-V1" else "Version Two Text"
        return ([[[[0, 0], [50, 0], [50, 20], [0, 20]], label, 0.98]], 0.01)

    monkeypatch.setattr("ks_sidecar.ocr._get_engine", lambda: fake_engine)

    # 1. First read -> cache miss
    r1 = handle_ocr({"images": [{"path": str(img_path), "page": 1}]})
    assert r1["results"][0]["text"] == "Version One Text"
    assert len(engine_calls) == 1

    # 2. Same bytes at same path -> cache hit (no new engine invocation)
    r2 = handle_ocr({"images": [{"path": str(img_path), "page": 1}]})
    assert r2["results"][0]["text"] == "Version One Text"
    assert len(engine_calls) == 1

    # 3. Overwrite file at the SAME path with different bytes -> must NOT hit stale entry
    img_path.write_bytes(b"PNG-BYTES-V2")
    r3 = handle_ocr({"images": [{"path": str(img_path), "page": 1}]})
    assert r3["results"][0]["text"] == "Version Two Text"
    assert len(engine_calls) == 2

    # 4. Subsequent call with V2 bytes -> cache hit
    r4 = ocr_image(img_path)
    assert r4["text"] == "Version Two Text"
    assert len(engine_calls) == 2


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

    # Deeply mutate the returned dict to verify deepcopy cache isolation.
    orig_title = tree_1["title"]
    orig_first_sec_title = tree_1["sections"][0]["title"]
    tree_1["title"] = "CORRUPTED_TITLE"
    tree_1["warnings"].append("injected_warning")
    tree_1["sections"][0]["title"] = "CORRUPTED_SECTION"
    if tree_1["sections"][0]["blocks"]:
        tree_1["sections"][0]["blocks"][0]["text"] = "CORRUPTED_BLOCK_TEXT"

    # Parsing a different file path with identical SHA-256 bytes MUST hit _PARSE_CACHE
    # without calling _parse_pdf, emit terminal progress, and return pristine uncorrupted data.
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
    assert hit_events == [("parse", 0, tree_2["page_count"]), ("parse", tree_2["page_count"], tree_2["page_count"])]


def test_parse_cache_invalidates_when_slide_or_extracted_image_deleted(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    import ks_sidecar.parsers as parsers_mod  # noqa: PLC0415

    clear_parse_cache()
    slides_dir = tmp_path / "slides_out"
    images_dir = tmp_path / "images_out"
    pptx_path = FIXTURES_DIR / "sample.pptx"

    real_parse_pptx = parsers_mod._parse_pptx
    pptx_calls = 0

    def spy_parse_pptx(*args: Any, **kwargs: Any) -> dict[str, Any]:
        nonlocal pptx_calls
        pptx_calls += 1
        return real_parse_pptx(*args, **kwargs)

    monkeypatch.setattr(parsers_mod, "_parse_pptx", spy_parse_pptx)

    # 1. Initial parse renders slides and embedded images onto disk -> miss
    tree_1 = parse_document(
        pptx_path,
        render_slides=True,
        slides_out_dir=slides_dir,
        images_out_dir=images_dir,
    )
    assert pptx_calls == 1

    slide_paths: list[Path] = []
    image_paths: list[Path] = []
    for sec in tree_1["sections"]:
        for blk in sec["blocks"]:
            if blk.get("slide_image_path"):
                slide_paths.append(Path(blk["slide_image_path"]))
            if blk.get("image_path"):
                image_paths.append(Path(blk["image_path"]))
    assert len(slide_paths) >= 1
    assert len(image_paths) >= 1
    assert all(p.is_file() for p in slide_paths)
    assert all(p.is_file() for p in image_paths)

    # 2. All slide & image outputs exist -> cache hit (0 extra _parse_pptx calls)
    _ = parse_document(
        pptx_path,
        render_slides=True,
        slides_out_dir=slides_dir,
        images_out_dir=images_dir,
    )
    assert pptx_calls == 1

    # 3. Delete one rendered slide PNG -> cache hit must be rejected & file regenerated!
    victim_slide = slide_paths[0]
    victim_slide.unlink()
    assert not victim_slide.exists()

    _ = parse_document(
        pptx_path,
        render_slides=True,
        slides_out_dir=slides_dir,
        images_out_dir=images_dir,
    )
    assert pptx_calls == 2
    assert victim_slide.is_file()

    # 4. Delete one extracted embedded image -> cache hit must also be rejected & regenerated!
    victim_img = image_paths[0]
    victim_img.unlink()
    assert not victim_img.exists()

    _ = parse_document(
        pptx_path,
        render_slides=True,
        slides_out_dir=slides_dir,
        images_out_dir=images_dir,
    )
    assert pptx_calls == 3
    assert victim_img.is_file()


def test_parse_cache_lru_eviction_cap_and_clear(tmp_path: Path) -> None:
    clear_parse_cache()
    assert len(_PARSE_CACHE) == 0

    first_file = tmp_path / "doc_0.md"
    first_file.write_text("# Doc 0\n\nContent 0", encoding="utf-8")
    parse_document(first_file)

    for idx in range(1, PARSE_CACHE_MAX_ENTRIES):
        md_file = tmp_path / f"doc_{idx}.md"
        md_file.write_text(f"# Doc {idx}\n\nContent {idx}", encoding="utf-8")
        parse_document(md_file)

    assert len(_PARSE_CACHE) == PARSE_CACHE_MAX_ENTRIES

    # Touch doc_0 so it moves to MRU; doc_1 becomes LRU victim when entry #64 arrives.
    parse_document(first_file)
    overflow_file = tmp_path / "doc_overflow.md"
    overflow_file.write_text("# Overflow\n\nOverflow content", encoding="utf-8")
    parse_document(overflow_file)

    assert len(_PARSE_CACHE) == PARSE_CACHE_MAX_ENTRIES
    doc0_sha = hashlib.sha256(first_file.read_bytes()).hexdigest()
    doc1_sha = hashlib.sha256((tmp_path / "doc_1.md").read_bytes()).hexdigest()
    cached_shas = {key[0] for key in _PARSE_CACHE}
    assert doc0_sha in cached_shas
    assert doc1_sha not in cached_shas

    clear_parse_cache()
    assert len(_PARSE_CACHE) == 0


def test_vision_image_cache_hit_invalidation_isolation_and_lru_cap(
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
) -> None:
    from PIL import Image  # noqa: PLC0415

    clear_vision_cache()
    assert len(_VISION_IMAGE_CACHE) == 0

    img_a = tmp_path / "photo_a.png"
    img_b = tmp_path / "photo_b.png"
    Image.new("RGB", (2200, 1600), color=(30, 80, 170)).save(img_a, format="PNG")
    shutil.copyfile(img_a, img_b)

    real_open = Image.open
    open_calls = 0

    def spy_open(*args: Any, **kwargs: Any) -> Any:
        nonlocal open_calls
        open_calls += 1
        return real_open(*args, **kwargs)

    monkeypatch.setattr(Image, "open", spy_open)

    # 1. First call -> cache miss (opens & downscales image)
    res_1 = prepare_vision_image(img_a, max_dim=1024)
    assert open_calls == 1
    assert res_1["downscaled"] is True
    assert max(res_1["width"], res_1["height"]) <= 1024

    # Mutate returned dict to verify cache isolation
    orig_b64 = res_1["data_base64"]
    res_1["data_base64"] = "MUTATED"

    # 2. Duplicate file at different path with same max_dim -> cache hit (0 new Image.open calls)
    res_2 = prepare_vision_image(img_b, max_dim=1024)
    assert open_calls == 1
    assert res_2["data_base64"] == orig_b64

    # 3. Different max_dim -> distinct cache key -> cache miss
    res_small = prepare_vision_image(img_a, max_dim=512)
    assert open_calls == 2
    assert max(res_small["width"], res_small["height"]) <= 512

    # 4. Overwrite img_a with new content -> SHA-256 changes -> cache miss
    Image.new("RGB", (320, 240), color=(200, 50, 60)).save(img_a, format="PNG")
    res_new = prepare_vision_image(img_a, max_dim=1024)
    assert open_calls == 3
    assert res_new["downscaled"] is False
    assert (res_new["width"], res_new["height"]) == (320, 240)

    # 5. Verify LRU cap = 128 and clear_vision_cache()
    clear_vision_cache()
    for i in range(VISION_CACHE_MAX_ENTRIES + 5):
        p = tmp_path / f"tiny_{i}.png"
        # Distinct invalid/raw or tiny payloads still exercise _VISION_IMAGE_CACHE cap cleanly
        p.write_bytes(f"RAW_VISION_PAYLOAD_{i}".encode("ascii"))
        prepare_vision_image(p, max_dim=640)

    assert len(_VISION_IMAGE_CACHE) == VISION_CACHE_MAX_ENTRIES
    first_sha = hashlib.sha256(b"RAW_VISION_PAYLOAD_0").hexdigest()
    latest_sha = hashlib.sha256(f"RAW_VISION_PAYLOAD_{VISION_CACHE_MAX_ENTRIES + 4}".encode("ascii")).hexdigest()
    cached_vision_shas = {k[0] for k in _VISION_IMAGE_CACHE}
    assert first_sha not in cached_vision_shas
    assert latest_sha in cached_vision_shas

    clear_vision_cache()
    assert len(_VISION_IMAGE_CACHE) == 0


def test_real_embed_and_ocr_cache_speedup_and_parity() -> None:
    if not has_bge_m3_weights() or not has_rapidocr_weights():
        pytest.skip("Model weights not downloaded for real speedup measurement")

    clear_embed_cache()
    clear_ocr_cache()

    texts = [
        f"KnowStar benchmark chunk #{i}: hybrid retrieval and citation verification."
        for i in range(12)
    ] + [
        "KnowStar benchmark chunk #0: hybrid retrieval and citation verification.",
        "KnowStar benchmark chunk #1: hybrid retrieval and citation verification.",
    ]

    # Warm model load first so we measure inference vs cache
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

    sample_png = FIXTURES_DIR / "ocr_sample.png"
    _ = ocr_image(sample_png)
    clear_ocr_cache()

    t2 = time.perf_counter()
    uncached_ocr = ocr_image(sample_png)
    uncached_ocr_ms = (time.perf_counter() - t2) * 1000.0

    t3 = time.perf_counter()
    cached_ocr = ocr_image(sample_png)
    cached_ocr_ms = (time.perf_counter() - t3) * 1000.0

    assert uncached_ocr == cached_ocr
    assert cached_ocr_ms < uncached_ocr_ms


def test_monotonic_epoch_cache_keys_and_shared_onnx_infer_lock(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    import threading  # noqa: PLC0415
    from ks_sidecar import ONNX_INFER_LOCK  # noqa: PLC0415
    from ks_sidecar.embed import _embed_cache, get_embed_model_epoch  # noqa: PLC0415
    from ks_sidecar.ocr import _ocr_cache, get_ocr_engine_epoch  # noqa: PLC0415

    clear_embed_cache()
    clear_ocr_cache()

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

    # Switch to a distinct session without clearing cache -> epoch must increment monotonically
    monkeypatch.setattr(
        "ks_sidecar.embed._get_model",
        lambda: (sess_b, tok, ["input_ids", "attention_mask"], ["dense_vecs"]),
    )
    out_b = embed_texts(["same_query"])["embeddings"][0]
    epoch_b = get_embed_model_epoch()
    assert epoch_b == epoch_a + 1
    assert out_a != out_b
    assert all(isinstance(k[0], int) and k[0] in (epoch_a, epoch_b) for k in _embed_cache)

    def make_fake_ocr_engine(tag: str) -> Any:
        def _run(_arg: Any) -> tuple[list[Any], float]:
            nonlocal active_runners, max_concurrent_runners
            assert ONNX_INFER_LOCK.locked()
            with counter_lock:
                active_runners += 1
                max_concurrent_runners = max(max_concurrent_runners, active_runners)
            time.sleep(0.03)
            with counter_lock:
                active_runners -= 1
            return ([[[[0, 0], [10, 0], [10, 10], [0, 10]], tag, 0.99]], 0.01)

        return _run

    eng_1 = make_fake_ocr_engine("eng1")
    eng_2 = make_fake_ocr_engine("eng2")
    monkeypatch.setattr("ks_sidecar.ocr._get_engine", lambda: eng_1)
    assert ocr_image(b"IMG-PAYLOAD")["text"] == "eng1"
    ocr_ep1 = get_ocr_engine_epoch()

    monkeypatch.setattr("ks_sidecar.ocr._get_engine", lambda: eng_2)
    assert ocr_image(b"IMG-PAYLOAD")["text"] == "eng2"
    ocr_ep2 = get_ocr_engine_epoch()
    assert ocr_ep2 == ocr_ep1 + 1
    assert all(isinstance(k[0], int) for k in _ocr_cache)

    # Concurrent embed + OCR calls must serialize ONNX kernel execution via ONNX_INFER_LOCK
    errors: list[BaseException] = []

    def _embed_worker() -> None:
        try:
            embed_texts(["concurrent_text_1", "concurrent_text_2"], batch_size=1)
        except BaseException as exc:  # noqa: BLE001
            errors.append(exc)

    def _ocr_worker() -> None:
        try:
            ocr_image(b"CONCURRENT-IMG-1")
        except BaseException as exc:  # noqa: BLE001
            errors.append(exc)

    t_emb = threading.Thread(target=_embed_worker)
    t_ocr = threading.Thread(target=_ocr_worker)
    t_emb.start()
    t_ocr.start()
    t_emb.join(timeout=5.0)
    t_ocr.join(timeout=5.0)
    assert not errors
    assert max_concurrent_runners == 1
