# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Parts shared by many drawings: frames, arrowheads, badges, the slash, the shapes of common objects."""

from __future__ import annotations

import math

from iconkit import C, F, Grid, H, L, P, S, Layer, polar


def frame(g: Grid, x: float, y: float, w: float, h: float, r: float, role: str = "primary") -> list[Layer]:
    """A rounded rectangle drawn as a band as thick as a line: an area with the middle cut out."""
    x0, y0, x1, y1 = g.snap(x), g.snap(y), g.snap(x + w), g.snap(y + h)
    t = g.w
    outer = g.rect(x0, y0, x1 - x0, y1 - y0, r, snap=False)
    inner = g.rect(x0 + t, y0 + t, x1 - x0 - 2 * t, y1 - y0 - 2 * t, max(r - t, 0.6), snap=False)
    return [Layer(outer, role), H(inner)]


def head(g: Grid, tip: tuple[float, float], direction: float, length: float = 5.5) -> str:
    """An open arrowhead (a chevron) at `tip`, pointing `direction` degrees clockwise from up."""
    back = direction + 180
    a = polar(tip[0], tip[1], length, back - 45)
    b = polar(tip[0], tip[1], length, back + 45)
    return g.line(a, tip, b)


def arrow(g: Grid, start, end, length: float = 5.5) -> str:
    """A straight line from `start` to `end` with an open head at `end`."""
    direction = math.degrees(math.atan2(end[0] - start[0], -(end[1] - start[1])))
    return g.line(start, end) + head(g, end, direction, length)


def solid_head(g: Grid, tip, direction: float, size: float = 6.0) -> str:
    """A filled, rounded triangular arrowhead at `tip`."""
    back = direction + 180
    base = polar(tip[0], tip[1], size * 0.95, back)
    a = polar(base[0], base[1], size * 0.62, direction - 90)
    b = polar(base[0], base[1], size * 0.62, direction + 90)
    return g.poly([tip, a, b], r=0.9)


def arc_arrow(g: Grid, cx, cy, r, a0, a1, size: float = 6.2, role: str = "primary") -> list[Layer]:
    """An arc from a0 to a1 (degrees clockwise from up) ending in a filled head pointing along the arc."""
    clockwise = a1 > a0
    sign = 1 if clockwise else -1
    end = polar(cx, cy, r, a1)
    direction = a1 + 90 * sign
    ux, uy = math.sin(math.radians(direction)), -math.cos(math.radians(direction))
    nx, ny = -uy, ux
    tip = (end[0] + ux * size * 0.62, end[1] + uy * size * 0.62)
    base = (end[0] - ux * size * 0.38, end[1] - uy * size * 0.38)
    wing = size * 0.62
    a = (base[0] + nx * wing, base[1] + ny * wing)
    b = (base[0] - nx * wing, base[1] - ny * wing)
    # The line stops inside the head so its round cap doesn't poke out.
    trim = math.degrees(size * 0.2 / r) * sign
    return [L(g.arc(cx, cy, r, a0, a1 - trim), role), Layer(g.poly([tip, a, b], r=0.8), role)]


def badge(g: Grid, glyph: str, cx: float = 18.0, cy: float = 18.0, r: float = 5.5) -> list[Layer]:
    """The shared badge: a disc at the corner, parted from the icon by the gap, with a glyph cut out of it."""
    layers = [F(g.circle(cx, cy, r))]
    arm = r * 0.5
    weight = max(g.weight * 0.85, 1.0)
    if glyph == "plus":
        layers.append(L(g.line((cx - arm, cy), (cx + arm, cy)) + g.line((cx, cy - arm), (cx, cy + arm)), "hole", weight))
    elif glyph == "minus":
        layers.append(L(g.line((cx - arm, cy), (cx + arm, cy)), "hole", weight))
    elif glyph == "check":
        layers.append(L(g.line((cx - arm, cy + 0.2), (cx - arm * 0.25, cy + arm * 0.75), (cx + arm, cy - arm * 0.6)), "hole", weight))
    elif glyph == "close":
        d = arm * 0.8
        layers.append(L(g.line((cx - d, cy - d), (cx + d, cy + d)) + g.line((cx + d, cy - d), (cx - d, cy + d)), "hole", weight))
    elif glyph == "alert":
        layers.append(L(g.line((cx, cy - arm), (cx, cy + arm * 0.15)), "hole", weight))
        layers.append(H(g.dot(cx, cy + arm * 0.85, weight / g.s * 0.62)))
    elif glyph == "gear":
        layers.append(H(g.circle(cx, cy, r * 0.32)))
    elif glyph == "dot":
        pass
    else:
        raise ValueError(glyph)
    return layers


def gear(g: Grid, cx: float, cy: float, r: float, teeth: int = 8, depth: float | None = None, hole: float | None = None):
    """A cog: a disc with rounded teeth and a hole."""
    depth = depth if depth is not None else r * 0.24
    inner = r - depth
    points = []
    radii = []
    step = 360 / teeth
    half_tooth = step * 0.22
    for i in range(teeth):
        a = i * step
        for angle, radius in (
            (a - step / 2 + half_tooth * 0.6, inner),
            (a - half_tooth, r),
            (a + half_tooth, r),
            (a + step / 2 - half_tooth * 0.6, inner),
        ):
            points.append(polar(cx, cy, radius, angle))
            radii.append(0.55 if radius == r else 0.9)
    layers = [P(g.poly(points, radii))]
    hole = hole if hole is not None else r * 0.36
    layers.append(H(g.circle(cx, cy, hole)))
    return layers


def slash(g: Grid, start=(4.0, 3.5), end=(20.0, 20.5)) -> Layer:
    """The Slash variant's line: parted from the icon by the gap, so it reads at every size."""
    return L(g.line(start, end), "front", name="slash")


def slashed(draw):
    """Any drawing with the Slash variant added: unavailable or blocked."""

    def drawing(g: Grid):
        return [*draw(g), slash(g)]

    return drawing


def badged(draw, glyph: str):
    def drawing(g: Grid):
        return [*draw(g), *badge(g, glyph)]

    return drawing


def page_shape(g: Grid, x=5.0, y=2.5, w=14.0, h=19.0, fold=5.0, r=2.5) -> str:
    """A sheet of paper with its top-right corner folded."""
    x1, y1 = x + w, y + h
    return g.poly([(x, y), (x1 - fold, y), (x1, y + fold), (x1, y1), (x, y1)], [r, 0.8, 0.8, r, r])


def bubble(g: Grid, x=2.5, y=3.5, w=19.0, h=14.0, r=5.0, tail_x=7.0) -> str:
    """A speech bubble: a rounded rectangle with a tail at the bottom left."""
    x1, y1 = x + w, y + h
    return g.poly(
        [(x, y), (x1, y), (x1, y1), (tail_x + 4.5, y1), (tail_x - 0.5, y1 + 4.2), (tail_x, y1), (x, y1)],
        [r, r, r, 0.8, 0.9, 0.8, r],
    )


def speaker(g: Grid, x: float = 2.8) -> str:
    """A loudspeaker facing right, its back at `x`."""
    return g.poly(
        [(x, 9.0), (x + 3.6, 9.0), (x + 8.6, 4.6), (x + 8.6, 19.4), (x + 3.6, 15.0), (x, 15.0)],
        [1.4, 0.4, 1.0, 1.0, 0.4, 1.4],
    )


def play_shape(g: Grid, cx: float = 12.0, cy: float = 12.0, h: float = 15.0) -> str:
    """A play triangle, nudged right so it looks centred (its weight sits left of its box's middle)."""
    w = h * 0.88
    x0 = cx - w / 2 + w * 0.08
    r = min(2.0, h * 0.14)
    return g.poly([(x0, cy - h / 2), (x0 + w, cy), (x0, cy + h / 2)], [r, r, r])


def bot(g: Grid, cx: float = 12.0, cy: float = 12.75, w: float = 19.0, h: float = 12.5, smile: bool = True) -> list[Layer]:
    """The agent: a speech bubble with a face, so it says "talk to me". An antenna on top marks it as an agent rather
    than a person; the eyes (named, they look around while the agent works) and a smile are cut out."""
    x, y = cx - w / 2, cy - h / 2
    tail = x + w * 0.26
    eye = max(1.7, g.w * 0.8)
    spread = w * 0.21
    eye_h = 3.4 if smile else min(4.6, h * 0.36)
    eye_y = cy - 1.55 if smile else cy
    layers = [
        P(bubble(g, x, y, w, h, min(5.0, h * 0.4), tail)),
        L(g.line((cx, y - 1.0), (cx, y - 2.6)), "primary"),
        P(g.circle(cx, y - 3.3, 1.7)),
        H(g.rect(cx - spread - eye / 2, eye_y - eye_h / 2, eye, eye_h, eye / 2, snap=False), name="eyes"),
        H(g.rect(cx + spread - eye / 2, eye_y - eye_h / 2, eye, eye_h, eye / 2, snap=False), name="eyes"),
    ]
    if smile:
        layers.append(L(g.arc(cx, cy - 0.15, h * 0.21, 120, 240), "hole"))
    return layers
