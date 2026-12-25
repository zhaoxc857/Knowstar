#!/usr/bin/env python3
"""Deterministic 5-Icon Desktop Generator & Verifier for 智星 · KnowStar.

Rasterizes `apps/desktop/public/logo.svg` at 2048x2048 RGBA (4x supersampling) via
the desktop package's Tauri CLI and downsamples via Pillow `Image.Resampling.LANCZOS` to
deterministically build the 5 active desktop icon assets configured in
`apps/desktop/src-tauri/tauri.conf.json`:
  - `32x32.png`
  - `128x128.png`
  - `128x128@2x.png` (256x256)
  - `icon.ico` (16/24/32/48/64/128/256 multi-frame Windows icon)
  - `icon.icns` (icp4..ic10 16..1024 macOS icon)

Usage:
    pnpm install --frozen-lockfile
    uv run --with pillow python scripts/generate_icons.py
    uv run --with pillow python scripts/generate_icons.py --verify
"""

from __future__ import annotations

import argparse
import io
import json
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

from PIL import Image

REPO_ROOT = Path(__file__).resolve().parents[1]
LOGO_SVG_PATH = REPO_ROOT / "apps" / "desktop" / "public" / "logo.svg"
TAURI_CONF_PATH = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "tauri.conf.json"
ICONS_DIR = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "icons"

SUPERSAMPLE_PX = 2048

DESKTOP_PNG_SPECS: list[tuple[str, int]] = [
    ("32x32.png", 32),
    ("128x128.png", 128),
    ("128x128@2x.png", 256),
]

ICO_FRAME_SIZES: list[int] = [16, 24, 32, 48, 64, 128, 256]

ICNS_CHUNKS: list[tuple[bytes, int]] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
]

EXPECTED_BINARY_ICON_COUNT = len(DESKTOP_PNG_SPECS) + 2  # + icon.ico + icon.icns


def _rasterize_svg(svg_path: Path, target_px: int = SUPERSAMPLE_PX) -> Image.Image:
    # The PDF renderer discarded SVG paint servers, turning gradients black.
    # Use the pinned desktop toolchain for generation. CI verification stays Node-free.
    desktop = REPO_ROOT / "apps" / "desktop"
    cli = desktop / "node_modules" / "@tauri-apps" / "cli" / "tauri.js"
    if not cli.is_file():
        raise FileNotFoundError("Run pnpm install --frozen-lockfile before generating icons")
    with tempfile.TemporaryDirectory(prefix="knowstar-icon-") as output:
        subprocess.run(
            ["node", str(cli), "icon", str(svg_path.resolve()), "--png", str(target_px), "--output", output],
            cwd=desktop,
            check=True,
        )
        with Image.open(Path(output) / f"{target_px}x{target_px}.png") as img:
            return img.convert("RGBA")


def _encode_png_bytes(img: Image.Image) -> bytes:
    buf = io.BytesIO()
    img.save(buf, format="PNG", compress_level=9)
    return buf.getvalue()


def _write_png(path: Path, img: Image.Image) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(_encode_png_bytes(img))


def _resize_lanczos(master: Image.Image, px: int) -> Image.Image:
    if master.size == (px, px):
        return master.copy()
    return master.resize((px, px), Image.Resampling.LANCZOS)


def _build_ico_bytes(master_rgba: Image.Image, sizes: list[int]) -> bytes:
    """Build deterministic multi-frame Windows .ico with 32-bit PNG payloads."""
    header = struct.pack("<HHH", 0, 1, len(sizes))
    png_payloads = [_encode_png_bytes(_resize_lanczos(master_rgba, sz)) for sz in sizes]

    entries: list[bytes] = []
    offset = 6 + 16 * len(sizes)
    for sz, payload in zip(sizes, png_payloads, strict=True):
        dim_byte = 0 if sz >= 256 else sz
        entry = struct.pack(
            "<BBBBHHII",
            dim_byte,  # width (0 == 256)
            dim_byte,  # height (0 == 256)
            0,  # color palette count
            0,  # reserved
            1,  # color planes
            32,  # bits per pixel
            len(payload),
            offset,
        )
        entries.append(entry)
        offset += len(payload)

    return header + b"".join(entries) + b"".join(png_payloads)


def _build_icns_bytes(master_rgba: Image.Image, chunks: list[tuple[bytes, int]]) -> bytes:
    """Build deterministic big-endian Apple .icns with icp4..ic10 PNG chunks."""
    body_parts: list[bytes] = []
    for ostype, px in chunks:
        png_bytes = _encode_png_bytes(_resize_lanczos(master_rgba, px))
        chunk_len = 8 + len(png_bytes)
        body_parts.append(struct.pack(">4sI", ostype, chunk_len) + png_bytes)

    body = b"".join(body_parts)
    total_len = 8 + len(body)
    return struct.pack(">4sI", b"icns", total_len) + body


def generate_all_icons(svg_path: Path = LOGO_SVG_PATH, icons_dir: Path = ICONS_DIR) -> int:
    if not svg_path.is_file():
        raise FileNotFoundError(f"Master SVG not found: {svg_path}")

    master_rgba = _rasterize_svg(svg_path)

    written = 0

    # 1. Desktop PNGs (3)
    for rel, px in DESKTOP_PNG_SPECS:
        _write_png(icons_dir / rel, _resize_lanczos(master_rgba, px))
        written += 1

    # 2. Windows multi-frame icon.ico (1)
    ico_path = icons_dir / "icon.ico"
    ico_path.parent.mkdir(parents=True, exist_ok=True)
    ico_path.write_bytes(_build_ico_bytes(master_rgba, ICO_FRAME_SIZES))
    written += 1

    # 3. macOS icon.icns (1)
    icns_path = icons_dir / "icon.icns"
    icns_path.write_bytes(_build_icns_bytes(master_rgba, ICNS_CHUNKS))
    written += 1

    if written != EXPECTED_BINARY_ICON_COUNT:
        raise RuntimeError(f"Expected {EXPECTED_BINARY_ICON_COUNT} desktop icons, wrote {written}")

    return written


def _verify_png(
    path: Path,
    expected_px: int,
    *,
    expected_mode: str | None = None,
    errors: list[str],
) -> None:
    if not path.is_file():
        errors.append(f"Missing PNG file: {path}")
        return
    if path.stat().st_size == 0:
        errors.append(f"Empty PNG file: {path}")
        return
    raw = path.read_bytes()
    if raw[:8] != b"\x89PNG\r\n\x1a\n":
        errors.append(f"Invalid PNG signature in {path}")
        return
    with Image.open(io.BytesIO(raw)) as img:
        if img.size != (expected_px, expected_px):
            errors.append(f"Dimension mismatch in {path}: expected {expected_px}x{expected_px}, got {img.size}")
        if expected_mode is not None and img.mode != expected_mode:
            errors.append(f"Color mode mismatch in {path}: expected {expected_mode}, got {img.mode}")
        if img.mode == "RGBA":
            if img.getpixel((0, 0))[3] or not img.getpixel((img.width // 2, img.height // 2))[3]:
                errors.append(f"Expected transparent corners and a filled center in {path}")
            # Reject a missing or blacked-out gradient even if file dimensions are correct.
            colors = img.getcolors(maxcolors=img.width * img.height) or []
            if not any(b > r + 50 and b > 130 and a > 200 for _count, (r, _g, b, a) in colors):
                errors.append(f"Missing violet emblem in {path}")


def _verify_ico(path: Path, expected_sizes: list[int], errors: list[str]) -> None:
    if not path.is_file():
        errors.append(f"Missing ICO file: {path}")
        return
    raw = path.read_bytes()
    if len(raw) < 22 or raw[:4] != b"\x00\x00\x01\x00":
        errors.append(f"Invalid ICO magic header in {path}")
        return
    _reserved, _ico_type, count = struct.unpack("<HHH", raw[:6])
    if count != len(expected_sizes):
        errors.append(f"ICO frame count mismatch in {path}: expected {len(expected_sizes)}, got {count}")
        return

    found_sizes: list[int] = []
    for idx in range(count):
        entry_off = 6 + idx * 16
        w_b, h_b, _pal, _rsv, _planes, _bpp, size_bytes, data_off = struct.unpack(
            "<BBBBHHII", raw[entry_off : entry_off + 16]
        )
        w = 256 if w_b == 0 else w_b
        h = 256 if h_b == 0 else h_b
        if w != h:
            errors.append(f"Non-square ICO frame #{idx} ({w}x{h}) in {path}")
        if data_off + size_bytes > len(raw):
            errors.append(f"Truncated ICO frame #{idx} in {path}")
            continue
        frame_bytes = raw[data_off : data_off + size_bytes]
        if frame_bytes[:8] == b"\x89PNG\r\n\x1a\n":
            with Image.open(io.BytesIO(frame_bytes)) as frame_img:
                if frame_img.size != (w, h):
                    errors.append(f"ICO PNG frame #{idx} size mismatch: entry={w}x{h}, png={frame_img.size}")
        found_sizes.append(w)

    if found_sizes != expected_sizes:
        errors.append(f"ICO frame sizes mismatch: expected {expected_sizes}, got {found_sizes}")


def _verify_icns(path: Path, expected_chunks: list[tuple[bytes, int]], errors: list[str]) -> None:
    if not path.is_file():
        errors.append(f"Missing ICNS file: {path}")
        return
    raw = path.read_bytes()
    if len(raw) < 16 or raw[:4] != b"icns":
        errors.append(f"Invalid ICNS magic header in {path}")
        return
    (declared_len,) = struct.unpack(">I", raw[4:8])
    if declared_len != len(raw):
        errors.append(f"ICNS length header mismatch in {path}: header={declared_len}, actual={len(raw)}")
        return

    offset = 8
    found_chunks: list[tuple[bytes, int]] = []
    while offset < len(raw):
        if offset + 8 > len(raw):
            errors.append(f"Truncated ICNS chunk header at offset {offset} in {path}")
            return
        ostype, chunk_len = struct.unpack(">4sI", raw[offset : offset + 8])
        if chunk_len < 8 or offset + chunk_len > len(raw):
            errors.append(f"Invalid ICNS chunk length {chunk_len} for {ostype!r} in {path}")
            return
        payload = raw[offset + 8 : offset + chunk_len]
        if payload[:8] != b"\x89PNG\r\n\x1a\n":
            errors.append(f"ICNS chunk {ostype!r} payload is not a valid PNG")
        else:
            with Image.open(io.BytesIO(payload)) as img:
                if img.width != img.height:
                    errors.append(f"Non-square ICNS chunk {ostype!r}: {img.size}")
                found_chunks.append((ostype, img.width))
        offset += chunk_len

    if found_chunks != expected_chunks:
        errors.append(f"ICNS chunks mismatch: expected {expected_chunks}, got {found_chunks}")


def _verify_tauri_conf_parity(icons_dir: Path, errors: list[str]) -> None:
    if not TAURI_CONF_PATH.is_file():
        return
    try:
        conf = json.loads(TAURI_CONF_PATH.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        errors.append(f"Failed reading {TAURI_CONF_PATH}: {exc}")
        return

    configured = {Path(rel).name for rel in conf.get("bundle", {}).get("icon", [])}
    expected = {rel for rel, _ in DESKTOP_PNG_SPECS} | {"icon.ico", "icon.icns"}
    if configured != expected:
        errors.append(
            f"tauri.conf.json bundle.icon mismatch: configured={sorted(configured)}, expected={sorted(expected)}"
        )

    if icons_dir.is_dir():
        on_disk = {p.relative_to(icons_dir).as_posix() for p in icons_dir.rglob("*") if p.is_file()}
        extra = sorted(on_disk - expected)
        if extra:
            errors.append(f"Unexpected unused icon files in {icons_dir}: {extra}")


def verify_all_icons(svg_path: Path = LOGO_SVG_PATH, icons_dir: Path = ICONS_DIR) -> list[str]:
    errors: list[str] = []
    if not svg_path.is_file():
        errors.append(f"Missing master SVG: {svg_path}")
    else:
        try:
            root = ET.fromstring(svg_path.read_text(encoding="utf-8"))
            if root.attrib.get("viewBox") != "0 0 512 512":
                errors.append(f"Master SVG viewBox must be '0 0 512 512', got {root.attrib.get('viewBox')!r}")
        except ET.ParseError as exc:
            errors.append(f"Invalid master SVG XML: {exc}")

    checked_binary = 0

    for rel, px in DESKTOP_PNG_SPECS:
        _verify_png(icons_dir / rel, px, expected_mode="RGBA", errors=errors)
        checked_binary += 1

    _verify_ico(icons_dir / "icon.ico", ICO_FRAME_SIZES, errors)
    checked_binary += 1

    _verify_icns(icons_dir / "icon.icns", ICNS_CHUNKS, errors)
    checked_binary += 1

    if icons_dir == ICONS_DIR:
        _verify_tauri_conf_parity(icons_dir, errors)

    if checked_binary != EXPECTED_BINARY_ICON_COUNT:
        errors.append(f"Internal audit count mismatch: checked {checked_binary} != {EXPECTED_BINARY_ICON_COUNT}")

    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministically generate or verify the 5 active KnowStar desktop icons."
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Verify existence, exact dimensions, headers, color modes, and tauri.conf.json parity.",
    )
    args = parser.parse_args(argv)

    if args.verify:
        errors = verify_all_icons()
        if errors:
            for err in errors:
                print(f"[FAIL] {err}", file=sys.stderr)
            return 1
        print(
            f"[OK] Verified all {EXPECTED_BINARY_ICON_COUNT} active desktop icons "
            f"(32x32/128x128/128x128@2x PNG + ICO + ICNS) against tauri.conf.json."
        )
        return 0

    count = generate_all_icons()
    errors = verify_all_icons()
    if errors:
        for err in errors:
            print(f"[FAIL] Post-generation check failed: {err}", file=sys.stderr)
        return 1

    print(
        f"[OK] Generated and verified {count} deterministic desktop icons "
        f"from {LOGO_SVG_PATH.relative_to(REPO_ROOT)} (2048x2048 4x Lanczos)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
