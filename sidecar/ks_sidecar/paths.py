from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import Any


def get_sidecar_root() -> Path:
    return Path(__file__).resolve().parent.parent


def get_models_search_paths() -> list[Path]:
    for key in ("KNOWSTAR_MODELS_DIR", "KS_MODELS_DIR"):
        override = os.environ.get(key, "").strip()
        if override:
            return [Path(override).expanduser().resolve()]

    if getattr(sys, "frozen", False):
        exe_dir = Path(sys.executable).resolve().parent
        candidates = [
            exe_dir / "models",
            exe_dir.parent / "models",
        ]
        meipass = getattr(sys, "_MEIPASS", None)
        if meipass:
            candidates.append(Path(meipass) / "models")

        if sys.platform == "win32":
            local_app_data = os.environ.get("LOCALAPPDATA", "").strip()
            app_data = os.environ.get("APPDATA", "").strip()
            if local_app_data:
                candidates.append(Path(local_app_data) / "KnowStar" / "models")
                candidates.append(Path(local_app_data) / "dev.knowstar.app" / "models")
            if app_data:
                candidates.append(Path(app_data) / "dev.knowstar.app" / "models")
                candidates.append(Path(app_data) / "KnowStar" / "models")
        elif sys.platform == "darwin":
            app_support = Path.home() / "Library" / "Application Support"
            candidates.append(app_support / "dev.knowstar.app" / "models")
            candidates.append(app_support / "KnowStar" / "models")
        else:
            xdg_raw = os.environ.get("XDG_DATA_HOME", "").strip()
            xdg_data = Path(xdg_raw) if xdg_raw else (Path.home() / ".local" / "share")
            candidates.append(xdg_data / "dev.knowstar.app" / "models")
            candidates.append(xdg_data / "KnowStar" / "models")

        deduped: list[Path] = []
        seen: set[Path] = set()
        for candidate in candidates:
            resolved = candidate.expanduser()
            if resolved not in seen:
                seen.add(resolved)
                deduped.append(resolved)
        return deduped

    return [get_sidecar_root() / "models"]


def get_models_dir() -> Path:
    files = find_bge_m3_files()
    if files is not None:
        # tokenizer.json is always at the model root, even with nested onnx/ layouts.
        return files[1].parent.parent
    candidates = get_models_search_paths()
    for candidate in candidates:
        if candidate.is_dir():
            return candidate
    return candidates[0]


def get_bge_m3_dir() -> Path:
    files = find_bge_m3_files()
    if files is not None:
        return files[1].parent
    for models_dir in get_models_search_paths():
        for name in ("bge-m3", "bge-m3-int8"):
            candidate = models_dir / name
            if candidate.is_dir() and _find_first_onnx(candidate) is not None:
                return candidate
    for models_dir in get_models_search_paths():
        for name in ("bge-m3", "bge-m3-int8"):
            candidate = models_dir / name
            if candidate.is_dir():
                return candidate
    return get_models_dir() / "bge-m3"


def _find_first_onnx(directory: Path) -> Path | None:
    rel_candidates = (
        "model_int8.onnx",
        "model_quantized.onnx",
        "model.onnx",
        "onnx/model_int8.onnx",
        "onnx/model_quantized.onnx",
        "onnx/model.onnx",
    )
    for rel in rel_candidates:
        p = directory / rel
        if p.is_file() and p.stat().st_size > 0:
            return p
    if directory.is_dir():
        for p in sorted(directory.glob("*.onnx")):
            if p.is_file() and p.stat().st_size > 0:
                return p
    return None


def find_bge_m3_files(model_dir: Path | None = None) -> tuple[Path, Path] | None:
    if model_dir is not None:
        if not model_dir.is_dir():
            return None
        onnx_path = _find_first_onnx(model_dir)
        tokenizer_path = model_dir / "tokenizer.json"
        if onnx_path is None or not tokenizer_path.is_file() or tokenizer_path.stat().st_size == 0:
            return None
        return onnx_path, tokenizer_path

    for models_dir in get_models_search_paths():
        for name in ("bge-m3", "bge-m3-int8"):
            root = models_dir / name
            if not root.is_dir():
                continue
            onnx_path = _find_first_onnx(root)
            tokenizer_path = root / "tokenizer.json"
            if onnx_path is not None and tokenizer_path.is_file() and tokenizer_path.stat().st_size > 0:
                return onnx_path, tokenizer_path
    return None


def has_bge_m3_weights() -> bool:
    return find_bge_m3_files() is not None


def format_searched_paths(subpath: str = "") -> str:
    paths = [p / subpath if subpath else p for p in get_models_search_paths()]
    return ", ".join(str(p) for p in paths)


def get_model_diagnostics() -> dict[str, Any]:
    return {
        "models_dir": str(get_models_dir()),
        "searched_paths": [str(p) for p in get_models_search_paths()],
        "bge_m3_ready": has_bge_m3_weights(),
        "rapidocr_ready": False,
        "reranker_ready": False,
    }
