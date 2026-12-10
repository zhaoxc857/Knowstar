#!/usr/bin/env python3
"""Deterministic 50-Icon Multi-Platform Generator & Verifier for 智星 · KnowStar.

Rasterizes `apps/desktop/public/logo.svg` at 2048x2048 RGBA (4x supersampling) via
PyMuPDF (`pymupdf` / `fitz`) and downsamples via Pillow `Image.Resampling.LANCZOS` to
deterministically build all 50 raster/ICO/ICNS icon assets under
`apps/desktop/src-tauri/icons/` plus verify Android `#1E1B4B` XML alignment.

Usage:
    sidecar\\.venv\\Scripts\\python.exe scripts/generate_icons.py
    sidecar\\.venv\\Scripts\\python.exe scripts/generate_icons.py --verify
"""

from __future__ import annotations

import argparse
import io
import struct
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

from PIL import Image, ImageDraw

try:
    import pymupdf
except ImportError:  # pragma: no cover
    import fitz as pymupdf  # type: ignore[no-redef]

REPO_ROOT = Path(__file__).resolve().parents[1]
LOGO_SVG_PATH = REPO_ROOT / "apps" / "desktop" / "public" / "logo.svg"
ICONS_DIR = REPO_ROOT / "apps" / "desktop" / "src-tauri" / "icons"

SUPERSAMPLE_PX = 2048
BRAND_BG_HEX = "#1E1B4B"
BRAND_BG_RGB = (0x1E, 0x1B, 0x4B)
BRAND_BG_RGBA = (0x1E, 0x1B, 0x4B, 0xFF)

DESKTOP_PNG_SPECS: list[tuple[str, int]] = [
    ("32x32.png", 32),
    ("64x64.png", 64),
    ("128x128.png", 128),
    ("128x128@2x.png", 256),
    ("icon.png", 512),
]

WINDOWS_STORE_SPECS: list[tuple[str, int]] = [
    ("Square30x30Logo.png", 30),
    ("Square44x44Logo.png", 44),
    ("Square71x71Logo.png", 71),
    ("Square89x89Logo.png", 89),
    ("Square107x107Logo.png", 107),
    ("Square142x142Logo.png", 142),
    ("Square150x150Logo.png", 150),
    ("Square284x284Logo.png", 284),
    ("Square310x310Logo.png", 310),
    ("StoreLogo.png", 50),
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

IOS_ICON_SPECS: list[tuple[str, int]] = [
    ("ios/AppIcon-20x20@1x.png", 20),
    ("ios/AppIcon-20x20@2x.png", 40),
    ("ios/AppIcon-20x20@2x-1.png", 40),
    ("ios/AppIcon-20x20@3x.png", 60),
    ("ios/AppIcon-29x29@1x.png", 29),
    ("ios/AppIcon-29x29@2x.png", 58),
    ("ios/AppIcon-29x29@2x-1.png", 58),
    ("ios/AppIcon-29x29@3x.png", 87),
    ("ios/AppIcon-40x40@1x.png", 40),
    ("ios/AppIcon-40x40@2x.png", 80),
    ("ios/AppIcon-40x40@2x-1.png", 80),
    ("ios/AppIcon-40x40@3x.png", 120),
    ("ios/AppIcon-60x60@2x.png", 120),
    ("ios/AppIcon-60x60@3x.png", 180),
    ("ios/AppIcon-76x76@1x.png", 76),
    ("ios/AppIcon-76x76@2x.png", 152),
    ("ios/AppIcon-83.5x83.5@2x.png", 167),
    ("ios/AppIcon-512@2x.png", 1024),
]

# (density_dir, legacy_px, adaptive_foreground_px)
ANDROID_DENSITY_SPECS: list[tuple[str, int, int]] = [
    ("mipmap-mdpi", 48, 108),
    ("mipmap-hdpi", 72, 162),
    ("mipmap-xhdpi", 96, 216),
    ("mipmap-xxhdpi", 144, 324),
    ("mipmap-xxxhdpi", 192, 432),
]

EXPECTED_BINARY_ICON_COUNT = (
    len(DESKTOP_PNG_SPECS)
    + 1  # icon.ico
    + len(WINDOWS_STORE_SPECS)
    + 1  # icon.icns
    + len(IOS_ICON_SPECS)
    + len(ANDROID_DENSITY_SPECS) * 3
)


def _rasterize_svg_bytes(svg_bytes: bytes, target_px: int = SUPERSAMPLE_PX) -> Image.Image:
    with pymupdf.open(stream=svg_bytes, filetype="svg") as doc:
        page = doc[0]
        scale_x = target_px / float(page.rect.width)
        scale_y = target_px / float(page.rect.height)
        pix = page.get_pixmap(matrix=pymupdf.Matrix(scale_x, scale_y), alpha=True)
        if (pix.width, pix.height) != (target_px, target_px):
            img = Image.frombytes("RGBA", (pix.width, pix.height), pix.samples)
            return img.resize((target_px, target_px), Image.Resampling.LANCZOS)
        return Image.frombytes("RGBA", (pix.width, pix.height), pix.samples)


def _extract_foreground_only_svg(svg_bytes: bytes) -> bytes:
    """Strip the outer squircle shell group so Android adaptive foreground is pure emblem."""
    ET.register_namespace("", "http://www.w3.org/2000/svg")
    root = ET.fromstring(svg_bytes)
    for parent in root.iter():
        for child in list(parent):
            if child.attrib.get("id") == "ks-squircle-shell":
                parent.remove(child)
    return ET.tostring(root, encoding="utf-8", xml_declaration=False)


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


def _make_circular_icon(master_rgba: Image.Image, px: int) -> Image.Image:
    """Downsample RGBA icon and apply 4x supersampled anti-aliased circular alpha mask."""
    base = _resize_lanczos(master_rgba, px)
    mask_hi = Image.new("L", (px * 4, px * 4), 0)
    draw = ImageDraw.Draw(mask_hi)
    draw.ellipse((2, 2, px * 4 - 3, px * 4 - 3), fill=255)
    mask = mask_hi.resize((px, px), Image.Resampling.LANCZOS)

    r, g, b, a = base.split()
    combined_alpha = Image.composite(a, Image.new("L", (px, px), 0), mask)
    return Image.merge("RGBA", (r, g, b, combined_alpha))


def _make_adaptive_foreground(fg_master_rgba: Image.Image, canvas_px: int) -> Image.Image:
    """Center the transparent celestial emblem within Android's 66% adaptive safe zone."""
    safe_px = round(canvas_px * 0.66)
    emblem = _resize_lanczos(fg_master_rgba, safe_px)
    canvas = Image.new("RGBA", (canvas_px, canvas_px), (0, 0, 0, 0))
    margin = (canvas_px - safe_px) // 2
    canvas.alpha_composite(emblem, dest=(margin, margin))
    return canvas


def _ensure_android_xml_configs(icons_dir: Path) -> None:
    bg_xml_path = icons_dir / "android" / "values" / "ic_launcher_background.xml"
    bg_xml_path.parent.mkdir(parents=True, exist_ok=True)
    bg_xml_path.write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<resources>\n"
        f'  <color name="ic_launcher_background">{BRAND_BG_HEX}</color>\n'
        "</resources>\n",
        encoding="utf-8",
    )

    adaptive_xml_path = icons_dir / "android" / "mipmap-anydpi-v26" / "ic_launcher.xml"
    if not adaptive_xml_path.is_file():
        adaptive_xml_path.parent.mkdir(parents=True, exist_ok=True)
        adaptive_xml_path.write_text(
            '<?xml version="1.0" encoding="utf-8"?>\n'
            '<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">\n'
            '  <foreground android:drawable="@mipmap/ic_launcher_foreground"/>\n'
            '  <background android:drawable="@color/ic_launcher_background"/>\n'
            "</adaptive-icon>\n",
            encoding="utf-8",
        )


def generate_all_icons(svg_path: Path = LOGO_SVG_PATH, icons_dir: Path = ICONS_DIR) -> int:
    if not svg_path.is_file():
        raise FileNotFoundError(f"Master SVG not found: {svg_path}")

    svg_bytes = svg_path.read_bytes()
    master_rgba = _rasterize_svg_bytes(svg_bytes, SUPERSAMPLE_PX)

    # Composite opaque RGB master over #1E1B4B for iOS App Store icons (zero alpha allowed).
    opaque_backdrop = Image.new("RGBA", (SUPERSAMPLE_PX, SUPERSAMPLE_PX), BRAND_BG_RGBA)
    master_opaque_rgb = Image.alpha_composite(opaque_backdrop, master_rgba).convert("RGB")

    # Rasterize pure emblem without squircle shell for Android adaptive foregrounds.
    fg_svg_bytes = _extract_foreground_only_svg(svg_bytes)
    fg_master_rgba = _rasterize_svg_bytes(fg_svg_bytes, SUPERSAMPLE_PX)

    written = 0

    # 1. Desktop PNGs (5)
    for rel, px in DESKTOP_PNG_SPECS:
        _write_png(icons_dir / rel, _resize_lanczos(master_rgba, px))
        written += 1

    # 2. Windows multi-frame icon.ico (1)
    ico_path = icons_dir / "icon.ico"
    ico_path.write_bytes(_build_ico_bytes(master_rgba, ICO_FRAME_SIZES))
    written += 1

    # 3. Windows Store Tiles (10)
    for rel, px in WINDOWS_STORE_SPECS:
        _write_png(icons_dir / rel, _resize_lanczos(master_rgba, px))
        written += 1

    # 4. macOS icon.icns (1)
    icns_path = icons_dir / "icon.icns"
    icns_path.write_bytes(_build_icns_bytes(master_rgba, ICNS_CHUNKS))
    written += 1

    # 5. iOS AppIcons — opaque RGB composited over #1E1B4B (18)
    for rel, px in IOS_ICON_SPECS:
        _write_png(icons_dir / rel, _resize_lanczos(master_opaque_rgb, px))
        written += 1

    # 6. Android Mipmaps — square, circular round, and 66%-safe-zone foreground (15)
    for density_dir, legacy_px, fg_px in ANDROID_DENSITY_SPECS:
        base_dir = icons_dir / "android" / density_dir
        _write_png(base_dir / "ic_launcher.png", _resize_lanczos(master_rgba, legacy_px))
        _write_png(base_dir / "ic_launcher_round.png", _make_circular_icon(master_rgba, legacy_px))
        _write_png(
            base_dir / "ic_launcher_foreground.png",
            _make_adaptive_foreground(fg_master_rgba, fg_px),
        )
        written += 3

    _ensure_android_xml_configs(icons_dir)
    if written != EXPECTED_BINARY_ICON_COUNT:
        raise RuntimeError(f"Expected {EXPECTED_BINARY_ICON_COUNT} binary icons, wrote {written}")

    return written


def _verify_png(
    path: Path,
    expected_px: int,
    *,
    expected_mode: str | None = None,
    require_transparent_corner: bool = False,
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
        if require_transparent_corner:
            rgba = img.convert("RGBA")
            if rgba.getpixel((0, 0))[3] != 0:
                errors.append(f"Expected transparent corner pixel (0,0) in {path}, got {rgba.getpixel((0, 0))}")
            center = rgba.getpixel((expected_px // 2, expected_px // 2))
            if center[3] == 0:
                errors.append(f"Expected opaque center emblem pixel in {path}, got {center}")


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


def _verify_android_xmls(icons_dir: Path, errors: list[str]) -> None:
    bg_xml = icons_dir / "android" / "values" / "ic_launcher_background.xml"
    if not bg_xml.is_file():
        errors.append(f"Missing Android background XML: {bg_xml}")
    else:
        try:
            root = ET.fromstring(bg_xml.read_text(encoding="utf-8"))
            colors = {
                el.attrib.get("name"): (el.text or "").strip().upper()
                for el in root.findall("color")
            }
            if colors.get("ic_launcher_background") != BRAND_BG_HEX:
                errors.append(
                    f"Android ic_launcher_background must be {BRAND_BG_HEX}, got {colors.get('ic_launcher_background')!r}"
                )
        except ET.ParseError as exc:
            errors.append(f"Invalid XML in {bg_xml}: {exc}")

    adaptive_xml = icons_dir / "android" / "mipmap-anydpi-v26" / "ic_launcher.xml"
    if not adaptive_xml.is_file():
        errors.append(f"Missing Android adaptive launcher XML: {adaptive_xml}")
    else:
        try:
            xml_text = adaptive_xml.read_text(encoding="utf-8")
            ET.fromstring(xml_text)
            if "@mipmap/ic_launcher_foreground" not in xml_text or "@color/ic_launcher_background" not in xml_text:
                errors.append(f"Android adaptive XML missing foreground/background bindings: {adaptive_xml}")
        except ET.ParseError as exc:
            errors.append(f"Invalid XML in {adaptive_xml}: {exc}")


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

    for rel, px in WINDOWS_STORE_SPECS:
        _verify_png(icons_dir / rel, px, expected_mode="RGBA", errors=errors)
        checked_binary += 1

    _verify_icns(icons_dir / "icon.icns", ICNS_CHUNKS, errors)
    checked_binary += 1

    for rel, px in IOS_ICON_SPECS:
        _verify_png(icons_dir / rel, px, expected_mode="RGB", errors=errors)
        checked_binary += 1

    for density_dir, legacy_px, fg_px in ANDROID_DENSITY_SPECS:
        base_dir = icons_dir / "android" / density_dir
        _verify_png(base_dir / "ic_launcher.png", legacy_px, expected_mode="RGBA", errors=errors)
        _verify_png(
            base_dir / "ic_launcher_round.png",
            legacy_px,
            expected_mode="RGBA",
            require_transparent_corner=True,
            errors=errors,
        )
        _verify_png(
            base_dir / "ic_launcher_foreground.png",
            fg_px,
            expected_mode="RGBA",
            require_transparent_corner=True,
            errors=errors,
        )
        checked_binary += 3

    _verify_android_xmls(icons_dir, errors)

    if checked_binary != EXPECTED_BINARY_ICON_COUNT:
        errors.append(f"Internal audit count mismatch: checked {checked_binary} != {EXPECTED_BINARY_ICON_COUNT}")

    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministically generate or verify all 50 KnowStar multi-platform icons."
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Verify existence, exact dimensions, headers, and color modes without modifying files.",
    )
    args = parser.parse_args(argv)

    if args.verify:
        errors = verify_all_icons()
        if errors:
            for err in errors:
                print(f"[FAIL] {err}", file=sys.stderr)
            return 1
        print(
            f"[OK] Verified all {EXPECTED_BINARY_ICON_COUNT} binary icons "
            f"(Desktop/ICO/WinStore/ICNS/iOS RGB/Android) + 2 Android XML configs ({BRAND_BG_HEX})."
        )
        return 0

    count = generate_all_icons()
    errors = verify_all_icons()
    if errors:
        for err in errors:
            print(f"[FAIL] Post-generation check failed: {err}", file=sys.stderr)
        return 1

    print(
        f"[OK] Generated and verified {count} deterministic multi-platform icons "
        f"from {LOGO_SVG_PATH.relative_to(REPO_ROOT)} (2048x2048 4x Lanczos)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
