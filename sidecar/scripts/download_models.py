from __future__ import annotations

import argparse
import hashlib
import os
import shutil
import sys
import urllib.error
import urllib.request
from pathlib import Path

SIDECAR_ROOT = Path(__file__).resolve().parent.parent

BGE_M3_REPO = "Xenova/bge-m3"
BGE_M3_FILES: list[tuple[str, str]] = [
    ("onnx/model_int8.onnx", "model_int8.onnx"),
    ("tokenizer.json", "tokenizer.json"),
    ("tokenizer_config.json", "tokenizer_config.json"),
    ("config.json", "config.json"),
    ("special_tokens_map.json", "special_tokens_map.json"),
]

RAPIDOCR_MODELS: list[dict[str, str]] = [
    {
        "filename": "ch_PP-OCRv4_det_mobile.onnx",
        "sha256": "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9",
        "urls": (
            "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/det/ch_PP-OCRv4_det_mobile.onnx"
        ),
        "fallback_urls": (
            "https://huggingface.co/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/det/ch_PP-OCRv4_det_mobile.onnx"
        ),
        "mirror_urls": (
            "https://hf-mirror.com/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/det/ch_PP-OCRv4_det_mobile.onnx"
        ),
    },
    {
        "filename": "ch_PP-OCRv4_rec_mobile.onnx",
        "sha256": "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b",
        "urls": (
            "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile.onnx"
        ),
        "fallback_urls": (
            "https://huggingface.co/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile.onnx"
        ),
        "mirror_urls": (
            "https://hf-mirror.com/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile.onnx"
        ),
    },
    {
        "filename": "ch_ppocr_mobile_v2.0_cls_mobile.onnx",
        "sha256": "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
        "urls": (
            "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx"
        ),
        "fallback_urls": (
            "https://huggingface.co/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx"
        ),
        "mirror_urls": (
            "https://hf-mirror.com/RapidAI/RapidOCR/resolve/v3.10.0/"
            "onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx"
        ),
    },
]


def resolve_target_models_dir(cli_models_dir: str | None) -> Path:
    if cli_models_dir:
        return Path(cli_models_dir).expanduser().resolve()
    env_dir = os.environ.get("KNOWSTAR_MODELS_DIR", "").strip()
    if env_dir:
        return Path(env_dir).expanduser().resolve()
    return SIDECAR_ROOT / "models"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def download_url_atomic(url: str, dest: Path, expected_sha256: str | None = None) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = dest.with_suffix(dest.suffix + ".tmp")
    req = urllib.request.Request(url, headers={"User-Agent": "knowstar-model-downloader/1.0"})
    with urllib.request.urlopen(req, timeout=120) as resp, tmp_path.open("wb") as out:
        shutil.copyfileobj(resp, out, length=1024 * 1024)
    if expected_sha256:
        actual = sha256_file(tmp_path)
        if actual.lower() != expected_sha256.lower():
            tmp_path.unlink(missing_ok=True)
            raise ValueError(
                f"SHA256 mismatch for {dest.name}: expected {expected_sha256}, got {actual}"
            )
    os.replace(tmp_path, dest)


def download_rapidocr_models(rapidocr_dir: Path, force: bool = False) -> None:
    rapidocr_dir.mkdir(parents=True, exist_ok=True)
    for spec in RAPIDOCR_MODELS:
        filename = spec["filename"]
        expected_sha = spec["sha256"]
        dest = rapidocr_dir / filename
        if not force and dest.is_file() and dest.stat().st_size > 0:
            if sha256_file(dest).lower() == expected_sha.lower():
                print(f"[rapidocr] OK (cached): {dest}")
                continue
            print(f"[rapidocr] Checksum mismatch, re-downloading: {dest}")

        if os.environ.get("GITHUB_ACTIONS", "").lower() == "true":
            candidates = [spec["fallback_urls"], spec["urls"], spec["mirror_urls"]]
        else:
            candidates = [spec["urls"], spec["fallback_urls"], spec["mirror_urls"]]
        last_err: Exception | None = None
        for url in candidates:
            try:
                print(f"[rapidocr] Downloading {filename} from {url} ...")
                download_url_atomic(url, dest, expected_sha256=expected_sha)
                print(
                    f"[rapidocr] Saved {dest} ({dest.stat().st_size / (1024 * 1024):.2f} MiB)"
                )
                last_err = None
                break
            except Exception as exc:  # noqa: BLE001
                last_err = exc
                print(f"[rapidocr] Failed from {url}: {exc}", file=sys.stderr)
        if last_err is not None:
            raise RuntimeError(
                f"Unable to download RapidOCR model {filename}"
            ) from last_err


def download_bge_m3_models(bge_dir: Path, force: bool = False) -> None:
    try:
        from huggingface_hub import hf_hub_download
    except ImportError as exc:
        raise RuntimeError(
            "huggingface-hub is required to download bge-m3 weights. "
            "Run `uv sync` in sidecar/ first."
        ) from exc

    bge_dir.mkdir(parents=True, exist_ok=True)
    staging_dir = bge_dir / "_hf_staging"
    endpoints = [
        os.environ.get("HF_ENDPOINT", "").strip() or "https://huggingface.co",
        "https://hf-mirror.com",
    ]
    # Deduplicate endpoints while preserving order
    seen: set[str] = set()
    ordered_endpoints: list[str] = []
    for ep in endpoints:
        ep_norm = ep.rstrip("/")
        if ep_norm not in seen:
            seen.add(ep_norm)
            ordered_endpoints.append(ep_norm)

    try:
        for repo_path, local_name in BGE_M3_FILES:
            dest = bge_dir / local_name
            if not force and dest.is_file() and dest.stat().st_size > 0:
                print(f"[bge-m3] OK (cached): {dest}")
                continue

            last_err: Exception | None = None
            for endpoint in ordered_endpoints:
                try:
                    print(
                        f"[bge-m3] Downloading {BGE_M3_REPO}/{repo_path} "
                        f"via {endpoint} ..."
                    )
                    downloaded = hf_hub_download(
                        repo_id=BGE_M3_REPO,
                        filename=repo_path,
                        local_dir=str(staging_dir),
                        endpoint=endpoint,
                        force_download=force,
                    )
                    src = Path(downloaded)
                    if not src.is_file() or src.stat().st_size == 0:
                        raise RuntimeError(f"Downloaded file is empty: {src}")
                    tmp_dest = dest.with_suffix(dest.suffix + ".tmp")
                    shutil.copy2(src, tmp_dest)
                    os.replace(tmp_dest, dest)
                    print(
                        f"[bge-m3] Saved {dest} "
                        f"({dest.stat().st_size / (1024 * 1024):.2f} MiB)"
                    )
                    last_err = None
                    break
                except Exception as exc:  # noqa: BLE001
                    last_err = exc
                    print(
                        f"[bge-m3] Download failed via {endpoint}: {exc}",
                        file=sys.stderr,
                    )
            if last_err is not None:
                raise RuntimeError(
                    f"Unable to download {BGE_M3_REPO}/{repo_path}"
                ) from last_err
    finally:
        if staging_dir.exists():
            shutil.rmtree(staging_dir, ignore_errors=True)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Download local bge-m3 INT8 and RapidOCR ONNX weights for KnowStar."
    )
    parser.add_argument(
        "--models-dir",
        default=None,
        help="Target models directory (default: KNOWSTAR_MODELS_DIR or sidecar/models)",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Force re-download even if weights already exist",
    )
    parser.add_argument(
        "--only",
        choices=["all", "bge-m3", "rapidocr"],
        default="all",
        help="Download only a specific model group",
    )
    args = parser.parse_args()

    models_dir = resolve_target_models_dir(args.models_dir)
    models_dir.mkdir(parents=True, exist_ok=True)
    print(f"Target models directory: {models_dir}")

    if args.only in ("all", "rapidocr"):
        download_rapidocr_models(models_dir / "rapidocr", force=args.force)
    if args.only in ("all", "bge-m3"):
        download_bge_m3_models(models_dir / "bge-m3", force=args.force)

    print("All requested models are ready.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
