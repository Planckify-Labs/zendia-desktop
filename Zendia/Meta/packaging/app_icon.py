# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Zendia's logo, and the desktop application icons made from it (scalable SVG and hicolor PNGs).

The logo is a warm disc settling into a leaning glass bowl. The bowl is Zendia's Liquid Glass. An SVG cannot bend
what lies behind a shape, so the part of the disc seen through the glass is the disc drawn again inside it, blurred
and saturated as `UI/Freya/src/ui/liquid_glass/optics.rs` does."""

from __future__ import annotations

import math
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

ICON_SIZES: tuple[int, ...] = (16, 32, 48, 64, 128, 256, 512)
# Icons up to this size use the small drawing: a bigger mark in stronger colours, without the shadow.
SMALL_ICON_SIZE = 32

# Tokyo Night Moon's amber, pink and purple (`UI/Freya/src/ui/theme/data.rs`).
AMBER = "#ffc777"
PINK = "#fca7ea"
PURPLE = "#c099ff"
PLATE_TOP = "#ffffff"
PLATE_BOTTOM = "#eef0f4"

# The mark's geometry, around the middle of the plate. A center is both its x and its y.
DISC_RADIUS = 162.0
DISC_CENTER = -79.0
BOWL_RADIUS = 276.0
BOWL_CORNER = 42.0
BOWL_CENTER = -35.0
MARK_SIZE = 482.0


def _number(value: float) -> str:
    return f"{value:.2f}".rstrip("0").rstrip(".")


def _half_disc_path(radius: float, corner: float) -> str:
    """A half disc left of `x = 0`, whose two corners on the cut are rounded."""
    corner_y = math.sqrt((radius - corner) ** 2 - corner**2)
    reach = radius / (radius - corner)
    cut, arc_x, arc_y = _number(corner_y), _number(-corner * reach), _number(corner_y * reach)
    corner_text, radius_text = _number(corner), _number(radius)
    return (
        f"M0 -{cut}A{corner_text} {corner_text} 0 0 0 {arc_x} -{arc_y}"
        f"A{radius_text} {radius_text} 0 0 0 {arc_x} {arc_y}A{corner_text} {corner_text} 0 0 0 0 {cut}Z"
    )


def _plate_path(half_size: float, radius: float) -> str:
    """A square around the origin whose sides ease into its round corners."""
    ease = radius * 1.28
    inset = radius * (1 - math.sqrt(0.5))
    lean = radius * 0.186
    corner = [
        (0.0, ease),
        (0.0, ease * 0.55),
        (inset - lean, inset + lean),
        (inset, inset),
        (inset + lean, inset - lean),
        (ease * 0.55, 0.0),
        (ease, 0.0),
    ]
    path = ""
    for index, (side_x, side_y) in enumerate(((1, 1), (-1, 1), (-1, -1), (1, -1))):
        points = [
            f"{_number(side_x * (x - half_size))} {_number(side_y * (y - half_size))}"
            for x, y in (corner if index % 2 == 0 else reversed(corner))
        ]
        path += f"{'L' if path else 'M'}{points[0]}C{' '.join(points[1:4])}C{' '.join(points[4:])}"
    return path + "Z"


def render_mark(*, small: bool = False) -> list[str]:
    """The disc and the bowl as SVG elements around the origin, drawn to sit on any background."""
    disc = f'cx="{_number(DISC_CENTER)}" cy="{_number(DISC_CENTER)}" r="{_number(DISC_RADIUS)}"'
    center = _number(BOWL_CENTER)
    glass = f'd="{_half_disc_path(BOWL_RADIUS, BOWL_CORNER)}" transform="translate({center} {center}) rotate(-135)"'
    everywhere = 'x="-512" y="-512" width="1024" height="1024"'
    # NB: Qt, which draws KDE's icons, has no `clip-path`, and cuts a masked blur off at its shape's own bounds. So this
    # uses masks only, and an invisible square widens the bounds of the ones around a blur.
    bounds = f'<rect {everywhere} fill="#fff" fill-opacity="0"/>'
    parts = [
        "<defs>",
        '  <linearGradient id="dawn" gradientUnits="userSpaceOnUse" x1="-279" y1="-319" x2="11" y2="11">',
        f'    <stop offset="0" stop-color="{AMBER}"/>',
        f'    <stop offset="0.5" stop-color="{PINK}"/>',
        f'    <stop offset="1" stop-color="{PURPLE}"/>',
        "  </linearGradient>",
        f'  <mask id="inside" maskUnits="userSpaceOnUse" {everywhere}><path {glass} fill="#fff"/></mask>',
        # The white edge lets the disc run a little under the glass, so no light seam shows between them.
        f'  <mask id="behind" maskUnits="userSpaceOnUse" {everywhere}><rect {everywhere} fill="#fff"/>'
        f'<path {glass} fill="#000" stroke="#fff" stroke-width="4"/></mask>',
        f'  <mask id="outside" maskUnits="userSpaceOnUse" {everywhere}><rect {everywhere} fill="#fff"/>'
        f'<path {glass} fill="#000"/></mask>',
        f'  <filter id="frost" filterUnits="userSpaceOnUse" {everywhere} color-interpolation-filters="sRGB">'
        '<feGaussianBlur stdDeviation="15"/><feColorMatrix type="saturate" values="1.5"/></filter>',
        f'  <filter id="soft" filterUnits="userSpaceOnUse" {everywhere}><feGaussianBlur stdDeviation="22"/></filter>',
        "</defs>",
        f'<g mask="url(#behind)"><circle {disc} fill="url(#dawn)"/></g>',
    ]
    if not small:
        parts.append(
            f'<g mask="url(#outside)">{bounds}<g transform="translate(0 18)" filter="url(#soft)" opacity="0.2">'
            f"<path {glass}/></g></g>"
        )
    parts += [
        f'<g mask="url(#inside)">{bounds}<circle {disc} fill="url(#dawn)" filter="url(#frost)"/></g>',
        f'<path {glass} fill="{PURPLE}" fill-opacity="{0.8 if small else 0.5}"/>',
    ]
    return parts


def render_zendia_icon_svg(*, small: bool = False) -> str:
    """Zendia's 1024x1024 application icon: the mark on a light plate."""
    plate = _plate_path(468, 211)
    scale = 1.5 if small else 1.136
    return "\n".join(
        [
            '<?xml version="1.0" encoding="UTF-8"?>',
            '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">',
            '<defs><linearGradient id="plate" x1="0" y1="0" x2="0" y2="1">'
            f'<stop offset="0" stop-color="{PLATE_TOP}"/><stop offset="1" stop-color="{PLATE_BOTTOM}"/>'
            "</linearGradient></defs>",
            '<g transform="translate(512 512)">',
            f'<path d="{plate}" fill="url(#plate)"/>',
            f'<g transform="scale({scale})">',
            *render_mark(small=small),
            "</g>",
            "</g>",
            "</svg>",
            "",
        ]
    )


def icon_svg_for_size(size: int) -> str:
    return render_zendia_icon_svg(small=size <= SMALL_ICON_SIZE)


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


def generate_app_icons(hicolor_root: Path, icon_name: str = "zendia") -> dict[str, Path]:
    """Generates `scalable/apps/<icon_name>.svg` and `<size>x<size>/apps/<icon_name>.png` under `hicolor_root`."""
    svg_path = hicolor_root / "scalable" / "apps" / f"{icon_name}.svg"
    svg_path.parent.mkdir(parents=True, exist_ok=True)
    svg_path.write_text(render_zendia_icon_svg(), encoding="utf-8")

    generated: dict[str, Path] = {"scalable": svg_path}
    with tempfile.TemporaryDirectory(prefix="zendia-icons-") as temporary:
        for size in ICON_SIZES:
            source = Path(temporary) / f"{size}.svg"
            source.write_text(icon_svg_for_size(size), encoding="utf-8")
            png_path = hicolor_root / f"{size}x{size}" / "apps" / f"{icon_name}.png"
            rasterize_svg_to_png(source, png_path, size)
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
