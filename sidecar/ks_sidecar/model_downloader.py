from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.parse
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

# Approximate byte weights used to compute smooth 0-100 overall download progress
# across both small RapidOCR/JSON files and the ~560 MiB bge-m3 INT8 ONNX weight.
MODEL_ESTIMATED_BYTES: dict[str, int] = {
    "ch_PP-OCRv4_det_mobile.onnx": 4_800_000,
    "ch_PP-OCRv4_rec_mobile.onnx": 11_000_000,
    "ch_ppocr_mobile_v2.0_cls_mobile.onnx": 600_000,
    "model_int8.onnx": 570_000_000,
    "tokenizer.json": 17_000_000,
    "tokenizer_config.json": 4_000,
    "config.json": 4_000,
    "special_tokens_map.json": 2_000,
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
_CONTENT_RANGE_RE = re.compile(r"^bytes\s+(\d+)-(\d+)/(\d+|\*)$", re.IGNORECASE)
_CHUNK_BYTES = 256 * 1024
_PROGRESS_INTERVAL_SEC = 0.35
_PROGRESS_MIN_DELTA_BYTES = 512 * 1024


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


def _partial_download_path(dest: Path) -> Path:
    dest.parent.mkdir(parents=True, exist_ok=True)
    return dest.parent / f".{dest.name}.part"


def _parse_int_header(headers: Any, key: str) -> int | None:
    raw = headers.get(key) if headers is not None else None
    if raw is None:
        return None
    try:
        val = int(str(raw).strip())
        return val if val >= 0 else None
    except ValueError:
        return None


def _parse_content_range(headers: Any) -> tuple[int, int, int | None] | None:
    raw = headers.get("Content-Range") if headers is not None else None
    if not raw:
        return None
    m = _CONTENT_RANGE_RE.match(str(raw).strip())
    if not m:
        return None
    start = int(m.group(1))
    end = int(m.group(2))
    total = None if m.group(3) == "*" else int(m.group(3))
    return start, end, total


def _urlopen_for_download(req: urllib.request.Request, *, timeout: float) -> Any:
    host = (urllib.parse.urlsplit(req.full_url).hostname or "").lower()
    if host in ("127.0.0.1", "localhost", "::1"):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        return opener.open(req, timeout=timeout)
    return urllib.request.urlopen(req, timeout=timeout)


def download_url_atomic(
    url: str,
    dest: Path,
    expected_sha256: str | None = None,
    *,
    min_bytes: int = 1,
    kind: str | None = None,
    resumable: bool = True,
    force: bool = False,
    timeout: float = 30.0,
    on_progress: Callable[[int, int | None], None] | None = None,
) -> None:
    """Download *url* into *dest* with HTTP Range resume, integrity validation, and atomic swap.

    When *resumable* is True, partial bytes are persisted in `.<dest.name>.part` so an
    interrupted transfer can resume via `Range: bytes=<offset>-`. Corrupt or invalid
    payloads (HTML error pages, LFS pointers, truncated JSON, SHA-256 mismatch) delete
    the `.part` file so subsequent mirror attempts start cleanly.
    """
    dest.parent.mkdir(parents=True, exist_ok=True)
    work_path = _partial_download_path(dest) if resumable else _new_atomic_tmp_path(dest)
    if force and work_path.exists():
        work_path.unlink(missing_ok=True)

    attempt = 0
    while attempt < 2:
        attempt += 1
        existing_bytes = work_path.stat().st_size if (resumable and work_path.is_file()) else 0
        headers = {"User-Agent": "knowstar-model-downloader/1.1"}
        if existing_bytes > 0:
            headers["Range"] = f"bytes={existing_bytes}-"

        req = urllib.request.Request(url, headers=headers)
        try:
            with _urlopen_for_download(req, timeout=timeout) as resp:
                status = getattr(resp, "status", None) or resp.getcode() or 200
                content_length = _parse_int_header(resp.headers, "Content-Length")
                content_range = _parse_content_range(resp.headers)

                append_mode = False
                written_bytes = 0
                total_bytes: int | None = content_length

                if status == 206 and existing_bytes > 0:
                    if content_range is not None and content_range[0] == existing_bytes:
                        append_mode = True
                        written_bytes = existing_bytes
                        if content_range[2] is not None:
                            total_bytes = content_range[2]
                        elif content_length is not None:
                            total_bytes = existing_bytes + content_length
                    else:
                        # Unexpected Content-Range start; discard partial file and retry from 0.
                        work_path.unlink(missing_ok=True)
                        if attempt < 2:
                            continue
                        raise OSError(f"Unexpected Content-Range header while resuming {dest.name}")
                else:
                    # Server returned 200 OK (no Range support) or fresh download.
                    append_mode = False
                    written_bytes = 0
                    total_bytes = content_length

                if on_progress is not None:
                    on_progress(written_bytes, total_bytes)

                last_emit_ts = time.monotonic()
                last_emit_bytes = written_bytes
                mode = "ab" if append_mode else "wb"
                with work_path.open(mode) as out:
                    while True:
                        chunk = resp.read(_CHUNK_BYTES)
                        if not chunk:
                            break
                        out.write(chunk)
                        written_bytes += len(chunk)
                        if on_progress is not None:
                            now = time.monotonic()
                            if (
                                now - last_emit_ts >= _PROGRESS_INTERVAL_SEC
                                or written_bytes - last_emit_bytes >= _PROGRESS_MIN_DELTA_BYTES
                            ):
                                on_progress(written_bytes, total_bytes)
                                last_emit_ts = now
                                last_emit_bytes = written_bytes

                if on_progress is not None:
                    on_progress(written_bytes, total_bytes)

                if total_bytes is not None and written_bytes < total_bytes:
                    raise OSError(
                        f"Incomplete download for {dest.name}: received {written_bytes}/{total_bytes} bytes"
                    )

            validate_model_artifact(
                work_path,
                kind=kind,
                min_bytes=min_bytes,
                expected_sha256=expected_sha256,
            )
            os.replace(work_path, dest)
            return
        except urllib.error.HTTPError as exc:
            if exc.code == 416 and existing_bytes > 0 and resumable:
                # Existing .part may already be complete (interrupted right before atomic swap)
                # or larger than the remote asset. Validate first; otherwise restart cleanly.
                try:
                    validate_model_artifact(
                        work_path,
                        kind=kind,
                        min_bytes=min_bytes,
                        expected_sha256=expected_sha256,
                    )
                    if on_progress is not None:
                        on_progress(existing_bytes, existing_bytes)
                    os.replace(work_path, dest)
                    return
                except ValueError:
                    work_path.unlink(missing_ok=True)
                    if attempt < 2:
                        continue
            if not resumable:
                work_path.unlink(missing_ok=True)
            raise
        except ValueError:
            # Validation failed (HTML error page, LFS pointer, SHA mismatch, invalid JSON):
            # delete corrupt partial file so the next mirror starts fresh.
            work_path.unlink(missing_ok=True)
            raise
        except BaseException:
            # Preserve .part for resumable downloads on transient network errors/timeouts;
            # always clean up non-resumable random temp files.
            if not resumable:
                work_path.unlink(missing_ok=True)
            raise


def _ordered_bge_endpoints() -> list[str]:
    env_ep = os.environ.get("HF_ENDPOINT", "").strip()
    raw_endpoints: list[str] = []
    if env_ep:
        raw_endpoints.append(env_ep)
    if os.environ.get("GITHUB_ACTIONS", "").lower() == "true":
        raw_endpoints.extend(["https://huggingface.co", "https://hf-mirror.com"])
    else:
        raw_endpoints.extend(["https://huggingface.co", "https://hf-mirror.com"])

    seen: set[str] = set()
    ordered: list[str] = []
    for ep in raw_endpoints:
        ep_norm = ep.rstrip("/")
        if ep_norm and ep_norm not in seen:
            seen.add(ep_norm)
            ordered.append(ep_norm)
    return ordered


def download_rapidocr_models(
    rapidocr_dir: Path,
    force: bool = False,
    *,
    on_file_done: Callable[[str], None] | None = None,
    on_file_progress: Callable[[str, int, int | None], None] | None = None,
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
        for idx, url in enumerate(candidates):
            try:
                print(f"[rapidocr] Downloading {filename} from {url} ...", file=sys.stderr)
                download_url_atomic(
                    str(url),
                    dest,
                    expected_sha256=expected_sha,
                    min_bytes=min_bytes,
                    kind="onnx",
                    resumable=True,
                    force=force and idx == 0,
                    on_progress=(
                        (lambda done_b, total_b, fn=filename: on_file_progress(fn, done_b, total_b))
                        if on_file_progress is not None
                        else None
                    ),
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
    on_file_progress: Callable[[str, int, int | None], None] | None = None,
) -> list[str]:
    bge_dir.mkdir(parents=True, exist_ok=True)
    ordered_endpoints = _ordered_bge_endpoints()
    saved_paths: list[str] = []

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
        for idx, endpoint in enumerate(ordered_endpoints):
            direct_url = f"{endpoint}/{BGE_M3_REPO}/resolve/main/{repo_path}"
            try:
                print(
                    f"[bge-m3] Downloading {BGE_M3_REPO}/{repo_path} via {endpoint} ...",
                    file=sys.stderr,
                )
                download_url_atomic(
                    direct_url,
                    dest,
                    min_bytes=min_bytes,
                    kind=artifact_kind,
                    resumable=True,
                    force=force and idx == 0,
                    on_progress=(
                        (lambda done_b, total_b, fn=local_name: on_file_progress(fn, done_b, total_b))
                        if on_file_progress is not None
                        else None
                    ),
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

    planned_files: list[str] = []
    if only in ("all", "rapidocr"):
        planned_files.extend(str(spec["filename"]) for spec in RAPIDOCR_MODELS)
    if only in ("all", "bge-m3"):
        planned_files.extend(local_name for _, local_name in BGE_M3_FILES)

    file_weights = {
        name: max(1, MODEL_ESTIMATED_BYTES.get(name, 1_000_000))
        for name in planned_files
    }
    total_weight = max(1, sum(file_weights.values()))
    completed_weight = 0
    last_emitted_pct = -1

    def _emit_pct(pct: int) -> None:
        nonlocal last_emitted_pct
        clamped = max(0, min(100, pct))
        if clamped < last_emitted_pct:
            clamped = last_emitted_pct
        if emit_progress is not None and clamped != last_emitted_pct:
            last_emitted_pct = clamped
            emit_progress("download_models", clamped, 100)

    _emit_pct(0)

    def _on_file_progress(name: str, done_bytes: int, total_bytes: int | None) -> None:
        weight = file_weights.get(name, 1_000_000)
        denom = total_bytes if (total_bytes is not None and total_bytes > 0) else weight
        frac = min(0.99, max(0.0, done_bytes / max(1, denom)))
        overall = (completed_weight + int(weight * frac)) * 100 // total_weight
        _emit_pct(min(99, overall))

    def _on_file_done(name: str) -> None:
        nonlocal completed_weight
        completed_weight += file_weights.get(name, 1_000_000)
        overall = completed_weight * 100 // total_weight
        _emit_pct(overall)

    files: list[str] = []
    if only in ("all", "rapidocr"):
        files.extend(
            download_rapidocr_models(
                target_dir / "rapidocr",
                force=force,
                on_file_done=_on_file_done,
                on_file_progress=_on_file_progress,
            )
        )
    if only in ("all", "bge-m3"):
        files.extend(
            download_bge_m3_models(
                target_dir / "bge-m3",
                force=force,
                on_file_done=_on_file_done,
                on_file_progress=_on_file_progress,
            )
        )

    _emit_pct(100)

    return {
        "models_dir": str(target_dir),
        "only": only,
        "bge_m3_ready": find_bge_m3_files(target_dir / "bge-m3") is not None,
        "rapidocr_ready": find_rapidocr_files(target_dir / "rapidocr") is not None,
        "files": files,
    }
