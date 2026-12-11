from __future__ import annotations

import hashlib
import json
import os
import shutil
import sys
import tempfile
import urllib.request
from pathlib import Path
from typing import Any, Callable

from ks_sidecar.paths import (
    find_bge_m3_files,
    find_rapidocr_files,
    get_models_dir,
    get_sidecar_root,
)

BGE_M3_REPO = "Xenova/bge-m3"
BGE_M3_FILES: list[tuple[str, str]] = [
    ("onnx/model_int8.onnx", "model_int8.onnx"),
    ("tokenizer.json", "tokenizer.json"),
    ("tokenizer_config.json", "tokenizer_config.json"),
    ("config.json", "config.json"),
    ("special_tokens_map.json", "special_tokens_map.json"),
]

BGE_M3_FILE_SPECS: dict[str, tuple[int, str]] = {
    "model_int8.onnx": (32 * 1024 * 1024, "onnx"),
    "tokenizer.json": (512 * 1024, "json"),
    "tokenizer_config.json": (20, "json"),
    "config.json": (20, "json"),
    "special_tokens_map.json": (10, "json"),
}

RAPIDOCR_MODELS: list[dict[str, Any]] = [
    {
        "filename": "ch_PP-OCRv4_det_mobile.onnx",
        "sha256": "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9",
        "min_bytes": 512 * 1024,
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
        "min_bytes": 1024 * 1024,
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
        "min_bytes": 128 * 1024,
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

# Valid onnx.ModelProto top-level protobuf field tags (ir_version=0x08, opset_import=0x12, etc.)
_VALID_ONNX_PROTO_TAGS = frozenset(
    {0x08, 0x12, 0x1A, 0x22, 0x2A, 0x30, 0x3A, 0x42, 0x4A, 0x52, 0x72}
)
_TEXT_ERROR_PREFIXES = (
    b"<!doctype",
    b"<html",
    b"<?xml",
    b"{",
    b"version https://git-lfs.github.com",
    b"entry not found",
    b"404",
    b"accessdenied",
)


def resolve_target_models_dir(cli_models_dir: str | None) -> Path:
    if cli_models_dir:
        return Path(cli_models_dir).expanduser().resolve()
    env_dir = os.environ.get("KNOWSTAR_MODELS_DIR", "").strip()
    if env_dir:
        return Path(env_dir).expanduser().resolve()
    if getattr(sys, "frozen", False):
        return get_models_dir()
    return get_sidecar_root() / "models"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def validate_onnx_file(
    path: Path,
    *,
    min_bytes: int = 64,
    expected_sha256: str | None = None,
) -> None:
    if not path.is_file():
        raise ValueError(f"ONNX file does not exist: {path}")
    size = path.stat().st_size
    if size < max(8, min_bytes):
        raise ValueError(
            f"ONNX file {path.name} is too small ({size} bytes < {min_bytes} minimum)"
        )
    with path.open("rb") as fh:
        header = fh.read(64)
    lowered = header.lstrip().lower()
    for bad_prefix in _TEXT_ERROR_PREFIXES:
        if lowered.startswith(bad_prefix):
            raise ValueError(
                f"ONNX file {path.name} appears to be a text/HTML/LFS payload instead of binary ONNX"
            )
    first_tag = header[0]
    if first_tag not in _VALID_ONNX_PROTO_TAGS:
        raise ValueError(
            f"Invalid ONNX ModelProto header tag 0x{first_tag:02x} in {path.name}"
        )
    if first_tag == 0x08 and (len(header) < 2 or not (1 <= header[1] <= 64)):
        raise ValueError(
            f"Invalid ONNX ModelProto ir_version byte 0x{header[1]:02x} in {path.name}"
        )
    if expected_sha256:
        actual = sha256_file(path)
        if actual.lower() != expected_sha256.lower():
            raise ValueError(
                f"SHA256 mismatch for {path.name}: expected {expected_sha256}, got {actual}"
            )


def validate_json_model_file(path: Path, *, min_bytes: int = 2) -> None:
    if not path.is_file():
        raise ValueError(f"Model JSON file does not exist: {path}")
    size = path.stat().st_size
    if size < min_bytes:
        raise ValueError(
            f"Model JSON file {path.name} is too small ({size} bytes < {min_bytes} minimum)"
        )
    try:
        parsed = json.loads(path.read_text(encoding="utf-8"))
    except Exception as exc:  # noqa: BLE001
        raise ValueError(f"Invalid JSON in {path.name}: {exc}") from exc
    if not isinstance(parsed, dict) or not parsed:
        raise ValueError(f"Expected non-empty JSON object in {path.name}")
    if path.name == "tokenizer.json" and "model" not in parsed:
        raise ValueError("tokenizer.json is missing required 'model' section")


def validate_model_artifact(
    path: Path,
    *,
    kind: str | None = None,
    min_bytes: int = 1,
    expected_sha256: str | None = None,
) -> None:
    resolved_kind = kind
    if resolved_kind is None:
        suffix = path.suffix.lower()
        if suffix == ".onnx":
            resolved_kind = "onnx"
        elif suffix == ".json":
            resolved_kind = "json"

    if resolved_kind == "onnx":
        validate_onnx_file(path, min_bytes=min_bytes, expected_sha256=expected_sha256)
        return
    if resolved_kind == "json":
        validate_json_model_file(path, min_bytes=min_bytes)
        if expected_sha256:
            actual = sha256_file(path)
            if actual.lower() != expected_sha256.lower():
                raise ValueError(
                    f"SHA256 mismatch for {path.name}: expected {expected_sha256}, got {actual}"
                )
        return

    if not path.is_file():
        raise ValueError(f"Model file does not exist: {path}")
    size = path.stat().st_size
    if size < min_bytes:
        raise ValueError(
            f"Model file {path.name} is too small ({size} bytes < {min_bytes} minimum)"
        )
    if expected_sha256:
        actual = sha256_file(path)
        if actual.lower() != expected_sha256.lower():
            raise ValueError(
                f"SHA256 mismatch for {path.name}: expected {expected_sha256}, got {actual}"
            )


def _new_atomic_tmp_path(dest: Path) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    fd, raw_tmp = tempfile.mkstemp(
        prefix=f".{dest.name}.",
        suffix=".tmp",
        dir=str(dest.parent),
    )
    os.close(fd)
    return Path(raw_tmp)


def download_url_atomic(
    url: str,
    dest: Path,
    expected_sha256: str | None = None,
    *,
    min_bytes: int = 1,
    kind: str | None = None,
) -> None:
    tmp_path = _new_atomic_tmp_path(dest)
    try:
        req = urllib.request.Request(
            url, headers={"User-Agent": "knowstar-model-downloader/1.0"}
        )
        with urllib.request.urlopen(req, timeout=120) as resp, tmp_path.open("wb") as out:
            shutil.copyfileobj(resp, out, length=1024 * 1024)
        validate_model_artifact(
            tmp_path,
            kind=kind,
            min_bytes=min_bytes,
            expected_sha256=expected_sha256,
        )
        os.replace(tmp_path, dest)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def download_rapidocr_models(
    rapidocr_dir: Path,
    force: bool = False,
    *,
    on_file_done: Callable[[str], None] | None = None,
) -> list[str]:
    rapidocr_dir.mkdir(parents=True, exist_ok=True)
    saved_paths: list[str] = []
    for spec in RAPIDOCR_MODELS:
        filename = str(spec["filename"])
        expected_sha = str(spec["sha256"])
        min_bytes = int(spec.get("min_bytes", 64 * 1024))
        dest = rapidocr_dir / filename
        if not force and dest.is_file():
            try:
                validate_onnx_file(
                    dest, min_bytes=min_bytes, expected_sha256=expected_sha
                )
                print(f"[rapidocr] OK (cached): {dest}", file=sys.stderr)
                saved_paths.append(str(dest))
                if on_file_done is not None:
                    on_file_done(filename)
                continue
            except ValueError as exc:
                print(
                    f"[rapidocr] Cached file failed validation ({exc}), re-downloading: {dest}",
                    file=sys.stderr,
                )

        if os.environ.get("GITHUB_ACTIONS", "").lower() == "true":
            candidates = [spec["fallback_urls"], spec["urls"], spec["mirror_urls"]]
        else:
            candidates = [spec["urls"], spec["fallback_urls"], spec["mirror_urls"]]
        last_err: Exception | None = None
        for url in candidates:
            try:
                print(f"[rapidocr] Downloading {filename} from {url} ...", file=sys.stderr)
                download_url_atomic(
                    str(url),
                    dest,
                    expected_sha256=expected_sha,
                    min_bytes=min_bytes,
                    kind="onnx",
                )
                print(
                    f"[rapidocr] Saved {dest} ({dest.stat().st_size / (1024 * 1024):.2f} MiB)",
                    file=sys.stderr,
                )
                saved_paths.append(str(dest))
                if on_file_done is not None:
                    on_file_done(filename)
                last_err = None
                break
            except Exception as exc:  # noqa: BLE001
                last_err = exc
                print(f"[rapidocr] Failed from {url}: {exc}", file=sys.stderr)
        if last_err is not None:
            raise RuntimeError(
                f"Unable to download RapidOCR model {filename}"
            ) from last_err
    return saved_paths


def download_bge_m3_models(
    bge_dir: Path,
    force: bool = False,
    *,
    on_file_done: Callable[[str], None] | None = None,
) -> list[str]:
    try:
        from huggingface_hub import hf_hub_download  # type: ignore[import-not-found]
    except ImportError:
        hf_hub_download = None

    bge_dir.mkdir(parents=True, exist_ok=True)
    staging_dir = Path(tempfile.mkdtemp(prefix=".hf_staging_", dir=str(bge_dir)))
    endpoints = [
        os.environ.get("HF_ENDPOINT", "").strip() or "https://huggingface.co",
        "https://hf-mirror.com",
    ]
    seen: set[str] = set()
    ordered_endpoints: list[str] = []
    for ep in endpoints:
        ep_norm = ep.rstrip("/")
        if ep_norm not in seen:
            seen.add(ep_norm)
            ordered_endpoints.append(ep_norm)

    saved_paths: list[str] = []
    try:
        for repo_path, local_name in BGE_M3_FILES:
            dest = bge_dir / local_name
            min_bytes, kind = BGE_M3_FILE_SPECS.get(local_name, (1, "raw"))
            artifact_kind = kind if kind in ("onnx", "json") else None

            if not force and dest.is_file():
                try:
                    validate_model_artifact(dest, kind=artifact_kind, min_bytes=min_bytes)
                    print(f"[bge-m3] OK (cached): {dest}", file=sys.stderr)
                    saved_paths.append(str(dest))
                    if on_file_done is not None:
                        on_file_done(local_name)
                    continue
                except ValueError as exc:
                    print(
                        f"[bge-m3] Cached file failed validation ({exc}), re-downloading: {dest}",
                        file=sys.stderr,
                    )

            last_err: Exception | None = None
            for endpoint in ordered_endpoints:
                try:
                    print(
                        f"[bge-m3] Downloading {BGE_M3_REPO}/{repo_path} via {endpoint} ...",
                        file=sys.stderr,
                    )
                    if hf_hub_download is not None:
                        downloaded = hf_hub_download(
                            repo_id=BGE_M3_REPO,
                            filename=repo_path,
                            local_dir=str(staging_dir),
                            endpoint=endpoint,
                            force_download=force,
                        )
                        src = Path(downloaded)
                        tmp_dest = _new_atomic_tmp_path(dest)
                        try:
                            shutil.copy2(src, tmp_dest)
                            validate_model_artifact(
                                tmp_dest, kind=artifact_kind, min_bytes=min_bytes
                            )
                            os.replace(tmp_dest, dest)
                        except BaseException:
                            tmp_dest.unlink(missing_ok=True)
                            raise
                    else:
                        direct_url = f"{endpoint}/{BGE_M3_REPO}/resolve/main/{repo_path}"
                        download_url_atomic(
                            direct_url,
                            dest,
                            min_bytes=min_bytes,
                            kind=artifact_kind,
                        )

                    print(
                        f"[bge-m3] Saved {dest} ({dest.stat().st_size / (1024 * 1024):.2f} MiB)",
                        file=sys.stderr,
                    )
                    saved_paths.append(str(dest))
                    if on_file_done is not None:
                        on_file_done(local_name)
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
        shutil.rmtree(staging_dir, ignore_errors=True)

    return saved_paths


def download_models_bundle(
    models_dir: str | Path | None = None,
    *,
    only: str = "all",
    force: bool = False,
    emit_progress: Callable[[str, int, int], None] | None = None,
) -> dict[str, Any]:
    if only not in ("all", "bge-m3", "rapidocr"):
        raise ValueError(f"Unsupported model group '{only}'; expected 'all', 'bge-m3', or 'rapidocr'")

    target_dir = (
        Path(models_dir).expanduser().resolve()
        if models_dir is not None and str(models_dir).strip()
        else resolve_target_models_dir(None)
    )
    target_dir.mkdir(parents=True, exist_ok=True)

    total_files = 0
    if only in ("all", "rapidocr"):
        total_files += len(RAPIDOCR_MODELS)
    if only in ("all", "bge-m3"):
        total_files += len(BGE_M3_FILES)

    done_files = 0
    if emit_progress is not None:
        emit_progress("download_models", 0, max(1, total_files))

    def _step(_name: str) -> None:
        nonlocal done_files
        done_files += 1
        if emit_progress is not None:
            emit_progress("download_models", done_files, max(1, total_files))

    files: list[str] = []
    if only in ("all", "rapidocr"):
        files.extend(
            download_rapidocr_models(
                target_dir / "rapidocr", force=force, on_file_done=_step
            )
        )
    if only in ("all", "bge-m3"):
        files.extend(
            download_bge_m3_models(
                target_dir / "bge-m3", force=force, on_file_done=_step
            )
        )

    return {
        "models_dir": str(target_dir),
        "only": only,
        "bge_m3_ready": find_bge_m3_files(target_dir / "bge-m3") is not None,
        "rapidocr_ready": find_rapidocr_files(target_dir / "rapidocr") is not None,
        "files": files,
    }
