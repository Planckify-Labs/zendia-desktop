# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Generates Zendia's desktop application icons (scalable SVG + hicolor PNGs) from Zendia's own Voronoi Living
Emblem geometry (`Zendia/UI/Freya/src/ui/vim/mascot_data.rs`)."""

from __future__ import annotations

import re
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

ICON_SIZES: tuple[int, ...] = (16, 32, 48, 64, 128, 256, 512)

# Tokyo Night Moon palette matching `UI/Freya/src/ui/chrome/about.rs` (`about_ring_colors(ResolvedScheme::Dark)`).
RING_COLORS: tuple[str, ...] = (
    "#c3e88d",  # green
    "#fca7ea",  # pink
    "#c099ff",  # purple
    "#ffc777",  # amber
    "#82aaff",  # blue
    "#4fd6be",  # teal
)

BACKDROP_TOP = "#262b42"
BACKDROP_BOTTOM = "#161926"
SEAM_COLOR = "#1b1f30"


def _parse_polygon(source: str, const_name: str) -> list[tuple[float, float]]:
    pattern = re.compile(
        rf"const\s+{re.escape(const_name)}\s*:\s*&\[\[f32;\s*2\]\]\s*=\s*&\[(.*?)\];",
        re.DOTALL,
    )
    match = pattern.search(source)
    if not match:
        raise ValueError(f"Could not locate `{const_name}` polygon in mascot_data.rs")
    body = match.group(1)
    pts = [
        (float(x), float(y))
        for x, y in re.findall(r"\[\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*\]", body)
    ]
    if not pts:
        raise ValueError(f"Polygon `{const_name}` in mascot_data.rs had no points")
    return pts


def _parse_normal_eyes(source: str) -> list[tuple[float, float, float, float, float]]:
    pattern = re.compile(
        r"pub\s+const\s+DRAWING_N\s*:\s*MascotDrawing\s*=\s*MascotDrawing\s*\{.*?eyes:\s*\[\s*(\[.*?\])\s*\]\s*,",
        re.DOTALL,
    )
    match = pattern.search(source)
    if not match:
        raise ValueError("Could not locate `DRAWING_N` eyes in mascot_data.rs")
    eyes = [
        tuple(float(v) for v in grp)
        for grp in re.findall(
            r"\[\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*\]",
            match.group(1),
        )
    ]
    if len(eyes) != 2:
        raise ValueError(f"Expected 2 eyes in DRAWING_N, got {len(eyes)}")
    return eyes  # type: ignore[return-value]


def _points_attr(points: list[tuple[float, float]]) -> str:
    return " ".join(f"{x:.1f},{y:.1f}" for x, y in points)


def render_zendia_icon_svg(mascot_data_path: Path) -> str:
    """Renders Zendia's 1024x1024 scalable application icon SVG from `mascot_data.rs`."""
    source = mascot_data_path.read_text(encoding="utf-8")
    cells = [_parse_polygon(source, f"N_CELL_{i}") for i in range(6)]
    head = _parse_polygon(source, "N_HEAD")
    eyes = _parse_normal_eyes(source)

    parts: list[str] = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">',
        "  <defs>",
        '    <linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">',
        f'      <stop offset="0%" stop-color="{BACKDROP_TOP}"/>',
        f'      <stop offset="100%" stop-color="{BACKDROP_BOTTOM}"/>',
        "    </linearGradient>",
        '    <linearGradient id="rim" x1="0" y1="0" x2="0" y2="1">',
        '      <stop offset="0%" stop-color="#ffffff" stop-opacity="0.22"/>',
        '      <stop offset="50%" stop-color="#ffffff" stop-opacity="0.04"/>',
        '      <stop offset="100%" stop-color="#ffffff" stop-opacity="0.10"/>',
        "    </linearGradient>",
        "  </defs>",
        # App icon squircle plate with subtle Liquid Glass specular rim.
        '  <rect x="44" y="44" width="936" height="936" rx="224" fill="url(#bg)"/>',
        '  <rect x="52" y="52" width="920" height="920" rx="216" fill="none" stroke="url(#rim)" stroke-width="10"/>',
        # Scale and center the Living Emblem inside the squircle plate.
        '  <g transform="translate(102, 102) scale(0.80)">',
    ]

    for idx, poly in enumerate(cells):
        color = RING_COLORS[idx]
        parts.append(
            f'    <polygon points="{_points_attr(poly)}" fill="{color}" '
            f'stroke="{SEAM_COLOR}" stroke-width="24" stroke-linejoin="round"/>'
        )

    parts.append(
        f'    <polygon points="{_points_attr(head)}" fill="{RING_COLORS[0]}" '
        f'stroke="{SEAM_COLOR}" stroke-width="24" stroke-linejoin="round"/>'
    )

    for x0, y0, x1, y1, sw in eyes:
        parts.append(
            f'    <line x1="{x0:.1f}" y1="{y0:.1f}" x2="{x1:.1f}" y2="{y1:.1f}" '
            f'stroke="{SEAM_COLOR}" stroke-width="{sw:.1f}" stroke-linecap="round"/>'
        )

    parts.extend(
        [
            "  </g>",
            "</svg>",
            "",
        ]
    )
    return "\n".join(parts)


def rasterize_svg_to_png(svg_path: Path, png_path: Path, size: int) -> None:
    """Rasterizes `svg_path` to `size x size` PNG using `resvg`, `rsvg-convert`, or ImageMagick `magick`."""
    png_path.parent.mkdir(parents=True, exist_ok=True)
    if resvg := shutil.which("resvg"):
        subprocess.run([resvg, "-w", str(size), "-h", str(size), str(svg_path), str(png_path)], check=True)
        return
    if rsvg := shutil.which("rsvg-convert"):
        subprocess.run(
            [rsvg, "-w", str(size), "-h", str(size), "-o", str(png_path), str(svg_path)],
            check=True,
        )
        return
    if magick := shutil.which("magick"):
        subprocess.run(
            [magick, "-background", "none", "-resize", f"{size}x{size}", str(svg_path), str(png_path)],
            check=True,
        )
        return
    raise RuntimeError("No SVG rasterizer found (need one of: resvg, rsvg-convert, magick)")


def generate_app_icons(mascot_data_path: Path, hicolor_root: Path, icon_name: str = "zendia") -> dict[str, Path]:
    """Generates `scalable/apps/<icon_name>.svg` and `<size>x<size>/apps/<icon_name>.png` under `hicolor_root`."""
    svg_text = render_zendia_icon_svg(mascot_data_path)
    svg_path = hicolor_root / "scalable" / "apps" / f"{icon_name}.svg"
    svg_path.parent.mkdir(parents=True, exist_ok=True)
    svg_path.write_text(svg_text, encoding="utf-8")

    generated: dict[str, Path] = {"scalable": svg_path}
    for size in ICON_SIZES:
        png_path = hicolor_root / f"{size}x{size}" / "apps" / f"{icon_name}.png"
        rasterize_svg_to_png(svg_path, png_path, size)
        generated[str(size)] = png_path
    return generated


def write_ico_from_pngs(png_by_size: dict[int, Path], ico_path: Path) -> Path:
    """Packs PNG-encoded icon frames into a Windows `.ico` container (Vista+ standard format)."""
    entries: list[tuple[int, bytes]] = []
    for size in sorted(png_by_size):
        if size > 256:
            continue
        entries.append((size, png_by_size[size].read_bytes()))
    if not entries:
        raise ValueError("Need at least one <=256px PNG frame to build an .ico file")

    ico_path.parent.mkdir(parents=True, exist_ok=True)
    header = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    dir_chunks: list[bytes] = []
    img_chunks: list[bytes] = []
    for size, data in entries:
        dim = 0 if size == 256 else size
        dir_chunks.append(struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset))
        img_chunks.append(data)
        offset += len(data)
    ico_path.write_bytes(header + b"".join(dir_chunks) + b"".join(img_chunks))
    return ico_path


def generate_windows_ico(mascot_data_path: Path, ico_path: Path) -> Path | None:
    """Generates a multi-size Windows `.ico` from `mascot_data.rs`, or returns `None` if no SVG rasterizer exists."""
    if not mascot_data_path.is_file():
        return None
    if not any(shutil.which(tool) for tool in ("resvg", "rsvg-convert", "magick")):
        return None
    svg_text = render_zendia_icon_svg(mascot_data_path)
    with tempfile.TemporaryDirectory(prefix="zendia-ico-") as tmp:
        tmp_dir = Path(tmp)
        svg_path = tmp_dir / "zendia.svg"
        svg_path.write_text(svg_text, encoding="utf-8")
        pngs: dict[int, Path] = {}
        for size in (16, 32, 48, 64, 128, 256):
            png = tmp_dir / f"zendia-{size}.png"
            rasterize_svg_to_png(svg_path, png, size)
            pngs[size] = png
        return write_ico_from_pngs(pngs, ico_path)
