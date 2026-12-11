from __future__ import annotations

import argparse
import sys
from pathlib import Path

SIDECAR_ROOT = Path(__file__).resolve().parent.parent
if str(SIDECAR_ROOT) not in sys.path:
    sys.path.insert(0, str(SIDECAR_ROOT))

from ks_sidecar.model_downloader import (  # noqa: E402
    BGE_M3_FILE_SPECS,
    BGE_M3_FILES,
    BGE_M3_REPO,
    RAPIDOCR_MODELS,
    download_bge_m3_models,
    download_models_bundle,
    download_rapidocr_models,
    download_url_atomic,
    resolve_target_models_dir,
    sha256_file,
    validate_json_model_file,
    validate_model_artifact,
    validate_onnx_file,
)

__all__ = [
    "BGE_M3_FILES",
    "BGE_M3_FILE_SPECS",
    "BGE_M3_REPO",
    "RAPIDOCR_MODELS",
    "SIDECAR_ROOT",
    "download_bge_m3_models",
    "download_models_bundle",
    "download_rapidocr_models",
    "download_url_atomic",
    "main",
    "resolve_target_models_dir",
    "sha256_file",
    "validate_json_model_file",
    "validate_model_artifact",
    "validate_onnx_file",
]


def main(argv: list[str] | None = None) -> int:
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
    args = parser.parse_args(argv)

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
