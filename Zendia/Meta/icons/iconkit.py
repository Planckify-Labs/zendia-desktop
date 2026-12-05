# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The geometry kit Zendia's icons are drawn with (Documentation/IconGuide.md).

Every icon is drawn in a 24-unit design space and written out once per size on that size's own pixel grid: 12, 16 and
20px (Small, Regular, Large) and 32px (Display). A drawing function receives a `Grid` and returns layers. Lines keep
the size's own weight (1.25, 1.5, 1.75 and 2.5px), not a scaled one, and gaps keep the size's minimum, so the same
drawing gets relatively heavier as it gets smaller, as optical sizes do.

Layers, in drawing order:

- `primary`: an area at full strength.
- `secondary`: an area that duotone draws faint. Mono draws it at full strength.
- `front`: an area or line parted from everything drawn before it by the size's gap.
- `cut`: a detail cut out of everything before it in mono; in duotone it is drawn at full strength (it sits on a
  secondary area).
- `hole`: always cut out.

Any layer can be a `line`: a centre line with round caps and joins, at the size's weight unless the layer sets its
own. Lines stay centre lines in the files, so code can draw them on and off.
"""

from __future__ import annotations

import math
import re
from dataclasses import dataclass, field

DESIGN = 24.0

# Size: (line weight px, smallest gap px).
SIZES = {
    12: (1.25, 1.0),
    16: (1.5, 1.0),
    20: (1.75, 1.25),
    32: (2.5, 2.0),
}

ROLES = ("primary", "secondary", "front", "cut", "hole")


def fmt(value: float) -> str:
    """A coordinate with at most three decimals and no trailing zeros."""
    text = f"{value:.3f}".rstrip("0").rstrip(".")
    if text in ("-0", ""):
        return "0"
    return text


@dataclass
class Layer:
    d: str
    role: str = "primary"
    line: bool = False
    # A line's weight in px, if not the size's own.
    weight: float | None = None
    # A name code can find the layer by, for animation.
    name: str | None = None

    def __post_init__(self) -> None:
        assert self.role in ROLES, self.role


@dataclass
class Grid:
    """One size's grid. Coordinates given to its methods are design units (0..24); paths come out in px."""

    size: int
    weight: float = field(init=False)
    gap: float = field(init=False)

    def __post_init__(self) -> None:
        self.weight, self.gap = SIZES[self.size]

    # -- Units -------------------------------------------------------------------------------------------------------

    @property
    def s(self) -> float:
        return self.size / DESIGN

    @property
    def small(self) -> bool:
        return self.size <= 12

    @property
    def display(self) -> bool:
        return self.size >= 32

    @property
    def w(self) -> float:
        """The line weight in design units."""
        return self.weight / self.s

    @property
    def g(self) -> float:
        """The gap in design units."""
        return self.gap / self.s

    @property
    def half(self) -> float:
        """Half the line weight in design units: how far a line's edge sits from its centre."""
        return self.w / 2

    def px(self, v: float) -> float:
        return v * self.s

    def snap(self, v: float) -> float:
        """A design-unit coordinate moved to the nearest whole pixel of this grid (for an area's straight edge)."""
        if self.display:
            return v
        return round(v * self.s) / self.s

    def snap_line(self, v: float) -> float:
        """A line's centre moved so its weight sits as squarely on the pixels as it can."""
        if self.display:
            return v
        px = v * self.s
        # A line of weight w is sharpest when its edges land on whole pixels: centre on k + w/2 mod 1.
        offset = (self.weight / 2) % 1.0
        return (round(px - offset) + offset) / self.s

    def p(self, x: float, y: float) -> str:
        return f"{fmt(x * self.s)} {fmt(y * self.s)}"

    # -- Areas -------------------------------------------------------------------------------------------------------

    def rect(self, x: float, y: float, w: float, h: float, r: float | tuple = 0.0, snap: bool = True) -> str:
        """A rectangle with rounded corners (one radius, or four: top-left, top-right, bottom-right, bottom-left)."""
        if snap:
            x0, y0 = self.snap(x), self.snap(y)
            x1, y1 = self.snap(x + w), self.snap(y + h)
        else:
            x0, y0, x1, y1 = x, y, x + w, y + h
        radii = r if isinstance(r, tuple) else (r, r, r, r)
        limit = min(x1 - x0, y1 - y0) / 2
        tl, tr, br, bl = (min(max(c, 0.0), limit) for c in radii)
        out = [f"M{self.p(x0 + tl, y0)}", f"H{fmt((x1 - tr) * self.s)}"]
        if tr:
            out.append(self._arc(tr, x1, y0 + tr))
        out.append(f"V{fmt((y1 - br) * self.s)}")
        if br:
            out.append(self._arc(br, x1 - br, y1))
        out.append(f"H{fmt((x0 + bl) * self.s)}")
        if bl:
            out.append(self._arc(bl, x0, y1 - bl))
        out.append(f"V{fmt((y0 + tl) * self.s)}")
        if tl:
            out.append(self._arc(tl, x0 + tl, y0))
        out.append("Z")
        return "".join(out)

    def _arc(self, r: float, x: float, y: float, sweep: int = 1, large: int = 0) -> str:
        return f"A{fmt(r * self.s)} {fmt(r * self.s)} 0 {large} {sweep} {self.p(x, y)}"

    def circle(self, cx: float, cy: float, r: float, clockwise: bool = True) -> str:
        sweep = 1 if clockwise else 0
        return (
            f"M{self.p(cx - r, cy)}"
            f"A{fmt(r * self.s)} {fmt(r * self.s)} 0 1 {sweep} {self.p(cx + r, cy)}"
            f"A{fmt(r * self.s)} {fmt(r * self.s)} 0 1 {sweep} {self.p(cx - r, cy)}Z"
        )

    def ellipse(self, cx: float, cy: float, rx: float, ry: float) -> str:
        return (
            f"M{self.p(cx - rx, cy)}"
            f"A{fmt(rx * self.s)} {fmt(ry * self.s)} 0 1 1 {self.p(cx + rx, cy)}"
            f"A{fmt(rx * self.s)} {fmt(ry * self.s)} 0 1 1 {self.p(cx - rx, cy)}Z"
        )

    def poly(self, points: list[tuple[float, float]], r: float | list[float] = 0.0) -> str:
        """A closed polygon whose corners are rounded with radius `r` (one for all, or one per corner)."""
        n = len(points)
        radii = r if isinstance(r, list) else [r] * n
        out: list[str] = []
        for i in range(n):
            prev, cur, nxt = points[i - 1], points[i], points[(i + 1) % n]
            radius = radii[i]
            if radius <= 0:
                out.append(f"{'M' if i == 0 else 'L'}{self.p(*cur)}")
                continue
            a, b, rad = _fillet(prev, cur, nxt, radius)
            out.append(f"{'M' if i == 0 else 'L'}{self.p(*a)}")
            sweep = 1 if _cross(prev, cur, nxt) > 0 else 0
            out.append(f"A{fmt(rad * self.s)} {fmt(rad * self.s)} 0 0 {sweep} {self.p(*b)}")
        out.append("Z")
        return "".join(out)

    def sector(self, cx: float, cy: float, r: float, a0: float, a1: float, inner: float = 0.0) -> str:
        """A pie slice (or a ring's slice, with `inner`) from angle a0 to a1, degrees clockwise from 12 o'clock."""
        p0 = _polar(cx, cy, r, a0)
        p1 = _polar(cx, cy, r, a1)
        large = 1 if (a1 - a0) % 360 > 180 else 0
        out = f"M{self.p(*p0)}A{fmt(r * self.s)} {fmt(r * self.s)} 0 {large} 1 {self.p(*p1)}"
        if inner > 0:
            q1 = _polar(cx, cy, inner, a1)
            q0 = _polar(cx, cy, inner, a0)
            out += f"L{self.p(*q1)}A{fmt(inner * self.s)} {fmt(inner * self.s)} 0 {large} 0 {self.p(*q0)}Z"
        else:
            out += f"L{self.p(cx, cy)}Z"
        return out

    # -- Lines -------------------------------------------------------------------------------------------------------

    def line(self, *points: tuple[float, float]) -> str:
        """An open polyline through `points` (drawn as a line layer, with round caps and joins)."""
        return "M" + "L".join(self.p(*point) for point in points)

    def arc(self, cx: float, cy: float, r: float, a0: float, a1: float) -> str:
        """An open arc from angle a0 to a1 (degrees clockwise from 12 o'clock; a1 > a0 draws clockwise)."""
        p0 = _polar(cx, cy, r, a0)
        p1 = _polar(cx, cy, r, a1)
        span = a1 - a0
        sweep = 1 if span > 0 else 0
        large = 1 if abs(span) > 180 else 0
        return f"M{self.p(*p0)}A{fmt(r * self.s)} {fmt(r * self.s)} 0 {large} {sweep} {self.p(*p1)}"

    def dot(self, x: float, y: float, r: float | None = None) -> str:
        """A round dot, by default as wide as a line and a bit (so it reads as a dot, not a speck)."""
        radius = r if r is not None else max(self.w * 0.75, 1.2)
        return self.circle(x, y, radius)

    # -- Raw paths ---------------------------------------------------------------------------------------------------

    def path(self, d: str) -> str:
        """SVG path data in design units, scaled to this grid."""
        return scale_path(d, self.s)


def _polar(cx: float, cy: float, r: float, degrees: float) -> tuple[float, float]:
    a = math.radians(degrees)
    return cx + r * math.sin(a), cy - r * math.cos(a)


def polar(cx: float, cy: float, r: float, degrees: float) -> tuple[float, float]:
    return _polar(cx, cy, r, degrees)


def _cross(a, b, c) -> float:
    return (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])


def _fillet(prev, cur, nxt, radius):
    """Where a corner's rounding starts and ends, and the radius that fits."""
    v1 = (prev[0] - cur[0], prev[1] - cur[1])
    v2 = (nxt[0] - cur[0], nxt[1] - cur[1])
    l1, l2 = math.hypot(*v1), math.hypot(*v2)
    u1 = (v1[0] / l1, v1[1] / l1)
    u2 = (v2[0] / l2, v2[1] / l2)
    cos = max(-1.0, min(1.0, u1[0] * u2[0] + u1[1] * u2[1]))
    angle = math.acos(cos)
    tangent = radius / math.tan(angle / 2) if angle > 1e-6 else 0
    limit = min(l1, l2) / 2
    if tangent > limit:
        tangent = limit
        radius = tangent * math.tan(angle / 2)
    a = (cur[0] + u1[0] * tangent, cur[1] + u1[1] * tangent)
    b = (cur[0] + u2[0] * tangent, cur[1] + u2[1] * tangent)
    return a, b, radius


_TOKEN = re.compile(r"[MmLlHhVvCcSsQqTtAaZz]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?")
_ARITY = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "T": 2, "A": 7, "Z": 0}


def scale_path(d: str, s: float) -> str:
    """Scales SVG path data by `s`, keeping arc flags and rotations as they are."""
    tokens = _TOKEN.findall(d)
    out: list[str] = []
    command = None
    i = 0
    while i < len(tokens):
        token = tokens[i]
        if token.isalpha():
            command = token
            out.append(token)
            i += 1
            if command.upper() == "Z":
                continue
        arity = _ARITY[command.upper()]
        values = [float(v) for v in tokens[i : i + arity]]
        i += arity
        if command.upper() == "A":
            rx, ry, rot, large, sweep, x, y = values
            scaled = [rx * s, ry * s, rot, large, sweep, x * s, y * s]
            out.append(" ".join(fmt(v) for v in scaled))
        else:
            out.append(" ".join(fmt(v * s) for v in values))
    return " ".join(out).replace(" -", "-")


@dataclass
class Icon:
    """A meaning and how it is drawn."""

    name: str
    draw: object
    # Whether a duotone variant is drawn (section 3): it needs a secondary layer.
    duotone: bool = False
    # What the meaning is, for the gallery and the meaning table.
    meaning: str = ""
    # The motion it plays (section 6), if any.
    motion: str = ""
    # Other names that mean exactly the same thing.
    aliases: tuple = ()

    def layers(self, size: int) -> list[Layer]:
        grid = Grid(size)
        layers = self.draw(grid)
        return [layer for layer in layers if layer is not None]


def svg(icon: Icon, size: int) -> str:
    """The icon at `size` as an SVG file that also renders correctly on its own (gaps and cuts are masks)."""
    grid = Grid(size)
    layers = icon.layers(size)
    defs: list[str] = []
    body = ""
    for index, layer in enumerate(layers):
        element = _element(layer, grid)
        if layer.role in ("primary", "secondary"):
            body += element
        elif layer.role == "front":
            mask = f"m{index}"
            defs.append(_mask(mask, layer, grid, grow=grid.gap, size=size))
            body = f'<g mask="url(#{mask})">{body}</g>{element}' if body else element
        else:  # cut, hole
            mask = f"m{index}"
            defs.append(_mask(mask, layer, grid, grow=0.0, size=size))
            body = f'<g mask="url(#{mask})">{body}</g>' if body else ""
            # The file keeps the layer (hidden) so the loader sees it.
            body += element.replace("<path ", '<path visibility="hidden" ', 1)
    attributes = (
        f'xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {size} {size}" '
        f'fill="currentColor" data-icon="{icon.name}" data-weight="{fmt(grid.weight)}" data-gap="{fmt(grid.gap)}"'
    )
    if icon.duotone:
        attributes += ' data-duotone="true"'
    head = f"<svg {attributes}>"
    if defs:
        head += "<defs>" + "".join(defs) + "</defs>"
    return head + body + "</svg>\n"


def _classes(layer: Layer) -> str:
    return layer.role + (" line" if layer.line else "")


def _element(layer: Layer, grid: Grid) -> str:
    extra = f' id="{layer.name}"' if layer.name else ""
    if layer.line:
        weight = layer.weight if layer.weight is not None else grid.weight
        return (
            f'<path class="{_classes(layer)}"{extra} d="{layer.d}" fill="none" stroke="currentColor" '
            f'stroke-width="{fmt(weight)}" stroke-linecap="round" stroke-linejoin="round"/>'
        )
    return f'<path class="{_classes(layer)}"{extra} d="{layer.d}"/>'


def _mask(name: str, layer: Layer, grid: Grid, grow: float, size: int) -> str:
    if layer.line:
        weight = (layer.weight if layer.weight is not None else grid.weight) + 2 * grow
        shape = (
            f'<path d="{layer.d}" fill="none" stroke="#000" stroke-width="{fmt(weight)}" '
            f'stroke-linecap="round" stroke-linejoin="round"/>'
        )
    elif grow > 0:
        shape = f'<path d="{layer.d}" fill="#000" stroke="#000" stroke-width="{fmt(2 * grow)}" stroke-linejoin="round"/>'
    else:
        shape = f'<path d="{layer.d}" fill="#000"/>'
    return (
        f'<mask id="{name}" maskUnits="userSpaceOnUse" x="0" y="0" width="{size}" height="{size}">'
        f'<rect width="{size}" height="{size}" fill="#fff"/>{shape}</mask>'
    )


# Shorthands for drawing functions.


def P(d: str, name: str | None = None) -> Layer:
    return Layer(d, "primary", name=name)


def S(d: str, name: str | None = None) -> Layer:
    return Layer(d, "secondary", name=name)


def F(d: str, name: str | None = None) -> Layer:
    return Layer(d, "front", name=name)


def C(d: str, name: str | None = None) -> Layer:
    return Layer(d, "cut", name=name)


def H(d: str, name: str | None = None) -> Layer:
    return Layer(d, "hole", name=name)


def L(d: str, role: str = "primary", weight: float | None = None, name: str | None = None) -> Layer:
    return Layer(d, role, line=True, weight=weight, name=name)
