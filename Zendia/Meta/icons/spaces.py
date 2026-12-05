# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The icons people pick for a space (IconGuide.md, section 9).

A separate, more expressive set, drawn in the same filled and rounded style, and never used as interface icons: an
interface meaning is drawn in `interface.py` even when a space icon shows the same object.
"""

from __future__ import annotations

import interface as ui
from iconkit import F, H, Icon, L, P, S, polar
from shapes import bubble, head, play_shape

ICONS: list[Icon] = []
KEYWORDS: dict[str, str] = {}


def space(name: str, keywords: str):
    def register(draw):
        ICONS.append(Icon(name, draw, meaning=keywords))
        KEYWORDS[name] = keywords
        return draw

    return register


def mono(draw):
    """An interface drawing with its duotone layers drawn at full strength, for the space set."""

    def drawing(g):
        out = []
        for layer in draw(g):
            if layer.role == "secondary":
                layer.role = "primary"
            out.append(layer)
        return out

    return drawing


@space("briefcase", "briefcase work business office job")
def briefcase(g):
    return [
        L(g.rect(8.6, 3, 6.8, 5, 1.6)),
        P(g.rect(2.5, 6.5, 19, 14.5, 3.4)),
        L(g.line((2.5, 12.6), (21.5, 12.6)), "hole"),
    ]


@space("book", "book read docs study library")
def book(g):
    return ui.reader_mode(g)


@space("code", "code brackets dev programming developer")
def code(g):
    return ui.code(g)


@space("compass", "compass explore navigate discover")
def compass(g):
    # The needle runs almost to the rim, so it crosses the whole face as a needle does rather than sitting in the
    # middle as an almond (with the pivot inside it, an eye). The pivot is large enough to read as a hub; at 12px it
    # would only blur the needle, so it is left out there.
    k = 0.7071
    t, s = 7.6 * k, 3.0 * k  # half the needle's length, half its width
    needle = g.poly([(12 + t, 12 - t), (12 + s, 12 + s), (12 - t, 12 + t), (12 - s, 12 - s)], [0.4, 0.2, 0.4, 0.2])
    layers = [P(g.circle(12, 12, 9.6)), H(needle)]
    if g.size > 12:
        layers.append(P(g.circle(12, 12, 1.7)))
    return layers


@space("flame", "flame fire hot trending")
def flame(g):
    return [
        P(g.path("M12 2.4c.4 0 .7.2.9.5 1 1.8 2.6 3.2 4 4.8A8 8 0 0 1 12 21.6 7.6 7.6 0 0 1 4.4 14c0-2.4 1-4.4 2.6-6 .4-.4 1-.2 1.1.3.3 1.2.9 2.2 1.8 2.8.2-2.8 1-5.6 1.4-8.2.1-.3.4-.5.7-.5z")),
        H(g.path("M12 13.4c1.6 1.4 3.2 2.6 3.2 4.4a3.2 3.2 0 0 1-6.4 0c0-1.8 1.6-3 3.2-4.4z")),
    ]


@space("heart", "heart love favorite like")
def heart(g):
    return [P(g.path("M12 20.6c-.3 0-.5-.1-.7-.2C6.2 17 2.6 13.6 2.6 9.2A5.2 5.2 0 0 1 12 6.2a5.2 5.2 0 0 1 9.4 3c0 4.4-3.6 7.8-8.7 11.2-.2.1-.4.2-.7.2z"))]


@space("star", "star favorite top")
def star(g):
    return [P(ui._star(g, 12, 12.6, 10.2, 0.47))]


@space("rocket", "rocket launch startup space fast")
def rocket(g):
    body = g.path("M12 2.2c3.2 2 5 5.6 5 9.6v4.4c0 .5-.4 1-1 1H8c-.6 0-1-.5-1-1v-4.4c0-4 1.8-7.6 5-9.6z")
    return [
        P(body),
        H(g.circle(12, 9.6, 2.1)),
        P(g.path("M6.4 12.4v5.6l-2.4 1.2c-.5.2-1-.1-1-.6v-2.8c0-1.4.8-2.6 2-3.2z")),
        P(g.path("M17.6 12.4v5.6l2.4 1.2c.5.2 1-.1 1-.6v-2.8c0-1.4-.8-2.6-2-3.2z")),
        L(g.line((10.2, 20), (10.2, 21.6)) + g.line((13.8, 20), (13.8, 21.6))),
    ]


@space("terminal", "terminal shell console cli command")
def terminal(g):
    return [P(g.rect(2.5, 4, 19, 16, 3.5)), L(g.line((6.6, 9), (9.8, 12), (6.6, 15)) + g.line((11.8, 15.4), (17, 15.4)), "hole")]


@space("music", "music audio song sound")
def music(g):
    return ui.audio(g)


@space("globe", "globe web internet world")
def globe(g):
    return mono(ui.globe)(g)


@space("home", "home house personal")
def home(g):
    return ui.home(g)


@space("mail", "mail email inbox letter")
def mail(g):
    return ui.mail(g)


@space("palette", "palette art color design creative")
def palette(g):
    return ui.palette(g)


@space("camera", "camera photo picture photography")
def camera(g):
    return [
        P(g.path("M8.6 4.5h6.8c.6 0 1.2.3 1.5.8l.9 1.4h1.8A2.9 2.9 0 0 1 22.5 9.6v8.1a2.9 2.9 0 0 1-2.9 2.9H4.4a2.9 2.9 0 0 1-2.9-2.9V9.6a2.9 2.9 0 0 1 2.9-2.9h1.8l.9-1.4c.3-.5.9-.8 1.5-.8z")),
        H(g.circle(12, 13.2, 4.4)),
        P(g.circle(12, 13.2, 2.4)),
    ]


@space("bolt", "bolt lightning fast energy power")
def bolt(g):
    return [P(g.poly([(13.8, 2), (4.6, 13.6), (11.4, 13.6), (10.2, 22), (19.4, 10.4), (12.6, 10.4)], [0.8, 1, 0.6, 0.8, 1, 0.6]))]


@space("lightbulb", "lightbulb idea lamp inspiration")
def lightbulb(g):
    return [
        P(g.path("M12 2.4a7.2 7.2 0 0 1 4.4 12.9c-.6.5-1 1.2-1 2V17.6H8.6v-.3c0-.8-.4-1.5-1-2A7.2 7.2 0 0 1 12 2.4z")),
        L(g.line((9.2, 20.8), (14.8, 20.8))),
    ]


@space("hammer", "hammer build tool construct make")
def hammer(g):
    # The head, a rounded block across the handle's end, turned 45 degrees.
    cx, cy = 14.6, 8.4
    corners = []
    for dx, dy in ((-6.2, -2.4), (6.2, -2.4), (6.2, 2.4), (-6.2, 2.4)):
        # Rotate by -45 degrees.
        x = cx + (dx + dy) * 0.7071
        y = cy + (dy - dx) * 0.7071
        corners.append((x, y))
    return [L(g.line((4, 20), (13.2, 10.8)), weight=g.weight * 1.25), P(g.poly(corners, 1.4))]


@space("folder", "folder files directory group")
def folder(g):
    return mono(ui.folder)(g)


@space("airplane", "airplane travel flight trip")
def airplane(g):
    return [P(g.path("M10.6 2.8c0-.8.6-1.4 1.4-1.4s1.4.6 1.4 1.4v6.1l7.4 4.3c.4.2.6.6.6 1v1.1c0 .4-.4.7-.8.6l-7.2-2.1v4.3l2.1 1.6c.2.1.3.4.3.6v.9c0 .4-.4.6-.7.5L12 20.8l-3.1 1.1c-.3.1-.7-.1-.7-.5v-.9c0-.2.1-.5.3-.6l2.1-1.6v-4.3l-7.2 2.1c-.4.1-.8-.2-.8-.6V15c0-.4.2-.8.6-1l7.4-4.3z"))]


@space("bell", "bell alerts reminders")
def bell(g):
    return ui._bell(g)


@space("chat", "chat messages talk conversation")
def chat(g):
    return ui.chat(g)


@space("cloud", "cloud weather sky sync")
def cloud(g):
    return ui.cloud(g)


@space("eye", "eye watch view look")
def eye(g):
    return ui.glance(g)


@space("key", "key access passwords keys")
def key(g):
    return ui.key(g)


@space("layers", "layers stack design")
def layers(g):
    return mono(ui.spaces)(g)


@space("lock", "lock private secure safe")
def lock(g):
    return mono(ui.lock)(g)


@space("people", "people team friends family group")
def people(g):
    return [
        P(g.circle(8.6, 8, 3.6)),
        P(g.path("M2 19.4c.4-3.6 3.2-6 6.6-6s6.2 2.4 6.6 6c.1.6-.4 1.1-1 1.1H3c-.6 0-1.1-.5-1-1.1z")),
        F(g.circle(16.4, 9, 3)),
        F(g.path("M16.8 13.8c2.8.2 4.8 2.2 5.2 5.2.1.5-.3 1-.8 1h-3.6c-.2-2.4-1-4.4-2.4-5.8.5-.3 1-.4 1.6-.4z")),
    ]


@space("coffee", "coffee cafe break drink tea")
def coffee(g):
    return [
        P(g.path("M3.6 8.4h12.8v6.4a5.6 5.6 0 0 1-5.6 5.6H9.2a5.6 5.6 0 0 1-5.6-5.6z")),
        L(g.path("M16.4 10.4h1.4a2.6 2.6 0 0 1 0 5.2h-1.6")),
        L(g.path(_steam(7.2, 2.4) + _steam(12.6, 1.4))),
    ]


def _steam(x: float, top: float, bottom: float = 6.6, sway: float = 0.9) -> str:
    """A wisp of steam rising from (x, bottom) to (x, top) in one gentle wave. Two straight dashes of the same
    height read as a pair of eyes; wisps of different heights, waving, read as steam."""
    rise = bottom - top
    return f"M{x} {bottom}C{x + 2 * sway} {bottom - rise / 3} {x - 2 * sway} {bottom - 2 * rise / 3} {x} {top}"


@space("leaf", "leaf nature plant green eco garden")
def leaf(g):
    return [
        P(g.path("M20.4 3.2c.4 0 .7.3.7.7.2 9-3.8 15.2-11 15.2-1.6 0-3-.4-4.2-1.2C5 10.4 11 3.4 20.4 3.2z")),
        L(g.line((3.2, 21), (14, 9.8)), "front"),
    ]


@space("gamepad", "gamepad games play gaming controller")
def gamepad(g):
    body = g.path("M7.4 6h9.2a5 5 0 0 1 4.9 4.1l1 5.6a3 3 0 0 1-5.3 2.4L15.6 16H8.4l-1.6 2.1a3 3 0 0 1-5.3-2.4l1-5.6A5 5 0 0 1 7.4 6z")
    return [
        P(body),
        L(g.line((5.6, 11), (9.4, 11)) + g.line((7.5, 9.1), (7.5, 12.9)), "hole"),
        H(g.circle(15.2, 10, 1.2) + g.circle(17.4, 12.2, 1.2)),
    ]


@space("graduation", "graduation school learn education university")
def graduation(g):
    return [
        P(g.poly([(12, 3.6), (22.5, 8.8), (12, 14), (1.5, 8.8)], [1.2, 1.4, 1.2, 1.4])),
        F(g.path("M5.6 12.4 12 15.6l6.4-3.2v4.4c0 1.8-2.9 3.6-6.4 3.6s-6.4-1.8-6.4-3.6z")),
        L(g.line((21, 9.6), (21, 15))),
    ]


@space("cart", "cart shop shopping store buy")
def cart(g):
    return [
        P(g.path("M5.4 6h15.2c.7 0 1.2.7 1 1.3l-1.6 6.2c-.2.9-1 1.5-1.9 1.5H8.2z")),
        L(g.line((2, 3.2), (4.4, 3.2), (7.6, 16.2), (18.6, 16.2))),
        P(g.circle(9, 20, 1.8) + g.circle(17, 20, 1.8)),
    ]


@space("chart", "chart stats analytics graph data")
def chart(g):
    return [P(g.rect(3, 12, 4.6, 9, 1.6) + g.rect(9.7, 7, 4.6, 14, 1.6) + g.rect(16.4, 3, 4.6, 18, 1.6))]


@space("coin", "coin money finance bank budget")
def coin(g):
    return [
        P(g.circle(12, 12, 9.6)),
        L(g.path("M15 8.6c-.6-.9-1.7-1.4-3-1.4-1.8 0-3 .9-3 2.3 0 3.2 6.2 1.8 6.2 5 0 1.4-1.4 2.4-3.2 2.4-1.4 0-2.6-.6-3.2-1.6") + g.line((12, 5.2), (12, 6.6)) + g.line((12, 17.4), (12, 18.8)), "hole"),
    ]


@space("dumbbell", "dumbbell fitness gym health sport")
def dumbbell(g):
    return [
        P(g.rect(3.8, 6, 4.2, 12, 1.6) + g.rect(16, 6, 4.2, 12, 1.6)),
        P(g.rect(1.6, 9, 2.6, 6, 1) + g.rect(19.8, 9, 2.6, 6, 1)),
        L(g.line((8, 12), (16, 12))),
    ]


@space("paw", "paw pets animals dog cat")
def paw(g):
    return [
        P(g.path("M12 11.6c2.6 0 4.6 2.6 5.8 4.6.9 1.6-.1 3.8-2 3.8-1.4 0-2.4-.6-3.8-.6s-2.4.6-3.8.6c-1.9 0-2.9-2.2-2-3.8 1.2-2 3.2-4.6 5.8-4.6z")),
        P(g.ellipse(4.8, 10.8, 2, 2.4) + g.ellipse(19.2, 10.8, 2, 2.4) + g.ellipse(8.8, 5.6, 2, 2.6) + g.ellipse(15.2, 5.6, 2, 2.6)),
    ]


@space("flask", "flask science lab experiment test")
def flask(g):
    return [
        P(g.path("M9 2.6h6v1.6h-.6v4.6l5.4 9.2c.9 1.6-.2 3.4-2 3.4H6.2c-1.8 0-2.9-1.8-2-3.4l5.4-9.2V4.2H9z")),
        L(g.line((7.4, 14.6), (16.6, 14.6)), "hole"),
    ]


@space("pencil", "pencil write draft notes edit")
def pencil(g):
    return ui.edit(g)


@space("film", "film movies cinema video")
def film(g):
    holes = "".join(g.rect(x, y, 2, 1.8, 0.5, snap=False) for x in (4.6, 17.4) for y in (6, 11.1, 16.2))
    return [P(g.rect(2.5, 3, 19, 18, 3)), H(holes), H(g.rect(8.4, 5.6, 7.2, 12.8, 1.2, snap=False))]


@space("map-pin", "map pin place local travel")
def map_pin(g):
    return ui.location(g)


@space("gift", "gift present birthday")
def gift(g):
    return ui.whats_new(g)


@space("trophy", "trophy goal win award")
def trophy(g):
    return [
        P(g.path("M6.4 3h11.2v5.6a5.6 5.6 0 0 1-11.2 0z")),
        L(g.path("M6.4 5.4H4.6a2 2 0 0 0 0 4c.8 0 1.6.4 2.2 1M17.6 5.4h1.8a2 2 0 0 1 0 4c-.8 0-1.6.4-2.2 1")),
        L(g.line((12, 14.2), (12, 17.6))),
        P(g.rect(7.6, 18, 8.8, 3.2, 1.2)),
    ]


@space("moon", "moon night dark sleep")
def moon(g):
    return ui.dark(g)


@space("sun", "sun light day summer")
def sun(g):
    return ui.light(g)


@space("target", "target focus goal aim")
def target(g):
    return [P(g.circle(12, 12, 9.6)), H(g.circle(12, 12, 6.6)), P(g.circle(12, 12, 4.2)), H(g.circle(12, 12, 1.8))]


@space("puzzle", "puzzle pieces games")
def puzzle(g):
    return [P(ui._puzzle(g))]


@space("anchor", "anchor sea sailing port")
def anchor(g):
    return [
        L(g.circle(12, 5, 2.2)),
        L(g.line((12, 7.4), (12, 20.6)) + g.line((8, 11), (16, 11))),
        L(g.path("M4 13.6a8 7 0 0 0 16 0")),
    ]


@space("bug", "bug debug insect")
def bug(g):
    return [
        P(g.rect(6.5, 7.5, 11, 13.5, 5.5)),
        P(g.path("M8.6 7.2a3.4 3.4 0 0 1 6.8 0z")),
        L(g.line((12, 11), (12, 20)), "hole"),
        L(g.line((2.6, 12.6), (6.4, 12.6)) + g.line((17.6, 12.6), (21.4, 12.6)) + g.line((3.4, 19), (6.6, 17.2)) + g.line((20.6, 19), (17.4, 17.2)) + g.line((3.6, 6.6), (6.8, 8.6)) + g.line((20.4, 6.6), (17.2, 8.6))),
    ]


@space("feed", "feed rss news blog")
def feed(g):
    return [L(g.path("M4.5 11a8.5 8.5 0 0 1 8.5 8.5") + g.path("M4.5 4.5a15 15 0 0 1 15 15")), P(g.circle(5.6, 18.4, 2.2))]


@space("calendar", "calendar events plan schedule")
def calendar(g):
    return ui.schedule(g)


@space("shield", "shield privacy protect safe")
def shield(g):
    return [P(ui._shield(g))]


@space("flag", "flag goal country milestone")
def flag(g):
    return [
        L(g.line((5, 21.5), (5, 3.5))),
        P(g.path("M5 3.6c4-1.6 7 1.6 10.6.2.6-.2 1.2.2 1.2.8v8c0 .5-.3.9-.7 1.1-4 1.6-7.1-1.6-11.1 0z")),
    ]


@space("ticket", "ticket event pass")
def ticket(g):
    return [
        P(g.path("M4.2 5h15.6c.9 0 1.7.8 1.7 1.7v2.6a2.7 2.7 0 0 0 0 5.4v2.6c0 .9-.8 1.7-1.7 1.7H4.2c-.9 0-1.7-.8-1.7-1.7v-2.6a2.7 2.7 0 0 0 0-5.4V6.7C2.5 5.8 3.3 5 4.2 5z")),
        L(g.line((14.6, 7.4), (14.6, 8.6)) + g.line((14.6, 11.4), (14.6, 12.6)) + g.line((14.6, 15.4), (14.6, 16.6)), "hole"),
    ]


# Names spaces were given before the redesign (the Zen placeholders, the space set, and interface icons that were
# offered as space icons), and the space icon each shows now.
FORMER_NAMES = {
    # The old space set.
    "selectable/airplane": "airplane",
    "selectable/bell": "bell",
    "selectable/book": "book",
    "selectable/briefcase": "briefcase",
    "selectable/chat": "chat",
    "selectable/cloud": "cloud",
    "selectable/code": "code",
    "selectable/eye": "eye",
    "selectable/flame": "flame",
    "selectable/folder": "folder",
    "selectable/globe": "globe",
    "selectable/heart": "heart",
    "selectable/key": "key",
    "selectable/layers": "layers",
    "selectable/lock-closed": "lock",
    "selectable/logo-github": "code",
    "selectable/logo-rss": "feed",
    "selectable/mail": "mail",
    "selectable/music": "music",
    "selectable/people": "people",
    "selectable/rocket": "rocket",
    "selectable/star": "star",
    "selectable/terminal": "terminal",
    "selectable/warning": "flag",
    # Short names that resolved to the old space set.
    "lock-closed": "lock",
    "github": "code",
    "rss": "feed",
    "warning": "flag",
    "agents": "layers",
    "webchat": "globe",
    "accounts": "people",
    "vim": "terminal",
    # Interface icons the picker used to offer.
    "sparkles": "star",
    "bookmark": "star",
    "bookmark-hollow": "star",
    "bookmark-star-on-tray": "star",
    "brackets-curly": "code",
    "check": "target",
    "circle-bars-filter": "chart",
    "container-tab": "briefcase",
    "cookies-fill": "coin",
    "downloads": "folder",
    "duplicate-tab": "layers",
    "edit-copy": "layers",
    "edit-cut": "pencil",
    "edit-delete": "folder",
    "edit-paste": "pencil",
    "edit-theme": "palette",
    "essential-add": "star",
    "essential-remove": "star",
    "expand-sidebar": "layers",
    "extension": "puzzle",
    "extension-fill": "puzzle",
    "eyedropper": "palette",
    "face-sun": "sun",
    "fullscreen": "target",
    "heart-circle-fill": "heart",
    "help": "lightbulb",
    "history": "calendar",
    "info": "lightbulb",
    "library": "book",
    "library-downloads": "folder",
    "library-history": "calendar",
    "library-media": "film",
    "library-space-routing": "compass",
    "library-spaces": "layers",
    "link": "globe",
    "manage": "hammer",
    "media-play": "film",
    "media-pause": "music",
    "media-unmute": "music",
    "media-mute": "music",
    "microphone": "music",
    "microphone-fill": "music",
    "moon-stars": "moon",
    "move-cursor": "compass",
    "new-tab-image": "camera",
    "open": "globe",
    "page-portrait": "pencil",
    "paintbrush": "palette",
    "paintbrush-fill": "palette",
    "passwords": "key",
    "permissions": "shield",
    "permissions-fill": "shield",
    "pin": "map-pin",
    "popup": "layers",
    "print": "pencil",
    "private-window": "eye",
    "reader-mode": "book",
    "save": "folder",
    "screen": "terminal",
    "screenshot": "camera",
    "search-glass": "compass",
    "security": "lock",
    "settings": "hammer",
    "share": "rocket",
    "sliders": "hammer",
    "split": "layers",
    "translations": "globe",
    "compass": "compass",
}
