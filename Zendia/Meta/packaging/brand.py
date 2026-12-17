#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Zendia's committed brand artwork in `Base/res/brand/`: the icon embedded in the Windows programs, shown by the windows and put in the macOS app,
and the Windows installer wizard's header and side panel.

The files are committed so that neither `cargo build` nor packaging needs an SVG rasterizer or a particular font.
Run this script again after changing the emblem. It needs `resvg` or `rsvg-convert`, ImageMagick, and JetBrains Mono
for the wordmark."""

from __future__ import annotations

import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ZENDIA_ROOT = Path(__file__).resolve().parents[2]
BRAND_DIR = ZENDIA_ROOT / "Base" / "res" / "brand"
MASCOT_DATA = ZENDIA_ROOT / "UI" / "Freya" / "src" / "ui" / "vim" / "mascot_data.rs"

ICON_SVG = BRAND_DIR / "zendia.svg"
ICON_ICO = BRAND_DIR / "zendia.ico"
ICON_ICNS = BRAND_DIR / "zendia.icns"
# The window icon X11 shows (`_NET_WM_ICON`).
ICON_PNG = BRAND_DIR / "zendia-128.png"
INSTALLER_BANNER = BRAND_DIR / "installer-banner.bmp"
INSTALLER_DIALOG = BRAND_DIR / "installer-dialog.bmp"

# Every size Windows asks for from 100% to 300% display scaling.
ICO_SIZES: tuple[int, ...] = (16, 20, 24, 32, 40, 48, 64, 128, 256)

# The PNG entries of a macOS icon: type code and pixel size (`ic11` to `ic14` are the Retina drawings).
ICNS_ENTRIES: tuple[tuple[bytes, int], ...] = (
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),
    (b"ic11", 32),
    (b"ic12", 64),
    (b"ic13", 256),
    (b"ic14", 512),
)

# Windows Installer's own bitmap sizes: the header across the top of most pages, and the whole-page picture of the
# first and last pages, whose text starts 180px from the left and is drawn in black.
BANNER_SIZE = (493, 58)
DIALOG_SIZE = (493, 312)
DIALOG_PANEL_WIDTH = 164

# `about_ring_colors(ResolvedScheme::Light)`, for the emblem on the header's white.
LIGHT_RING_COLORS: tuple[str, ...] = ("#476628", "#b0307f", "#7340cc", "#7a5c14", "#2160c4", "#0b7461")
WORDMARK_COLOR = "#c8d3f5"
WORDMARK_FONTS = "JetBrainsMono Nerd Font, JetBrains Mono, monospace"


def _emblem(x: float, y: float, size: float, **paint) -> str:
    from packaging.app_icon import emblem_bounds, render_emblem

    left, top, width, height = emblem_bounds(MASCOT_DATA)
    elements = "\n".join(render_emblem(MASCOT_DATA, **paint))
    return (
        f'<svg x="{x}" y="{y}" width="{size}" height="{size}" '
        f'viewBox="{left:.1f} {top:.1f} {width:.1f} {height:.1f}">\n{elements}\n</svg>'
    )


def _page(size: tuple[int, int], body: list[str]) -> str:
    width, height = size
    return "\n".join(
        [
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}">',
            f'<rect width="{width}" height="{height}" fill="#ffffff"/>',
            *body,
            "</svg>",
            "",
        ]
    )


def write_icns(png_by_size: dict[int, Path], output: Path) -> None:
    entries = b""
    for code, size in ICNS_ENTRIES:
        data = png_by_size[size].read_bytes()
        entries += code + struct.pack(">I", 8 + len(data)) + data
    output.write_bytes(b"icns" + struct.pack(">I", 8 + len(entries)) + entries)


def render_banner_svg() -> str:
    return _page(BANNER_SIZE, [_emblem(435, 4, 50, colors=LIGHT_RING_COLORS, seam="#ffffff")])


def render_dialog_svg() -> str:
    from packaging.app_icon import BACKDROP_BOTTOM, BACKDROP_TOP

    width, height = DIALOG_PANEL_WIDTH, DIALOG_SIZE[1]
    return _page(
        DIALOG_SIZE,
        [
            '<defs><linearGradient id="panel" x1="0" y1="0" x2="0" y2="1">',
            f'<stop offset="0%" stop-color="{BACKDROP_TOP}"/><stop offset="100%" stop-color="{BACKDROP_BOTTOM}"/>',
            "</linearGradient></defs>",
            # The emblem runs off the panel's top left corner, as on the old installer.
            f'<svg x="0" y="0" width="{width}" height="{height}" viewBox="0 0 {width} {height}">',
            f'<rect width="{width}" height="{height}" fill="url(#panel)"/>',
            _emblem(-34, -34, 176),
            f'<text x="14" y="294" font-family="{WORDMARK_FONTS}" font-weight="700" font-size="22" '
            f'fill="{WORDMARK_COLOR}">zendia</text>',
            "</svg>",
        ],
    )


def _rasterize(svg: str, size: tuple[int, int], output: Path) -> None:
    source = output.with_suffix(".svg")
    source.write_text(svg, encoding="utf-8")
    width, height = str(size[0]), str(size[1])
    if rsvg := shutil.which("rsvg-convert"):
        subprocess.run([rsvg, "-w", width, "-h", height, "-o", str(output), str(source)], check=True)
    elif resvg := shutil.which("resvg"):
        subprocess.run([resvg, "-w", width, "-h", height, str(source), str(output)], check=True)
    else:
        raise RuntimeError("Need `rsvg-convert` or `resvg`")


def main() -> int:
    from packaging.app_icon import render_zendia_icon_svg

    magick = shutil.which("magick")
    if not magick:
        raise RuntimeError("Need ImageMagick (`magick`)")
    BRAND_DIR.mkdir(parents=True, exist_ok=True)
    icon = render_zendia_icon_svg(MASCOT_DATA)
    ICON_SVG.write_text(icon, encoding="utf-8")

    # NB: `-strip` and the excluded chunks keep the output free of dates, so an unchanged drawing is an unchanged file.
    reproducible = ["-strip", "-define", "png:exclude-chunks=date,time"]
    with tempfile.TemporaryDirectory(prefix="zendia-brand-") as temporary:
        work = Path(temporary)
        frames = []
        for size in ICO_SIZES:
            frame = work / f"icon-{size}.png"
            _rasterize(icon, (size, size), frame)
            frames.append(str(frame))
        subprocess.run([magick, *frames, str(ICON_ICO)], check=True)

        mac_frames = {}
        for size in sorted({size for _, size in ICNS_ENTRIES}):
            frame = work / f"mac-{size}.png"
            _rasterize(icon, (size, size), frame)
            subprocess.run([magick, str(frame), *reproducible, f"PNG32:{frame}"], check=True)
            mac_frames[size] = frame
        write_icns(mac_frames, ICON_ICNS)

        window = work / "window.png"
        _rasterize(icon, (128, 128), window)
        subprocess.run([magick, str(window), *reproducible, f"PNG32:{ICON_PNG}"], check=True)

        for svg, size, output in (
            (render_banner_svg(), BANNER_SIZE, INSTALLER_BANNER),
            (render_dialog_svg(), DIALOG_SIZE, INSTALLER_DIALOG),
        ):
            page = work / f"{output.stem}.png"
            _rasterize(svg, size, page)
            # Windows Installer reads uncompressed 24-bit bitmaps.
            subprocess.run([magick, str(page), "-alpha", "off", "-type", "TrueColor", f"BMP3:{output}"], check=True)

    print(f"Wrote {BRAND_DIR}")
    return 0


if __name__ == "__main__":
    sys.path.insert(0, str(ZENDIA_ROOT / "Meta"))
    raise SystemExit(main())
