from __future__ import annotations

import os
import sys
from pathlib import Path


def get_sidecar_root() -> Path:
    return Path(__file__).resolve().parent.parent


def get_models_dir() -> Path:
    override = os.environ.get("KNOWSTAR_MODELS_DIR", "").strip()
    if override:
        return Path(override).expanduser().resolve()

    if getattr(sys, "frozen", False):
        exe_dir = Path(sys.executable).resolve().parent
        candidates = [
            exe_dir / "models",
            exe_dir.parent / "models",
        ]
        meipass = getattr(sys, "_MEIPASS", None)
        if meipass:
            candidates.append(Path(meipass) / "models")
        for candidate in candidates:
            if candidate.is_dir():
                return candidate
        return exe_dir / "models"

    return get_sidecar_root() / "models"


def get_bge_m3_dir() -> Path:
    models_dir = get_models_dir()
    for name in ("bge-m3", "bge-m3-int8"):
        candidate = models_dir / name
        if candidate.is_dir() and _find_first_onnx(candidate) is not None:
            return candidate
    for name in ("bge-m3", "bge-m3-int8"):
        candidate = models_dir / name
        if candidate.is_dir():
            return candidate
    return models_dir / "bge-m3"


def get_rapidocr_dir() -> Path:
    return get_models_dir() / "rapidocr"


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
    root = model_dir or get_bge_m3_dir()
    if not root.is_dir():
        return None
    onnx_path = _find_first_onnx(root)
    tokenizer_path = root / "tokenizer.json"
    if onnx_path is None or not tokenizer_path.is_file() or tokenizer_path.stat().st_size == 0:
        return None
    return onnx_path, tokenizer_path


def find_rapidocr_files(rapidocr_dir: Path | None = None) -> dict[str, Path] | None:
    explicit_override = bool(os.environ.get("KNOWSTAR_MODELS_DIR", "").strip())
    dirs_to_check: list[Path] = [rapidocr_dir or get_rapidocr_dir()]
    if rapidocr_dir is None and not explicit_override:
        try:
            import rapidocr  # noqa: PLC0415

            pkg_models = Path(rapidocr.__file__).resolve().parent / "models"
            if pkg_models.is_dir():
                dirs_to_check.append(pkg_models)
        except Exception:  # noqa: BLE001
            pass

    for directory in dirs_to_check:
        if not directory.is_dir():
            continue
        onnx_files = sorted(
            p for p in directory.glob("*.onnx") if p.is_file() and p.stat().st_size > 0
        )
        det = next((p for p in onnx_files if "det" in p.name.lower()), None)
        rec = next((p for p in onnx_files if "rec" in p.name.lower()), None)
        cls = next((p for p in onnx_files if "cls" in p.name.lower()), None)
        if det is not None and rec is not None:
            result: dict[str, Path] = {"det": det, "rec": rec}
            if cls is not None:
                result["cls"] = cls
            dict_file = next(
                (
                    p
                    for p in sorted(directory.glob("*.txt"))
                    if ("keys" in p.name.lower() or "dict" in p.name.lower())
                    and p.is_file()
                    and p.stat().st_size > 0
                ),
                None,
            )
            if dict_file is not None:
                result["dict"] = dict_file
            return result
    return None


def has_bge_m3_weights() -> bool:
    return find_bge_m3_files() is not None


def has_rapidocr_weights() -> bool:
    return find_rapidocr_files() is not None
