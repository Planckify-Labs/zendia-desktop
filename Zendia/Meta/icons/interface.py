# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Zendia's interface icons: one drawing per meaning (Documentation/IconGuide.md, sections 2 and 9).

Each entry names a meaning, not a picture. Drawings are filled and rounded, in a 24-unit design space; `Grid` writes
them at 12, 16, 20 and 32px with each size's own line weight and gap.
"""

from __future__ import annotations

from iconkit import C, F, H, Icon, L, P, S, polar
from shapes import (
    arc_arrow,
    arrow,
    badge,
    badged,
    bubble,
    corner_bubble,
    frame,
    gear,
    head,
    helmet,
    page_shape,
    play_shape,
    slash,
    slashed,
    small_helmet,
    solid_head,
    speaker,
    visor,
)

ICONS: list[Icon] = []


def icon(name: str, meaning: str, duotone: bool = False, motion: str = "", aliases: tuple = ()):
    def register(draw):
        ICONS.append(Icon(name, draw, duotone=duotone, meaning=meaning, motion=motion, aliases=aliases))
        return draw

    return register


# =====================================================================================================================
# Navigation


@icon("back", "Go back a page", aliases=("arrow-left",))
def back(g):
    return [L(g.line((19.5, 12), (5, 12)) + head(g, (4.5, 12), 270, 6.5))]


@icon("forward", "Go forward a page", aliases=("arrow-right",))
def forward(g):
    return [L(g.line((4.5, 12), (19, 12)) + head(g, (19.5, 12), 90, 6.5))]


@icon("arrow-up", "Move up, or to the top")
def arrow_up(g):
    return [L(g.line((12, 19.5), (12, 5)) + head(g, (12, 4.5), 0, 6.5))]


@icon("arrow-down", "Move down, or to the bottom")
def arrow_down(g):
    return [L(g.line((12, 4.5), (12, 19)) + head(g, (12, 19.5), 180, 6.5))]


@icon("reload", "Reload the page", motion="StateChange")
def reload(g):
    return arc_arrow(g, 12, 12.4, 7.6, 115, 400, size=6.6)


@icon("stop", "Stop: loading, generating or playing")
def stop(g):
    return [P(g.rect(5.5, 5.5, 13, 13, 3))]


@icon("home", "Go to the home page")
def home(g):
    body = g.poly([(12, 3), (21, 10.4), (21, 20.5), (3, 20.5), (3, 10.4)], [1.6, 1.8, 2.6, 2.6, 1.8])
    door_w = 5 if not g.small else 6
    return [P(body), H(g.rect(12 - door_w / 2, 14, door_w, 9, (2, 2, 0, 0)))]


@icon("chevron-down", "Show more; open a list", aliases=("expand",))
def chevron_down(g):
    return [L(g.line((6, 9.5), (12, 15.5), (18, 9.5)))]


@icon("chevron-up", "Show less; close a list", aliases=("collapse",))
def chevron_up(g):
    return [L(g.line((6, 14.5), (12, 8.5), (18, 14.5)))]


@icon("chevron-left", "Previous item")
def chevron_left(g):
    return [L(g.line((14.5, 6), (8.5, 12), (14.5, 18)))]


@icon("chevron-right", "Next item; go into")
def chevron_right(g):
    return [L(g.line((9.5, 6), (15.5, 12), (9.5, 18)))]


@icon("pop-out", "Move into its own tab or window", motion="Event")
def pop_out(g):
    box = g.rect(3, 7, 14, 14, 3.5)
    return [
        P(box),
        L(g.line((11, 13), (19.5, 4.5)) + g.line((13.5, 4.5), (19.5, 4.5), (19.5, 10.5)), "front", name="out"),
    ]


@icon("put-back", "Put it back where it came from")
def put_back(g):
    box = g.rect(3, 7, 14, 14, 3.5)
    tip = (10.5, 13.5)
    return [P(box), L(g.line((19.5, 4.5), tip) + g.line((10.5, 7.5), tip, (16.5, 13.5)), "front")]


# =====================================================================================================================
# Common actions


@icon("close", "Close or dismiss", aliases=("dismiss",))
def close(g):
    return [L(g.line((6, 6), (18, 18)) + g.line((18, 6), (6, 18)))]


@icon("add", "Add or create", aliases=("plus",))
def add(g):
    return [L(g.line((12, 4.5), (12, 19.5)) + g.line((4.5, 12), (19.5, 12)))]


@icon("remove", "Remove from a list")
def remove(g):
    return [L(g.line((4.5, 12), (19.5, 12)))]


@icon("check", "Done, chosen, or approve", aliases=("approve", "confirm"))
def check(g):
    return [L(g.line((4.5, 12.5), (9.5, 17.5), (19.5, 6.5)))]


@icon("more", "More actions", aliases=("more-horizontal",))
def more(g):
    r = max(1.9, g.w * 0.95)
    return [P(g.circle(5, 12, r) + g.circle(12, 12, r) + g.circle(19, 12, r))]


@icon("menu", "The application menu")
def menu(g):
    return [L(g.line((4, 6.5), (20, 6.5)) + g.line((4, 12), (20, 12)) + g.line((4, 17.5), (20, 17.5)))]


# =====================================================================================================================
# Windows, layouts and tabs


def _window_frame(g, x=2.5, y=4, w=19, h=16, r=3.5):
    return frame(g, x, y, w, h, r)


@icon("sidebar", "Show or hide the sidebar", motion="StateChange")
def sidebar(g):
    x0, y0, x1, y1 = g.snap(2.5), g.snap(4), g.snap(21.5), g.snap(20)
    t = g.w
    return [
        P(g.rect(x0, y0, x1 - x0, y1 - y0, 3.5, snap=False)),
        H(g.rect(10, y0 + t, x1 - t - 10, y1 - y0 - 2 * t, (1, 2, 2, 1), snap=False)),
    ]


@icon("panel-right", "A side panel on the right", aliases=("layout-slide", "sidebar-right"))
def panel_right(g):
    x0, y0, x1, y1 = g.snap(2.5), g.snap(4), g.snap(21.5), g.snap(20)
    t = g.w
    return [
        P(g.rect(x0, y0, x1 - x0, y1 - y0, 3.5, snap=False)),
        H(g.rect(x0 + t, y0 + t, 14 - x0 - t, y1 - y0 - 2 * t, (2, 1, 1, 2), snap=False)),
    ]


@icon("panel-left", "A side panel on the left")
def panel_left(g):
    x0, y0, x1, y1 = g.snap(2.5), g.snap(4), g.snap(21.5), g.snap(20)
    t = g.w
    return [
        P(g.rect(x0, y0, x1 - x0, y1 - y0, 3.5, snap=False)),
        H(g.rect(10, y0 + t, x1 - t - 10, y1 - y0 - 2 * t, (1, 2, 2, 1), snap=False)),
    ]


def _floating_card(g, side):
    t, gap, w = g.w, max(g.g, 1.4), 7.0
    x = 21.5 - t - gap - w if side == "right" else 2.5 + t + gap
    return P(g.rect(x, 4 + t + gap, w, 16 - 2 * (t + gap), 1.8))


@icon("float", "A panel floating over the page", aliases=("layout-float",))
def float_(g):
    return [*_window_frame(g), _floating_card(g, "right")]


@icon("float-left", "A panel floating over the page, on the left")
def float_left(g):
    return [*_window_frame(g), _floating_card(g, "left")]


def _beside(g, side):
    gap, mid = 2.0, 12.0
    page_w, panel_w = mid - gap / 2 - 2.5, 21.5 - mid - gap / 2
    if side == "right":
        return [*frame(g, 2.5, 4, page_w, 16, 3.0), P(g.rect(mid + gap / 2, 4, panel_w, 16, 3.0))]
    return [P(g.rect(2.5, 4, panel_w, 16, 3.0)), *frame(g, 2.5 + panel_w + gap, 4, page_w, 16, 3.0)]


@icon("panel-beside", "A panel beside the page, taking its own room")
def panel_beside(g):
    return _beside(g, "right")


@icon("panel-beside-left", "A panel beside the page, on the left, taking its own room")
def panel_beside_left(g):
    return _beside(g, "left")


@icon("swap-sides", "Move to the other side")
def swap_sides(g):
    top = g.line((4.5, 8), (18.5, 8)) + head(g, (19.5, 8), 90, 4.6)
    bottom = g.line((19.5, 16), (5.5, 16)) + head(g, (4.5, 16), 270, 4.6)
    return [L(top + bottom)]


@icon("split", "Split view: pages side by side", aliases=("layout-split",))
def split(g):
    return [
        P(g.rect(2.5, 4, 8.6, 16, (3.5, 1.4, 1.4, 3.5))),
        P(g.rect(12.9, 4, 8.6, 16, (1.4, 3.5, 3.5, 1.4))),
    ]


@icon("unsplit", "Undo a split view")
def unsplit(g):
    return [
        P(g.rect(2.5, 4, 19, 16, 3.5)),
        L(g.line((5.6, 9), (9, 12), (5.6, 15)) + g.line((18.4, 9), (15, 12), (18.4, 15)), "hole"),
    ]


@icon("fullscreen", "Enter full screen", motion="StateChange")
def fullscreen(g):
    return [
        L(
            g.line((4, 9.5), (4, 4), (9.5, 4))
            + g.line((14.5, 4), (20, 4), (20, 9.5))
            + g.line((20, 14.5), (20, 20), (14.5, 20))
            + g.line((9.5, 20), (4, 20), (4, 14.5))
        )
    ]


@icon("fullscreen-exit", "Leave full screen", motion="StateChange")
def fullscreen_exit(g):
    return [
        L(
            g.line((4, 9), (9, 9), (9, 4))
            + g.line((15, 4), (15, 9), (20, 9))
            + g.line((20, 15), (15, 15), (15, 20))
            + g.line((9, 20), (9, 15), (4, 15))
        )
    ]


@icon("window", "A new window")
def window(g):
    x0, y0, x1, y1 = g.snap(2.5), g.snap(4), g.snap(21.5), g.snap(20)
    t = g.w
    return [
        P(g.rect(x0, y0, x1 - x0, y1 - y0, 3.5, snap=False)),
        H(g.rect(x0 + t, g.snap(9), x1 - x0 - 2 * t, y1 - t - g.snap(9), (1, 1, 2, 2), snap=False)),
    ]


@icon("new-window", "Open a new window")
def new_window(g):
    return [*window(g), *badge(g, "plus", 18, 18, 5.2)]


@icon("quit", "Quit Zendia", aliases=("power",))
def quit_(g):
    # The power symbol: a ring open at the top, with the line through the gap.
    return [L(g.arc(12, 12.8, 8, 38, 322)), L(g.line((12, 2.8), (12, 11.2)))]


@icon("undo", "Undo")
def undo(g):
    # A hook turning back on itself, its head pointing left.
    return [L(g.path("M5 9h9.2a5.3 5.3 0 0 1 0 10.6H8.5") + head(g, (4.6, 9), 270, 4.4))]


@icon("redo", "Redo")
def redo(g):
    return [L(g.path("M19 9H9.8a5.3 5.3 0 0 0 0 10.6h5.7") + head(g, (19.4, 9), 90, 4.4))]


@icon("private-window", "A private window")
def private_window(g):
    # A mask: two lenses joined over the nose.
    mask = g.path(
        "M2.5 10.2C2.5 8.4 3.9 7 5.7 7h12.6c1.8 0 3.2 1.4 3.2 3.2v1.1c0 3.4-2.4 5.9-5.4 5.9-1.7 0-2.7-.8-3.4-2"
        "-.3-.6-.6-.9-.7-.9s-.4.3-.7.9c-.7 1.2-1.7 2-3.4 2-3 0-5.4-2.5-5.4-5.9z"
    )
    eye_w = 3.6 if not g.small else 4.2
    return [P(mask), H(g.ellipse(7.6, 11.4, eye_w / 2, 1.5) + g.ellipse(16.4, 11.4, eye_w / 2, 1.5))]


@icon("minimize", "Minimise the window")
def minimize(g):
    return [L(g.line((6, 12.5), (18, 12.5)))]


@icon("maximize", "Maximise the window")
def maximize(g):
    return [L(g.rect(6, 6, 12, 12, 2))]


@icon("restore", "Restore the window's size")
def restore(g):
    return [L(g.rect(5, 9, 10, 10, 2) + g.line((9, 5.8), (16, 5.8)) + g.arc(16, 8.8, 3, 0, 90) + g.line((19, 8.8), (19, 15)))]


def _tab_shape(g, x=4.5, y=5.0, w=15.0, h=11.5):
    # A browser tab: rounded on top, standing on the tab strip.
    return g.rect(x, y, w, h, (4, 4, 0.6, 0.6))


def _strip(g, x0=2.5, x1=21.5, y=19.5):
    return g.line((x0, y), (x1, y))


@icon("tab", "A tab")
def tab(g):
    return [P(_tab_shape(g)), L(_strip(g))]


@icon("tabs", "Several tabs", duotone=True)
def tabs(g):
    return [
        S(g.rect(6.5, 3, 15, 13.5, 3.2)),
        F(g.rect(2.5, 7.5, 15, 13.5, 3.2)),
        L(g.line((5.2, 11.4), (14.8, 11.4)), "cut"),
    ]


@icon("new-tab", "Open a new tab")
def new_tab(g):
    return [
        P(_tab_shape(g)),
        L(_strip(g)),
        L(g.line((12, 7.8), (12, 13.6)) + g.line((9.1, 10.7), (14.9, 10.7)), "hole"),
    ]


@icon("duplicate-tab", "Duplicate a tab")
def duplicate_tab(g):
    return [
        S(_tab_shape(g, 2.5, 3.0, 12.5, 10.0)),
        F(_tab_shape(g, 8.5, 7.5, 13.0, 9.0)),
        L(_strip(g)),
    ]


@icon("background-tab", "Open in a tab behind this one")
def background_tab(g):
    return [
        P(_tab_shape(g, 2.5, 7.5, 13.5, 9.0)),
        L(_strip(g)),
        L(g.line((18.4, 2.6), (18.4, 9.4)) + g.line((15.0, 6.0), (21.8, 6.0)), "front"),
    ]


@icon("background-tabs", "Background tabs floating behind the main window", duotone=True, motion="Event")
def background_tabs(g):
    # A tucked background card rising neatly behind a foreground browser card.
    bar_x0, bar_x1 = (6.8, 17.2) if g.small else (6.4, 17.6)
    return [
        S(g.rect(5.2, 2.6, 13.6, 8.6, 3.0), name="rise"),
        F(g.rect(2.4, 7.6, 19.2, 13.6, 3.8)),
        L(g.line((bar_x0, 12.2), (bar_x1, 12.2)), "hole"),
    ]


@icon("close-others", "Close the other tabs")
def close_others(g):
    return [
        P(_tab_shape(g, 2.5, 7.5, 13.5, 9.0)),
        L(_strip(g)),
        L(g.line((15.6, 3.2), (21.2, 8.8)) + g.line((21.2, 3.2), (15.6, 8.8)), "front"),
    ]


@icon("pin", "Pin", motion="StateChange")
def pin(g):
    body = g.path(
        "M8.6 3.2c0-.6.5-1.1 1.1-1.1h4.6c.6 0 1.1.5 1.1 1.1 0 .5-.3.9-.8 1.1l-.6.2.6 5.4c2.5 1 4 2.8 4.1 4.4 "
        "0 .6-.5 1.1-1.1 1.1H6.4c-.6 0-1.1-.5-1.1-1.1.1-1.6 1.6-3.4 4.1-4.4l.6-5.4-.6-.2c-.5-.2-.8-.6-.8-1.1z"
    )
    return [P(body), L(g.line((12, 16.5), (12, 21.5)))]


@icon("unpin", "Unpin", motion="StateChange")
def unpin(g):
    return [*pin(g), slash(g)]


@icon("essentials", "Essentials: the sites kept at the top of every space")
def essentials(g):
    return [
        P(g.rect(3, 3, 8, 8, 2.5) + g.rect(13, 3, 8, 8, 2.5) + g.rect(3, 13, 8, 8, 2.5) + g.rect(13, 13, 8, 8, 2.5))
    ]


@icon("add-to-essentials", "Add to Essentials", aliases=("essential-add",))
def add_to_essentials(g):
    return [P(g.rect(3, 3, 8, 8, 2.5) + g.rect(13, 3, 8, 8, 2.5) + g.rect(3, 13, 8, 8, 2.5)), *badge(g, "plus", 17, 17, 5.2)]


@icon("remove-from-essentials", "Remove from Essentials", aliases=("essential-remove",))
def remove_from_essentials(g):
    return [P(g.rect(3, 3, 8, 8, 2.5) + g.rect(13, 3, 8, 8, 2.5) + g.rect(3, 13, 8, 8, 2.5)), *badge(g, "minus", 17, 17, 5.2)]


@icon("drag", "Drag to rearrange", aliases=("drag-indicator",))
def drag(g):
    r = max(1.6, g.w * 0.8)
    dots = "".join(g.circle(x, y, r) for x in (9, 15) for y in (6, 12, 18))
    return [P(dots)]


@icon("move", "Move to another place")
def move(g):
    return [
        L(
            g.line((12, 4), (12, 20))
            + g.line((4, 12), (20, 12))
            + head(g, (12, 3.5), 0, 3.6)
            + head(g, (12, 20.5), 180, 3.6)
            + head(g, (3.5, 12), 270, 3.6)
            + head(g, (20.5, 12), 90, 3.6)
        )
    ]


# =====================================================================================================================
# Editing


@icon("copy", "Copy", motion="Confirmation", aliases=("edit-copy",))
def copy(g):
    return [P(g.rect(3, 3, 12, 13, 3)), F(g.rect(9, 8, 12, 13, 3))]


@icon("cut", "Cut", aliases=("edit-cut",))
def cut(g):
    r = 3.0
    return [
        L(g.line((8.6, 13.8), (18, 3.2)) + g.line((15.4, 13.8), (6, 3.2))),
        F(g.circle(6.5, 17.5, r) + g.circle(17.5, 17.5, r)),
        H(g.circle(6.5, 17.5, r - g.w) + g.circle(17.5, 17.5, r - g.w)),
    ]


@icon("paste", "Paste", aliases=("edit-paste",))
def paste(g):
    return [
        P(g.rect(4, 4.5, 16, 17.5, 3.5)),
        H(g.rect(8, 2.2, 8, 4.8, 2.4, snap=False)),
        P(g.rect(9.4, 3, 5.2, 2.6, 1.3, snap=False)),
        L(g.line((8.5, 12), (15.5, 12)) + g.line((8.5, 16.5), (13, 16.5)), "hole"),
    ]


@icon("delete", "Delete", aliases=("trash", "edit-delete"))
def delete(g):
    return [
        P(g.path("M5.2 8h13.6l-1 11.3a2.6 2.6 0 0 1-2.6 2.4H8.8a2.6 2.6 0 0 1-2.6-2.4z")),
        L(g.line((3.5, 5.4), (20.5, 5.4)) + g.line((9.5, 2.8), (14.5, 2.8))),
        L(g.line((10, 11.5), (10, 17.8)) + g.line((14, 11.5), (14, 17.8)), "hole"),
    ]


@icon("edit", "Edit or rename")
def edit(g):
    pencil = g.path("M15.6 3.6a2.4 2.4 0 0 1 3.4 0l1.4 1.4a2.4 2.4 0 0 1 0 3.4L9.2 19.6 3.6 20.4l.8-5.6z")
    return [P(pencil), L(g.line((13.4, 5.8), (18.2, 10.6)), "hole")]


@icon("save", "Save to disk")
def save(g):
    body = g.poly([(3, 3), (16.5, 3), (21, 7.5), (21, 21), (3, 21)], [3, 1.2, 1.2, 3, 3])
    return [P(body), H(g.rect(7.5, 5.4, 7.5, 3.6, 1.2, snap=False)), H(g.rect(6.5, 13, 11, 5.6, 1.6, snap=False))]


@icon("print", "Print")
def print_(g):
    return [
        P(g.rect(7, 2.5, 10, 4.5, (2, 2, 0, 0))),
        P(g.rect(2.5, 7.5, 19, 10, 3)),
        F(g.rect(7, 13, 10, 8.5, 1.6)),
    ]


@icon("share", "Share")
def share(g):
    return [
        P(g.path("M7.8 9.6H6.6A2.6 2.6 0 0 0 4 12.2v6.6a2.6 2.6 0 0 0 2.6 2.6h10.8a2.6 2.6 0 0 0 2.6-2.6v-6.6a2.6 2.6 0 0 0-2.6-2.6h-1.2z")),
        L(g.line((12, 14.5), (12, 3.5)) + head(g, (12, 3), 0, 4.6), "front"),
    ]


@icon("qr-code", "A QR code: the link to scan with a phone")
def qr_code(g):
    finders = g.rect(4, 4, 6, 6, 1.6) + g.rect(14, 4, 6, 6, 1.6) + g.rect(4, 14, 6, 6, 1.6)
    eyes = g.rect(6, 6, 2, 2, 0.5) + g.rect(16, 6, 2, 2, 0.5) + g.rect(6, 16, 2, 2, 0.5)
    modules = g.rect(14, 14, 2.6, 2.6, 0.6) + g.rect(17.4, 17.4, 2.6, 2.6, 0.6) + g.rect(14, 18, 2, 2, 0.5) + g.rect(18, 14, 2, 2, 0.5)
    return [L(finders), P(eyes), P(modules)]


@icon("link", "A link; copy its address")
def link(g):
    return [
        L(g.path("M10.6 13.4a4 4 0 0 0 5.6 0l3.2-3.2a4 4 0 0 0-5.6-5.6l-1 1")),
        L(g.path("M13.4 10.6a4 4 0 0 0-5.6 0l-3.2 3.2a4 4 0 0 0 5.6 5.6l1-1")),
    ]


@icon("search", "Search", aliases=("search-glass", "find"))
def search(g):
    return [L(g.circle(10.5, 10.5, 6.5)), L(g.line((15.4, 15.4), (20.2, 20.2)))]


@icon("find-in-page", "Find in this page", aliases=("search-page",))
def find_in_page(g):
    cx, cy, r = 14.2, 14.2, 4.1
    return [
        P(page_shape(g, 3.0, 2.5, 13.5, 18.5, fold=4.5)),
        H(g.circle(cx, cy, r + g.half + g.g)),
        L(g.circle(cx, cy, r)),
        L(g.line((17.2, 17.2), (20.6, 20.6))),
    ]


@icon("zoom-in", "Zoom in")
def zoom_in(g):
    return [*search(g), L(g.line((10.5, 7.6), (10.5, 13.4)) + g.line((7.6, 10.5), (13.4, 10.5)))]


@icon("zoom-out", "Zoom out")
def zoom_out(g):
    return [*search(g), L(g.line((7.6, 10.5), (13.4, 10.5)))]


# =====================================================================================================================
# Pages, places and content


@icon("document", "A file or a page", duotone=True, aliases=("page", "page-portrait", "file"))
def document(g):
    return [S(page_shape(g)), L(g.line((8.6, 12.5), (15.4, 12.5)) + g.line((8.6, 16.5), (13.2, 16.5)), "cut")]


@icon("globe", "A website", duotone=True)
def globe(g):
    r = 9.2
    return [
        S(g.circle(12, 12, r)),
        L(g.ellipse(12, 12, 3.9, r - 0.1), "cut"),
        L(g.line((3.3, 9), (20.7, 9)) + g.line((3.3, 15), (20.7, 15)), "cut"),
    ]


@icon("forget-site", "Forget everything about a site")
def forget_site(g):
    return [*globe(g), slash(g)]


@icon("bookmark", "Bookmark this page", motion="StateChange")
def bookmark(g):
    return [P(_ribbon(g))]


def _ribbon(g):
    return g.path("M5.5 5.2A2.7 2.7 0 0 1 8.2 2.5h7.6a2.7 2.7 0 0 1 2.7 2.7v15.3c0 .9-1 1.4-1.7.9L12 17.7l-4.8 3.7c-.7.5-1.7 0-1.7-.9z")


def _star(g, cx, cy, r, inner=0.46):
    points = []
    for i in range(10):
        radius = r if i % 2 == 0 else r * inner
        points.append(polar(cx, cy, radius, i * 36))
    return g.poly(points, [0.7 if i % 2 == 0 else 0.3 for i in range(10)])


@icon("bookmarked", "This page is bookmarked", duotone=True, motion="StateChange")
def bookmarked(g):
    return [S(_ribbon(g)), C(_star(g, 12, 9.6, 4.6 if not g.small else 5.0), name="star")]


@icon("bookmarks-toolbar", "The bookmarks toolbar", aliases=("bookmark-star-on-tray",))
def bookmarks_toolbar(g):
    return [P(_star(g, 12, 9.2, 7.2)), L(g.line((3.5, 20), (20.5, 20)))]


@icon("bookmarks-menu", "The bookmarks menu")
def bookmarks_menu(g):
    return [
        P(_star(g, 8.2, 8.2, 5.6)),
        L(g.line((15.5, 7.5), (20.5, 7.5)) + g.line((3.5, 15.5), (20.5, 15.5)) + g.line((3.5, 20.5), (20.5, 20.5))),
    ]


@icon("history", "History", duotone=True)
def history(g):
    return [
        S(g.circle(12.5, 12, 8.6)),
        L(g.line((12.5, 7.4), (12.5, 12.4), (15.8, 14.6)), "cut"),
    ]


@icon("downloads", "Downloads", duotone=True, motion="Progress")
def downloads(g):
    tray = g.path(
        "M3 15.6c0-.6.5-1.1 1.1-1.1h3.3c.6 0 1.1.3 1.4.8l.4.7c.3.5.8.8 1.4.8h2.8c.6 0 1.1-.3 1.4-.8l.4-.7"
        "c.3-.5.8-.8 1.4-.8h3.3c.6 0 1.1.5 1.1 1.1V18a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3z"
    )
    return [S(tray, name="tray"), L(g.line((12, 3.8), (12, 13.2)) + g.line((7.8, 9.4), (12, 13.6), (16.2, 9.4)), "front", name="arrow")]


@icon("library", "The library: downloads, history, media and spaces", motion="SignatureHover")
def library(g):
    return [
        P(g.rect(3, 4, 4.4, 16.5, 1.6), name="book1"),
        P(g.rect(9, 6.5, 4.4, 14, 1.6), name="book2"),
        P(g.poly([(14.6, 7.7), (18.6, 6.3), (22.6, 18.5), (18.6, 19.9)], [1.4, 1.4, 1.4, 1.4]), name="book3"),
    ]


@icon("media", "Media: pictures, video and sound found in pages", duotone=True)
def media(g):
    return [
        S(g.rect(7, 2.5, 14.5, 11.5, 3)),
        F(g.rect(2.5, 8.5, 14.5, 12.5, 3)),
        C(play_shape(g, 9.9, 14.75, 7.2)),
    ]


@icon("media-off", "Turn Media off")
def media_off(g):
    return [*media(g), slash(g)]


def _band(g, y):
    # A chevron-shaped band under the top layer of a stack.
    return g.poly(
        [(2.6, y), (12, y + 4.6), (21.4, y), (21.4, y + 1.5), (12, y + 6.9), (2.6, y + 1.5)],
        [1.1, 1.0, 1.1, 1.1, 1.2, 1.1],
    )


@icon("spaces", "Spaces", duotone=True)
def spaces(g):
    top = g.poly([(12, 2.8), (21.2, 7.6), (12, 12.4), (2.8, 7.6)], [1.6, 1.6, 1.6, 1.6])
    return [
        P(top),
        S(_band(g, 11.2)),
        S(_band(g, 15.8)),
    ]


@icon("space-routing", "Space routing: which space a link opens in", aliases=("route",))
def space_routing(g):
    return [
        L(g.line((12, 21), (12, 13)) + g.path("M12 13C12 9 9.5 7.5 6 7.5") + g.path("M12 13C12 9 14.5 7.5 18 7.5")),
        P(solid_head(g, (4.2, 7.5), 270, 5.8)),
        P(solid_head(g, (19.8, 7.5), 90, 5.8)),
    ]


@icon("folder", "A folder", duotone=True)
def folder(g):
    return [
        S(g.path("M2.5 6.6A2.6 2.6 0 0 1 5.1 4h3.8c.7 0 1.4.3 1.9.8L12 6h6.9a2.6 2.6 0 0 1 2.6 2.6v1.4h-19z")),
        F(g.path("M2.5 10.4c0-.9.7-1.6 1.6-1.6h15.8c.9 0 1.6.7 1.6 1.6v7a2.6 2.6 0 0 1-2.6 2.6H5.1a2.6 2.6 0 0 1-2.6-2.6z")),
    ]


@icon("new-folder", "Create a folder")
def new_folder(g):
    return [*folder(g)[:1], F(g.path("M2.5 10.4c0-.9.7-1.6 1.6-1.6h15.8c.9 0 1.6.7 1.6 1.6v7a2.6 2.6 0 0 1-2.6 2.6H5.1a2.6 2.6 0 0 1-2.6-2.6z")),
            L(g.line((12, 11.4), (12, 17.4)) + g.line((9, 14.4), (15, 14.4)), "hole")]


@icon("move-out", "Move out of a folder")
def move_out(g):
    return [
        P(g.path("M2 6.6A2.6 2.6 0 0 1 4.6 4h3.8c.7 0 1.4.3 1.9.8L11.5 6h4.4a2.6 2.6 0 0 1 2.6 2.6v8.8a2.6 2.6 0 0 1-2.6 2.6H4.6A2.6 2.6 0 0 1 2 17.4z")),
        L(arrow(g, (9.5, 13), (22, 13), 4.6), "front"),
    ]


@icon("image", "A picture", duotone=True)
def image(g):
    return [
        S(g.rect(2.5, 4, 19, 16, 3.5)),
        C(g.path("M5 18l4.6-5.4c.5-.6 1.3-.6 1.8 0l2.6 3 1.3-1.4c.5-.5 1.3-.5 1.8 0L19.8 18z")),
        C(g.circle(15.8, 8.8, 1.9)),
    ]


@icon("video", "A video", duotone=True)
def video(g):
    return [S(g.rect(2.5, 5, 19, 14, 3.5)), C(play_shape(g, 12.2, 12, 7.6))]


@icon("audio", "Sound or music", aliases=("music",))
def audio(g):
    return [
        P(g.ellipse(7.4, 17.6, 3.4, 2.8) + g.ellipse(17, 15.6, 3.4, 2.8)),
        L(g.line((10.4, 17.4), (10.4, 5.4), (20, 3.4), (20, 15.4))),
        L(g.line((10.4, 8.6), (20, 6.6)), weight=None),
    ]


@icon("archive", "An archive", duotone=True, aliases=("zip",))
def archive(g):
    return [
        P(g.rect(2.5, 3.5, 19, 5.5, 2.2)),
        S(g.rect(4, 10.5, 16, 10, (1.2, 1.2, 3, 3))),
        L(g.line((9.5, 14.2), (14.5, 14.2)), "cut"),
    ]


@icon("code", "Source code")
def code(g):
    return [L(g.line((8, 6.5), (2.8, 12), (8, 17.5)) + g.line((16, 6.5), (21.2, 12), (16, 17.5)) + g.line((13.6, 4.2), (10.4, 19.8)))]


@icon("filter", "Filter what's shown", aliases=("circle-bars-filter",))
def filter_(g):
    return [L(g.line((3.5, 6.5), (20.5, 6.5)) + g.line((6.5, 12), (17.5, 12)) + g.line((9.5, 17.5), (14.5, 17.5)))]


@icon("reader-mode", "Reader view")
def reader_mode(g):
    left = g.path("M11 6.2C9 4.8 6.6 4 4 4h-.5c-.6 0-1 .4-1 1v12.6c0 .6.4 1 1 1H4c2.5 0 4.8.7 7 2z")
    right = g.path("M13 6.2c2-1.4 4.4-2.2 7-2.2h.5c.6 0 1 .4 1 1v12.6c0 .6-.4 1-1 1H20c-2.5 0-4.8.7-7 2z")
    return [P(left), P(right)]


@icon("translate", "Translate the page", aliases=("translations",))
def translate(g):
    return [
        P(bubble(g, 2.5, 2.5, 12.5, 10, 3.4, 5.6)),
        F(g.poly([(9, 9), (21.5, 9), (21.5, 18.5), (18.8, 18.5), (19.4, 21.8), (15.4, 18.5), (9, 18.5)], [3.4, 3.4, 3.4, 0.6, 0.6, 0.6, 3.4])),
        L(g.line((12.4, 13.8), (18.2, 13.8)), "hole"),
    ]


@icon("screenshot", "Take a screenshot")
def screenshot(g):
    return [
        L(
            g.line((3.5, 8.5), (3.5, 3.5), (8.5, 3.5))
            + g.line((15.5, 3.5), (20.5, 3.5), (20.5, 8.5))
            + g.line((20.5, 15.5), (20.5, 20.5), (15.5, 20.5))
            + g.line((8.5, 20.5), (3.5, 20.5), (3.5, 15.5))
        ),
        P(g.circle(12, 12, 4.2)),
    ]


@icon("capture-visible", "Capture what's visible")
def capture_visible(g):
    return [*frame(g, 2.5, 4, 19, 16, 3.5), P(g.rect(6.5, 8, 11, 8, 1.4, snap=False))]


@icon("capture-full-page", "Capture the whole page")
def capture_full_page(g):
    return [*frame(g, 5, 2, 14, 20, 3.2), P(g.rect(8.6, 5.6, 6.8, 12.8, 1.2, snap=False))]


@icon("capture-region", "Capture a screen region", duotone=True)
def capture_region(g):
    return [
        L(
            g.line((3.5, 8.2), (3.5, 3.5), (8.2, 3.5))
            + g.line((15.8, 3.5), (20.5, 3.5), (20.5, 8.2))
            + g.line((20.5, 15.8), (20.5, 20.5), (15.8, 20.5))
            + g.line((8.2, 20.5), (3.5, 20.5), (3.5, 15.8))
        ),
        S(g.rect(6.8, 6.8, 10.4, 10.4, 2.0, snap=False)),
        L(g.line((12, 9.2), (12, 14.8)) + g.line((9.2, 12), (14.8, 12)), "front"),
    ]


@icon("eyedropper", "Pick a colour from the screen")
def eyedropper(g):
    return [
        P(g.path("M14.6 3.6a3 3 0 0 1 4.2 0l1.6 1.6a3 3 0 0 1 0 4.2l-2.2 2.2-5.8-5.8z")),
        L(g.line((10.6, 4.8), (19.2, 13.4))),
        L(g.line((14, 10), (5.6, 18.4), (4.4, 19.6))),
    ]


@icon("glance", "Glance: a quick look at a link without leaving the page", aliases=("preview",))
def glance(g):
    eye = g.path("M12 5c4.6 0 8.2 3.2 9.6 6.2.2.5.2 1.1 0 1.6C20.2 15.8 16.6 19 12 19s-8.2-3.2-9.6-6.2a2 2 0 0 1 0-1.6C3.8 8.2 7.4 5 12 5z")
    return [P(eye), H(g.circle(12, 12, 4.4)), P(g.circle(12, 12, 2.2))]


# =====================================================================================================================
# Media and sound


@icon("play", "Play", motion="StateChange", aliases=("media-play",))
def play(g):
    return [P(play_shape(g, 12, 12, 16.5))]


@icon("pause", "Pause", motion="StateChange", aliases=("media-pause",))
def pause(g):
    return [P(g.rect(5.5, 4.5, 4.6, 15, 1.8) + g.rect(13.9, 4.5, 4.6, 15, 1.8))]


@icon("next", "Next track", aliases=("media-next",))
def next_(g):
    return [P(play_shape(g, 10, 12, 14)), P(g.rect(16.5, 5, 3.2, 14, 1.6))]


@icon("previous", "Previous track", aliases=("media-previous",))
def previous(g):
    tri = g.poly([(19.3, 5), (6.9, 12), (19.3, 19)], [1.9, 1.9, 1.9])
    return [P(tri), P(g.rect(4.3, 5, 3.2, 14, 1.6))]


def _waves(g, count=2):
    out = g.arc(12.4, 12, 4.2, 45, 135)
    if count > 1:
        out += g.arc(12.4, 12, 8.2, 48, 132)
    return out


@icon("sound", "Sound is on; playing sound", motion="Activity", aliases=("audio-playing", "volume", "media-unmute", "unmute"))
def sound(g):
    return [P(speaker(g, 2.4)), L(_waves(g), name="waves")]


@icon("sound-off", "Sound is off; muted", motion="StateChange", aliases=("audio-muted", "muted", "media-mute", "mute"))
def sound_off(g):
    return [P(speaker(g, 2.4)), L(_waves(g)), slash(g)]


@icon("autoplay", "Autoplay")
def autoplay(g):
    return [P(g.circle(12, 12, 9.4)), H(play_shape(g, 12.3, 12, 8.6))]


@icon("autoplay-blocked", "Autoplay blocked", aliases=("audio-blocked",))
def autoplay_blocked(g):
    return [*autoplay(g), slash(g)]


@icon("drm", "Protected media content (DRM)", aliases=("widevine",))
def drm(g):
    shackle, body = _padlock(g)
    return [shackle, body, H(play_shape(g, 12.3, 15.8, 6.0))]


# =====================================================================================================================
# Security, privacy and site permissions


def _padlock(g, shackle_open=False):
    body = g.rect(4, 10, 16, 11.5, 3.2)
    if shackle_open:
        shackle = g.line((7.8, 10.5), (7.8, 7.4)) + g.arc(12, 7.4, 4.2, 270, 450) + g.line((16.2, 7.4), (16.2, 8.0))
    else:
        shackle = g.line((7.8, 10.5), (7.8, 7.4)) + g.arc(12, 7.4, 4.2, 270, 450) + g.line((16.2, 7.4), (16.2, 10.5))
    return [L(shackle), P(body)]


@icon("lock", "Locked; the connection is secure", duotone=True, aliases=("security", "security-fill", "locked"))
def lock(g):
    shackle, body = _padlock(g)
    return [shackle, S(body.d), L(g.line((12, 14.4), (12, 17.2)), "cut")]


@icon("not-secure", "The connection is not secure", aliases=("security-broken", "security-broken-fill"))
def not_secure(g):
    return [*_padlock(g), slash(g)]


@icon("lock-warning", "Secure, with a problem: some of the page is not", aliases=("security-warning",))
def lock_warning(g):
    return [*_padlock(g), *badge(g, "alert", 18.5, 17.5, 5.5)]


def _shield(g):
    return g.path("M12 2.4c.3 0 .6.1.9.2l6.3 2.4c.6.2 1 .8 1 1.4v5.2c0 4.7-3.2 8.5-7.7 10a1.6 1.6 0 0 1-1 0c-4.5-1.5-7.7-5.3-7.7-10V6.4c0-.6.4-1.2 1-1.4l6.3-2.4c.3-.1.6-.2.9-.2z")


@icon("tracking-protection", "Tracking protection", duotone=True, aliases=("tracking-protection-fill", "shield"))
def tracking_protection(g):
    return [S(_shield(g)), L(g.line((8.4, 12.1), (10.9, 14.6), (15.6, 9.7)), "cut")]


@icon("tracking-protection-off", "Tracking protection is off", motion="StateChange")
def tracking_protection_off(g):
    return [P(_shield(g)), slash(g)]


@icon("approval", "Waiting for your approval")
def approval(g):
    return [P(_shield(g)), L(g.line((12, 7.4), (12, 12.6)), "hole"), H(g.dot(12, 16.2, max(1.4, g.w * 0.7)))]


@icon("key", "Passwords and keys", aliases=("passwords",))
def key(g):
    return [
        P(g.circle(8, 12, 5.6)),
        H(g.circle(6.6, 12, 1.8)),
        L(g.line((12.6, 12), (20.5, 12)) + g.line((17.8, 12), (17.8, 15.4)) + g.line((20.5, 12), (20.5, 14.4))),
    ]


@icon("passkey", "A passkey: signing in without a password")
def passkey(g):
    return [
        P(g.circle(9.4, 7.4, 4.2)),
        P(g.path("M2.5 19.6c0-3.6 3-6.2 6.9-6.2 1.3 0 2.5.3 3.5.8v6.6h-9.2a1.2 1.2 0 0 1-1.2-1.2z")),
        P(g.circle(18, 12.6, 3.4)),
        H(g.circle(18, 12, 1.1)),
        L(g.line((18, 16), (18, 21.2)) + g.line((18, 19.2), (20, 19.2))),
    ]


@icon("security-key", "A security key (a USB or NFC key you touch to sign in)")
def security_key(g):
    return [
        P(g.rect(9, 2.5, 6, 5, (1.2, 1.2, 0, 0))),
        H(g.rect(10.6, 3.8, 1, 1.8, 0.3, snap=False) + g.rect(12.4, 3.8, 1, 1.8, 0.3, snap=False)),
        P(g.rect(6.5, 7, 11, 14.5, 3.4)),
        H(g.circle(12, 14.2, 2.6)),
    ]


@icon("address-card", "A saved address for filling forms")
def address_card(g):
    return [
        P(g.rect(2.5, 4.5, 19, 15, 3)),
        H(g.circle(8.4, 10.4, 2.3)),
        H(g.rect(4.9, 13.8, 7, 3.2, (1.6, 1.6, 0.6, 0.6))),
        H(g.rect(13.4, 8.8, 5.6, 1.8, 0.9)),
        H(g.rect(13.4, 12.6, 4.2, 1.8, 0.9)),
    ]


@icon("payment-card", "A saved payment card")
def payment_card(g):
    return [
        P(g.rect(2.5, 5, 19, 14, 3)),
        H(g.rect(2.5, 8.4, 19, 2.8, 0, snap=False)),
        H(g.rect(5.4, 14.6, 5.4, 1.9, 0.95)),
    ]


@icon("cookies", "Cookies", aliases=("cookies-fill",))
def cookies(g):
    shape = g.path("M12 2.8c.6 0 .9.6.7 1.2a3 3 0 0 0 3.6 3.9c.5-.1 1 .2 1.1.7a3 3 0 0 0 2.9 2.3c.5 0 .9.4.9.9 0 5-4.1 9.4-9.2 9.4a9.2 9.2 0 0 1 0-18.4z")
    return [P(shape), H(g.circle(8.2, 9.6, 1.4) + g.circle(14.2, 15.6, 1.4) + g.circle(8.6, 15.8, 1.2) + g.circle(12.4, 11.6, 0.9))]


@icon("permissions", "Site permissions", duotone=True, aliases=("permissions-fill",))
def permissions(g):
    return [
        S(g.rect(2.5, 3.5, 19, 7.4, 3.7, snap=False)),
        C(g.circle(17.8, 7.2, 2.2)),
        S(g.rect(2.5, 13.1, 19, 7.4, 3.7, snap=False)),
        C(g.circle(6.2, 16.8, 2.2)),
    ]


@icon("block", "Block; deny", aliases=("deny",))
def block(g):
    return [L(g.circle(12, 12, 8.5)), L(g.line((6, 18), (18, 6)))]


def _webcam(g):
    return [P(g.rect(2.5, 6, 13.5, 12, 3)), P(g.poly([(17.4, 10.2), (21.5, 7.6), (21.5, 16.4), (17.4, 13.8)], [0.8, 1, 1, 0.8]))]


@icon("camera", "The camera", aliases=("camera-fill", "webcam"))
def camera(g):
    return _webcam(g)


@icon("camera-blocked", "The camera is blocked", motion="StateChange")
def camera_blocked(g):
    return [*_webcam(g), slash(g)]


def _microphone(g):
    return [
        P(g.rect(8.2, 2.5, 7.6, 12, 3.8, snap=False)),
        L(g.path("M5 11.4a7 7 0 0 0 14 0") + g.line((12, 18.4), (12, 21.2))),
    ]


@icon("microphone", "The microphone", aliases=("microphone-fill", "mic"))
def microphone(g):
    return _microphone(g)


@icon("microphone-blocked", "The microphone is blocked", motion="StateChange")
def microphone_blocked(g):
    return [*_microphone(g), slash(g)]


@icon("location", "Your location", aliases=("geo-fill", "geolocation"))
def location(g):
    pin = g.path("M12 2.2c4.2 0 7.5 3.3 7.5 7.4 0 4.6-4.4 9.2-6.4 11.1-.6.6-1.6.6-2.2 0-2-1.9-6.4-6.5-6.4-11.1 0-4.1 3.3-7.4 7.5-7.4z")
    return [P(pin), H(g.circle(12, 9.6, 2.8))]


def _bell(g):
    body = g.path("M12 2.6c3.6 0 6.3 2.8 6.3 6.3v3.9l1.6 2.6c.5.8-.1 1.8-1 1.8H5.1c-.9 0-1.5-1-1-1.8l1.6-2.6V8.9c0-3.5 2.7-6.3 6.3-6.3z")
    return [P(body), P(g.path("M9.4 18.6h5.2a2.6 2.6 0 0 1-5.2 0z"))]


@icon("notifications", "Notifications", aliases=("bell", "desktop-notification-fill"))
def notifications(g):
    return _bell(g)


@icon("notifications-blocked", "Notifications are blocked")
def notifications_blocked(g):
    return [*_bell(g), slash(g)]


@icon("do-not-disturb", "Do not disturb; hold notifications")
def do_not_disturb(g):
    return [P(g.circle(12, 12, 9.2)), L(g.line((7.4, 12), (16.6, 12)), "hole")]


@icon("privacy", "Privacy and site permissions")
def privacy(g):
    # Raised open hand, filled and rounded, distinct from lock and tracking-protection.
    hand = g.path(
        "M9.4 12.2V5.4a1.3 1.3 0 0 1 2.6 0v5.1h.3V4.3a1.3 1.3 0 0 1 2.6 0v6.2h.3V5.7a1.3 1.3 0 0 1 2.6 0v7.7"
        "c0 4.5-3 8.1-6.9 8.1-3.1 0-5.4-1.8-6.9-4.7l-1.8-3.4a1.4 1.4 0 0 1 2.4-1.4l1.9 2.5V7.1a1.3 1.3 0 0 1 2.6 0v5.1h.3z"
    )
    return [P(hand)]


def _popup(g):
    x0, y0, x1, y1 = g.snap(2.5), g.snap(3), g.snap(17.5), g.snap(16.5)
    t = g.w
    return [
        S(g.rect(x0, y0, x1 - x0, y1 - y0, 3, snap=False)),
        H(g.rect(x0 + t, g.snap(7.2), x1 - x0 - 2 * t, y1 - t - g.snap(7.2), (0.8, 0.8, 1.6, 1.6), snap=False)),
        F(g.rect(10, 10.5, 11.5, 10, 2.6)),
    ]


@icon("popups", "Pop-up windows and redirects", duotone=True, aliases=("popup-fill",))
def popups(g):
    return _popup(g)


@icon("popups-blocked", "Pop-ups are blocked")
def popups_blocked(g):
    return [*_popup(g), slash(g)]


@icon("screen-share", "Sharing the screen", aliases=("screen",))
def screen_share(g):
    return [
        P(g.rect(2.5, 3.5, 19, 13, 3)),
        L(g.line((12, 13.2), (12, 7.2)) + head(g, (12, 6.8), 0, 3.4), "hole"),
        L(g.line((8, 20.5), (16, 20.5))),
    ]


@icon("xr", "Virtual reality devices", aliases=("xr-fill", "vr"))
def xr(g):
    body = g.path("M5.6 6.5h12.8a3.1 3.1 0 0 1 3.1 3.1v5.6a3.1 3.1 0 0 1-3.1 3.1h-3c-.8 0-1.5-.5-1.8-1.2l-.6-1.4c-.3-.8-1.7-.8-2 0l-.6 1.4c-.3.7-1 1.2-1.8 1.2h-3a3.1 3.1 0 0 1-3.1-3.1V9.6a3.1 3.1 0 0 1 3.1-3.1z")
    return [P(body)]


@icon("storage", "Data stored on this device", aliases=("persistent-storage-fill", "persistent-storage"))
def storage(g):
    return [
        P(g.ellipse(12, 5.6, 8, 3)),
        F(g.path("M4 9.4c1.4 1.4 4.4 2.3 8 2.3s6.6-.9 8-2.3v3.2c0 1.7-3.6 3-8 3s-8-1.3-8-3z")),
        F(g.path("M4 16.2c1.4 1.4 4.4 2.3 8 2.3s6.6-.9 8-2.3v2.2c0 1.7-3.6 3-8 3s-8-1.3-8-3z")),
    ]


@icon("keyboard", "Keyboard shortcuts and keys", aliases=("shortcuts",))
def keyboard(g):
    keys = ""
    for x in (6.4, 10.1, 13.9, 17.6):
        keys += g.rect(x - 1.1, 8.6, 2.2, 2.2, 0.6, snap=False)
    for x in (8.2, 12, 15.8):
        keys += g.rect(x - 1.1, 12.0, 2.2, 2.2, 0.6, snap=False)
    return [P(g.rect(2, 5, 20, 14, 3)), H(keys), L(g.line((8.2, 16.2), (15.8, 16.2)), "hole", weight=None)]


@icon("open-app", "Open an application")
def open_app(g):
    return [P(g.rect(3, 3, 18, 18, 5)), L(g.line((9, 15), (15, 9)) + g.line((10.2, 9), (15, 9), (15, 13.8)), "hole")]


@icon("midi", "MIDI devices")
def midi(g):
    holes = "".join(g.circle(*polar(12, 12, 5.0, a), 1.2) for a in (270, 315, 0, 45, 90))
    return [P(g.circle(12, 12, 9.4)), H(holes + g.rect(10.6, 17.2, 2.8, 2.6, 0.8, snap=False))]


@icon("serial-port", "Serial ports")
def serial_port(g):
    body = g.poly([(2.5, 7.5), (21.5, 7.5), (19, 16.5), (5, 16.5)], [2.6, 2.6, 2.2, 2.2])
    holes = "".join(g.circle(x, 10.6, 1.0) for x in (7, 9.7, 12.4, 15.1, 17.8)[:4 if g.small else 5])
    holes += "".join(g.circle(x, 13.6, 1.0) for x in (8.4, 11.1, 13.8, 16.5)[: 3 if g.small else 4])
    return [P(body), H(holes)]


@icon("local-network", "Devices on the local network")
def local_network(g):
    return [
        L(g.line((12, 9), (12, 13.5)) + g.line((5.5, 16), (5.5, 13.5), (18.5, 13.5), (18.5, 16))),
        P(g.rect(8.5, 2.5, 7, 6.5, 1.8)),
        P(g.rect(2, 16, 7, 6, 1.8)),
        P(g.rect(15, 16, 7, 6, 1.8)),
    ]


@icon("this-device", "This device")
def this_device(g):
    return [P(g.rect(4.5, 4, 15, 11.5, 2.4)), P(g.rect(2, 17, 20, 3.2, (0.6, 0.6, 1.6, 1.6)))]


@icon("speaker", "Speakers: where sound plays")
def speaker_device(g):
    return [P(g.rect(5, 2.5, 14, 19, 3.6)), H(g.circle(12, 14.6, 3.6) + g.circle(12, 7.2, 1.6))]


# =====================================================================================================================
# Status


@icon("info", "Information", duotone=True)
def info(g):
    return [S(g.circle(12, 12, 9.4)), L(g.line((12, 11), (12, 16.6)), "cut"), C(g.dot(12, 7.6, max(1.35, g.w * 0.66)))]


@icon("help", "Help")
def help_(g):
    return [
        P(g.circle(12, 12, 9.4)),
        L(g.path("M9.2 9.4a2.8 2.8 0 1 1 3.8 2.6c-.6.3-1 .8-1 1.5v.4"), "hole"),
        H(g.dot(12, 17, max(1.35, g.w * 0.66))),
    ]


@icon("warning", "Warning: something needs attention")
def warning(g):
    tri = g.poly([(12, 2.6), (22, 20.4), (2, 20.4)], [2.6, 2.4, 2.4])
    return [P(tri), L(g.line((12, 9.4), (12, 13.8)), "hole"), H(g.dot(12, 17.2, max(1.35, g.w * 0.66)))]


@icon("error", "Error: something failed")
def error(g):
    points = [polar(12, 12, 9.8, 22.5 + 45 * i) for i in range(8)]
    return [P(g.poly(points, 2.0)), L(g.line((12, 7.2), (12, 12.8)), "hole"), H(g.dot(12, 16.4, max(1.35, g.w * 0.66)))]


@icon("report", "Report a problem with a site", aliases=("report-issue", "flag"))
def report(g):
    # A flag on its pole: the cloth waves once along its top and bottom edges.
    cloth = g.path(
        "M6.2 4.6c2.3-1.5 4.6-1.5 6.9 0 2.2 1.4 4.3 1.5 6.3.3.5-.3 1.1.1 1.1.6v7.9c0 .4-.2.7-.5.9-2.2 1.3-4.5 1.2-6.8-.2-2.3-1.4-4.6-1.5-7-.1z"
    )
    return [P(cloth), L(g.line((5.2, 3.6), (5.2, 21)))]


@icon("success", "Succeeded")
def success(g):
    return [P(g.circle(12, 12, 9.4)), L(g.line((7.8, 12.4), (10.8, 15.4), (16.4, 9.2)), "hole")]


@icon("whats-new", "What's new in Zendia")
def whats_new(g):
    return [
        P(g.rect(3.5, 11, 17, 10.5, (0.8, 0.8, 2.8, 2.8))),
        P(g.rect(2.5, 6.8, 19, 4.2, 1.6)),
        H(g.rect(10.9, 6.8, 2.2, 14.7, 0, snap=False)),
        L(g.path("M12 6.4C10.8 3.2 7 2.6 6.8 4.6c-.2 1.8 3 2.2 5.2 1.8M12 6.4c1.2-3.2 5-3.8 5.2-1.8.2 1.8-3 2.2-5.2 1.8")),
    ]


# =====================================================================================================================
# Settings and appearance


@icon("settings", "Settings", aliases=("settings-fill", "preferences"))
def settings(g):
    return gear(g, 12, 12, 9.6, teeth=8 if not g.small else 6, depth=2.4, hole=3.0)


@icon("sliders", "Adjust options", aliases=("options", "manage"))
def sliders(g):
    return [
        L(g.line((3.5, 7), (20.5, 7)) + g.line((3.5, 17), (20.5, 17))),
        F(g.circle(15, 7, 3.2)),
        F(g.circle(9, 17, 3.2)),
    ]


@icon("extension", "An extension", aliases=("extension-fill", "add-ons"))
def extension(g):
    return [P(_puzzle(g))]


def _puzzle(g):
    return g.path(
        "M5.6 6.6h3.1a.6.6 0 0 0 .6-.7 2.7 2.7 0 1 1 5.4 0 .6.6 0 0 0 .6.7h3.1c.9 0 1.6.7 1.6 1.6v3.1a.6.6 0 0 1-.7.6"
        " 2.7 2.7 0 1 0 0 5.4.6.6 0 0 1 .7.6v1.9c0 .9-.7 1.6-1.6 1.6H5.6c-.9 0-1.6-.7-1.6-1.6V8.2c0-.9.7-1.6 1.6-1.6z"
    )


@icon("extension-options", "An extension's own options")
def extension_options(g):
    return [P(_puzzle(g)), *_gear_badge(g)]


def _gear_badge(g, cx=17.8, cy=17.8, r=5.6):
    layers = gear(g, cx, cy, r, teeth=6, depth=1.3, hole=1.5)
    # The badge is parted from what's behind it.
    return [F(layers[0].d), layers[1]]


@icon("engine-settings", "The browser engine's own settings")
def engine_settings(g):
    globe_layers = globe(g)
    return [P(globe_layers[0].d), *[H(layer.d) if not layer.line else L(layer.d, "hole") for layer in globe_layers[1:]], *_gear_badge(g)]


@icon("palette", "Colours and theme", aliases=("theme",))
def palette(g):
    body = g.path("M12 2.6c5.2 0 9.4 3.8 9.4 8.4 0 3.2-2.6 5.2-5.2 5.2h-1.6c-.9 0-1.4 1-.9 1.7.8 1.3-.1 3.5-1.7 3.5A9.4 9.4 0 0 1 12 2.6z")
    holes = g.circle(7.4, 12.4, 1.6) + g.circle(8.8, 7.6, 1.6) + g.circle(13.6, 6.6, 1.6) + g.circle(17.2, 10, 1.6)
    return [P(body), H(holes)]


@icon("appearance", "How Zendia looks", aliases=("paintbrush", "paintbrush-fill", "look-and-feel", "edit-theme"))
def appearance(g):
    return [
        P(g.path("M20.6 3.4c.7.7.6 1.8-.2 2.4l-7.6 6.6-1.2-1.2 6.6-7.6c.6-.8 1.7-.9 2.4-.2z")),
        F(g.path("M9.2 12.6c1.8 0 3.2 1.4 3.2 3.2 0 3.2-2.8 5.2-7.4 5.2-.8 0-1.2-.9-.7-1.5.9-1 1.3-2.2 1.5-3.6.3-1.9 1.6-3.3 3.4-3.3z")),
    ]


@icon("light", "Light appearance", motion="StateChange", aliases=("sun", "face-sun"))
def light(g):
    rays = ""
    for i in range(8):
        a = i * 45
        rays += g.line(polar(12, 12, 8.0, a), polar(12, 12, 9.6, a))
    return [P(g.circle(12, 12, 4.6)), L(rays)]


@icon("dark", "Dark appearance", motion="StateChange", aliases=("moon", "moon-stars"))
def dark(g):
    return [P(g.path("M10.6 3c.5 0 .8.6.5 1a6.8 6.8 0 0 0 8.9 8.9c.4-.3 1 0 1 .5A9.3 9.3 0 1 1 10.6 3z"))]


@icon("auto-appearance", "Light or dark, following the system")
def auto_appearance(g):
    return [L(g.circle(12, 12, 8.6)), P(g.sector(12, 12, 8.6, 0, 180))]


# =====================================================================================================================
# AI, agents and chat


@icon("sparkles", "Made by AI: a generated view, a suggestion, an agent's draft")
def sparkles(g):
    big = g.path("M10 3.6c.2 0 .4.1.5.4l1 3.2a6 6 0 0 0 3.9 3.9l3.2 1c.5.2.5.8 0 1l-3.2 1a6 6 0 0 0-3.9 3.9l-1 3.2c-.2.5-.8.5-1 0l-1-3.2a6 6 0 0 0-3.9-3.9l-3.2-1c-.5-.2-.5-.8 0-1l3.2-1a6 6 0 0 0 3.9-3.9l1-3.2c.1-.3.3-.4.5-.4z")
    small = g.path("M18.4 2c.1 0 .2.1.3.2l.4 1.3c.2.6.6 1 1.2 1.2l1.3.4c.2.1.2.4 0 .5l-1.3.4c-.6.2-1 .6-1.2 1.2l-.4 1.3c-.1.2-.4.2-.5 0l-.4-1.3c-.2-.6-.6-1-1.2-1.2l-1.3-.4c-.2-.1-.2-.4 0-.5l1.3-.4c.6-.2 1-.6 1.2-1.2l.4-1.3c.1-.1.2-.2.2-.2z")
    return [P(big), P(small)]


@icon("agent", "An agent you can chat with: the agent panel", motion="Activity")
def agent(g):
    return helmet(g)


@icon("agents", "All your agents and their chats, running or open")
def agents(g):
    # A board of tiles, one of them an agent: everything they are doing, in one place.
    far, tile = (13.2, 9.3) if g.display else (13.5, 9)
    tiles = [g.rect(x, y, tile, tile, 2.7) for x, y in ((1.5, 1.5), (far, 1.5), (1.5, far))]
    return [*(P(d) for d in tiles), *small_helmet(g, 16.8, 16.8, 6.9)]


@icon("new-agent", "Start a new agent")
def new_agent(g):
    return [*small_helmet(g, 10, 10, 8.4, "primary"), *badge(g, "plus", 18.2, 18.2, 5.2)]


@icon("subagent", "A delegated helper subagent working alongside the main agent")
def subagent(g):
    # Main agent helmet behind upper-left, smaller companion subagent helmet in front lower-right.
    cx, cy, r = 16.8, 16.8, 5.9
    if g.size == 12:
        vw, vh = r * 1.30, r * 0.68
        companion = [
            F(g.circle(cx, cy, r)),
            H(g.rect(cx - vw / 2, cy - vh / 2, vw, vh, vh / 2, snap=False)),
        ]
    else:
        eye = {12: 1, 16: 1, 20: 1, 32: 2.5}
        inset = {12: 1, 16: 1, 20: 1, 32: 2}
        w = r * 1.44 if g.display else r * 1.30
        h = r * 0.84 if g.display else r * 0.80
        companion = [
            F(g.circle(cx, cy, r)),
            *visor(g, cx, cy, w, h, r * 0.30, eye, inset),
        ]
    return [
        *small_helmet(g, 9.1, 8.9, 7.7, "primary"),
        *companion,
    ]


@icon("unknown-agent", "An agent Zendia has no logo for")
def unknown_agent(g):
    x, y, w, h = 3.5, 6.5, 17, 13
    return [
        P(g.rect(x, y, w, h, 4.5, snap=False)),
        L(g.line((12, 5.3), (12, 2.9)), "primary"),
        P(g.circle(12, 2.3, 1.6)),
        L(g.line((7.4, 13), (9.4, 13)) + g.line((14.6, 13), (16.6, 13)), "hole"),
    ]


@icon("instructions", "An agent's instructions")
def instructions(g):
    dots = g.circle(7.6, 8.4, 1.3) + g.circle(7.6, 12.6, 1.3) + g.circle(7.6, 16.8, 1.3)
    return [
        P(g.rect(3.5, 3, 17, 18, 3.5)),
        H(dots),
        L(g.line((10.6, 8.4), (16.4, 8.4)) + g.line((10.6, 12.6), (16.4, 12.6)) + g.line((10.6, 16.8), (14.4, 16.8)), "hole"),
    ]


@icon("send", "Send")
def send(g):
    plane = g.path("M20.2 3.2c.6-.2 1.1.3.9.9l-6 16.6c-.2.6-1.1.7-1.4.1l-3.1-6.3-6.3-3.1c-.6-.3-.5-1.2.1-1.4z")
    return [P(plane), L(g.line((10.8, 13.2), (15.2, 8.8)), "hole")]


@icon("attach", "Attach a file", aliases=("paperclip", "attachment"))
def attach(g):
    return [L(g.path("M15.6 6.4 8.4 13.6a2.2 2.2 0 0 0 3.1 3.1l7.3-7.3a4.2 4.2 0 0 0-5.9-5.9L5.6 10.8a6.2 6.2 0 0 0 8.8 8.8l5.2-5.2"))]


@icon("dictation", "Dictation: speak to type", motion="Activity")
def dictation(g):
    heights = ((4, 5), (8, 11), (12, 16), (16, 9), (20, 4))
    return [L(g.line((x, 12 - h / 2), (x, 12 + h / 2)), name=f"bar{i}") for i, (x, h) in enumerate(heights)]


@icon("tool", "A tool an agent uses", aliases=("tool-call", "wrench"))
def tool(g):
    return [P(g.path("M14.6 3a5.4 5.4 0 0 1 2.8.3c.4.2.5.7.2 1l-2.6 2.6a.9.9 0 0 0 0 1.3l1 1c.4.4.9.4 1.3 0l2.6-2.6c.3-.3.8-.2 1 .2a5.4 5.4 0 0 1-6.6 7.2l-6.4 6.4a2.6 2.6 0 0 1-3.6-3.6l6.4-6.4A5.4 5.4 0 0 1 14.6 3z"))]


@icon("model", "The AI model an agent uses", aliases=("chip",))
def model(g):
    pins = ""
    for v in (8.5, 12, 15.5):
        pins += g.line((v, 2.8), (v, 5)) + g.line((v, 19), (v, 21.2)) + g.line((2.8, v), (5, v)) + g.line((19, v), (21.2, v))
    return [L(pins), P(g.rect(5.5, 5.5, 13, 13, 3)), H(g.rect(9.4, 9.4, 5.2, 5.2, 1.2, snap=False))]


@icon("chat", "Chat")
def chat(g):
    return [P(bubble(g))]


@icon("web-chat", "Chat sites (AI chat in a panel)", aliases=("webchat",))
def web_chat(g):
    # A browser window, its bar parted from the page, with a bubble in front.
    bar = g.gap if g.display else round(g.gap)
    top = g.snap(6)
    return [
        P(g.rect(1.5, 1.5, 19.5, 16.5, 4.2)),
        H(g.rect(0, top, 24, bar / g.s, snap=False)),
        F(corner_bubble(g)),
    ]


@icon("account", "A signed-in account", aliases=("accounts", "person", "people"))
def account(g):
    return [P(g.circle(12, 12, 9.6)), H(g.circle(12, 9.4, 3.4)), H(g.path("M6.2 18.4c1.2-2.4 3.4-3.8 5.8-3.8s4.6 1.4 5.8 3.8a7.6 7.6 0 0 1-11.6 0z"))]


@icon("mail", "Email")
def mail(g):
    return [P(g.rect(2.5, 4.5, 19, 15, 3)), L(g.line((6, 9), (12, 13.2), (18, 9)), "hole")]


@icon("pointer", "The pointer")
def pointer(g):
    return [P(g.poly([(5, 2.5), (19.5, 14.6), (12.6, 15.2), (16, 21), (13.6, 22.2), (10.4, 16.4), (5, 20.6)], [1.2, 1.2, 0.6, 0.8, 0.8, 0.6, 1.2]))]


# =====================================================================================================================
# Actions that once shared the reload arrow


@icon("retry", "Try again")
def retry(g):
    return [*arc_arrow(g, 12, 12.4, 8.2, 245, -40, size=6.2), P(play_shape(g, 12.4, 12.4, 6.6))]


@icon("restart", "Restart a process", aliases=("power",))
def restart(g):
    return [L(g.arc(12, 12.8, 8, 35, 325)), L(g.line((12, 2.8), (12, 11)))]


@icon("reset", "Reset to the default")
def reset(g):
    return [L(g.path("M5.5 9.5h9.5a5.5 5.5 0 0 1 0 11H9") + head(g, (5, 9.5), 270, 5.2))]


@icon("update", "Check for updates")
def update(g):
    return [*arc_arrow(g, 12, 12, 8, 120, 330, size=5.6), *arc_arrow(g, 12, 12, 8, 300, 510, size=5.6)]


@icon("import", "Bring in data from another browser", aliases=("move-in",))
def import_(g):
    return [P(g.rect(10, 3, 11.5, 18, 3.5)), L(g.line((2.5, 12), (15, 12)) + head(g, (15.5, 12), 90, 4.8), "front")]


# =====================================================================================================================
# Downloads


@icon("queue", "A download queue")
def queue(g):
    return [L(g.line((3.5, 6), (13.5, 6)) + g.line((3.5, 12), (13.5, 12)) + g.line((3.5, 18), (11, 18))), L(g.line((18.5, 4.5), (18.5, 18)) + head(g, (18.5, 18.5), 180, 4.2))]


@icon("schedule", "Scheduled for later")
def schedule(g):
    return [
        P(g.rect(3, 4.5, 18, 17, 3.5)),
        L(g.line((7.8, 2.6), (7.8, 6)) + g.line((16.2, 2.6), (16.2, 6))),
        L(g.line((3, 9.4), (21, 9.4)), "hole"),
        H(g.circle(9, 14, 1.3) + g.circle(15, 14, 1.3) + g.circle(9, 17.8, 1.3)),
    ]


@icon("torrent", "A torrent", aliases=("magnet",))
def torrent(g):
    return [
        P(g.path("M3 3.2h5.4v8.4a3.6 3.6 0 0 0 7.2 0V3.2H21v8.4a9 9 0 0 1-18 0z")),
        L(g.line((2.2, 7.2), (9.2, 7.2)) + g.line((14.8, 7.2), (21.8, 7.2)), "hole"),
    ]


@icon("cloud", "A cloud account", aliases=("debrid",))
def cloud(g):
    return [P(g.path("M7 19.5a5 5 0 0 1-.6-10A6.4 6.4 0 0 1 18.6 10a4.8 4.8 0 0 1-.4 9.5z"))]


@icon("extract", "Extract an archive")
def extract(g):
    return [
        P(g.rect(2.5, 9, 19, 4, 1.6)),
        P(g.rect(4, 14.5, 16, 7, (0.8, 0.8, 2.8, 2.8))),
        L(g.line((12, 17), (12, 3.5)) + head(g, (12, 3), 0, 4.4), "front"),
    ]


@icon("speed-limit", "A speed limit")
def speed_limit(g):
    return [L(g.arc(12, 14, 8.6, -120, 120)), L(g.line((12, 14), (16, 9.2))), P(g.circle(12, 14, 2.2))]


# =====================================================================================================================
# Meanings found while moving every feature onto the set


@icon("routes-to", "Where a rule sends a link")
def routes_to(g):
    return [L(g.line((5, 4), (5, 11), (8.5, 14.5), (18.5, 14.5)) + head(g, (19, 14.5), 90, 5.0))]


@icon("donate", "Support the project")
def donate(g):
    return [P(g.path("M12 20.6c-.3 0-.5-.1-.7-.2C6.2 17 2.6 13.6 2.6 9.2A5.2 5.2 0 0 1 12 6.2a5.2 5.2 0 0 1 9.4 3c0 4.4-3.6 7.8-8.7 11.2-.2.1-.4.2-.7.2z"))]


@icon("go", "Go there: open the address or switch to the tab")
def go(g):
    return [P(g.circle(12, 12, 9.4)), L(g.line((7.2, 12), (16, 12)) + head(g, (16.6, 12), 90, 4.4), "hole")]


@icon("run", "Run an action")
def run(g):
    return [P(g.poly([(13.8, 2), (4.6, 13.6), (11.4, 13.6), (10.2, 22), (19.4, 10.4), (12.6, 10.4)], [0.8, 1, 0.6, 0.8, 1, 0.6]))]


@icon("feed", "A site's feed of updates", aliases=("rss",))
def feed(g):
    return [P(g.rect(2.5, 2.5, 19, 19, 4.5)), L(g.path("M7.4 11.6a5 5 0 0 1 5 5") + g.path("M7.4 7.2a9.4 9.4 0 0 1 9.4 9.4"), "hole"), H(g.circle(8.2, 15.8, 1.6))]


@icon("new-space", "Create a space")
def new_space(g):
    top = g.poly([(10.5, 2.8), (19.2, 7.3), (10.5, 11.8), (1.8, 7.3)], [1.5, 1.5, 1.5, 1.5])
    band = g.poly([(1.6, 10.8), (10.5, 15.2), (13.2, 13.9), (13.2, 15.4), (10.5, 16.7), (1.6, 12.3)], [1.0, 1.0, 0.6, 0.6, 1.0, 1.0])
    band2 = g.poly([(1.6, 15.2), (10.5, 19.6), (11.6, 19.1), (11.6, 20.6), (10.5, 21.1), (1.6, 16.7)], [1.0, 1.0, 0.6, 0.6, 1.0, 1.0])
    return [P(top), P(band), P(band2), *badge(g, "plus", 18.0, 17.6, 5.2)]


@icon("picture-in-picture", "Play the video in a small window of its own")
def picture_in_picture(g):
    return [*frame(g, 2.5, 4, 19, 16, 3.5), P(g.rect(11.5, 11.5, 7.5, 6, 1.4, snap=False))]


@icon("picture-in-picture-exit", "Return the video from Picture-in-Picture")
def picture_in_picture_exit(g):
    return [
        *frame(g, 2.5, 4, 19, 16, 3.5),
        P(g.rect(12.2, 12.2, 6.8, 5.3, 1.2, snap=False)),
        L(g.line((13.0, 12.6), (7.6, 8.2)) + g.line((11.6, 8.0), (7.6, 8.2), (8.2, 11.8))),
    ]


@icon("back-to-tab", "Return the Picture-in-Picture video to its tab")
def back_to_tab(g):
    return [
        *frame(g, 2.5, 3.5, 15.5, 13.5, 3.0),
        F(g.rect(12.0, 12.0, 9.5, 8.5, 2.2, snap=False)),
        L(g.line((15.5, 15.0), (8.0, 8.5)) + g.line((12.4, 8.5), (8.0, 8.5), (8.0, 12.5)), "front"),
    ]


def _seek_five(g):
    # The step's seconds, a "5" drawn in lines inside the arrow's circle; it reads the same way in both directions.
    return L(
        g.path(
            "M13.95 9.15H10.43L9.98 12.08C10.5 11.7 11.18 11.55 11.93 11.55C13.2 11.55 14.1 12.45 14.1 13.58"
            "C14.1 14.78 13.2 15.68 11.93 15.68C11.1 15.68 10.35 15.3 9.9 14.7"
        ),
        weight=g.weight * 0.85,
    )


@icon("seek-back", "Seek backward five seconds")
def seek_back(g):
    # Reload's circling arrow, turning the other way, around the step's seconds.
    return [*arc_arrow(g, 12, 12.4, 7.6, -115, -400, size=6.6), _seek_five(g)]


@icon("seek-forward", "Seek forward five seconds")
def seek_forward(g):
    return [*arc_arrow(g, 12, 12.4, 7.6, 115, 400, size=6.6), _seek_five(g)]


@icon("captions", "Subtitles and captions", motion="StateChange")
def captions(g):
    return [
        P(g.rect(2.5, 5.0, 19, 14, 3.5)),
        L(g.line((6.6, 10.2), (11.6, 10.2)) + g.line((14.2, 10.2), (17.4, 10.2)), "hole"),
        L(g.line((6.6, 14.2), (9.8, 14.2)) + g.line((12.4, 14.2), (17.4, 14.2)), "hole"),
    ]


@icon("captions-off", "Subtitles and captions off", motion="StateChange")
def captions_off(g):
    return [*captions(g), slash(g)]


@icon("playback-speed", "Playback speed")
def playback_speed(g):
    return [
        L(g.arc(12, 12, 8.6, 0, 180)),
        L(g.arc(12, 12, 8.6, -150, -120)),
        L(g.arc(12, 12, 8.6, -95, -65)),
        L(g.arc(12, 12, 8.6, -40, -15)),
        P(play_shape(g, 12.4, 12, 8.4)),
    ]


@icon("loop", "Play again from the start when it ends")
def loop(g):
    top = g.line((4, 11), (4, 9.6), (5.6, 7.5), (19, 7.5)) + head(g, (20, 7.5), 90, 4.4)
    bottom = g.line((20, 13), (20, 14.4), (18.4, 16.5), (5, 16.5)) + head(g, (4, 16.5), 270, 4.4)
    return [L(top + bottom)]


@icon("now-playing", "Music or media playing", motion="Activity")
def now_playing(g):
    return [
        P(g.circle(7.6, 17.8, 2.8) + g.circle(16.6, 15.8, 2.8)),
        L(g.line((9.8, 17.2), (9.8, 6.2), (18.8, 4.4), (18.8, 15.2))),
    ]


@icon("captcha", "A challenge: a check that you're a person")
def captcha(g):
    return [P(g.rect(3, 3, 18, 18, 4.5)), L(g.line((7.6, 12.2), (10.6, 15.2), (16.6, 8.8)), "hole")]


# =====================================================================================================================
# Developer tools, task manager, and crashes


@icon("developer-tools", "Developer tools", duotone=True)
def developer_tools(g):
    return [
        S(g.rect(2.5, 4, 19, 16, 3.5)),
        L(g.line((6.6, 9.2), (10.2, 12), (6.6, 14.8)), "cut"),
        L(g.line((12.4, 15), (17.2, 15)), "cut"),
    ]


@icon("inspect", "Pick and inspect an element on the page")
def inspect(g):
    corners = (
        g.line((3.5, 8.2), (3.5, 4.5), (7.2, 4.5))
        + g.line((15.8, 4.5), (19.5, 4.5), (19.5, 8.2))
        + g.line((3.5, 14.8), (3.5, 18.5), (7.2, 18.5))
    )
    cursor = g.poly([(11.5, 10.5), (21.0, 15.2), (16.4, 16.6), (14.8, 21.2)], [0.9, 0.9, 0.5, 0.9])
    return [L(corners), F(cursor)]


@icon("performance", "Performance monitor")
def performance(g):
    return [
        L(g.line((2.5, 12.5), (6.2, 12.5), (8.8, 5.5), (12.8, 18.5), (15.8, 10.5), (17.8, 12.5), (21.5, 12.5))),
    ]


@icon("compositor-layers", "Compositor layers", duotone=True)
def compositor_layers(g):
    return [
        S(g.rect(2.5, 12.5, 13.5, 8.5, 2.2)),
        F(g.rect(5.2, 8.2, 13.5, 8.5, 2.2)),
        F(g.rect(8.0, 3.5, 13.5, 8.5, 2.2)),
    ]


@icon("task-manager", "Task Manager: browser processes and resource usage", duotone=True)
def task_manager(g):
    return [
        S(g.rect(2.5, 3.5, 19, 17, 3.5)),
        L(
            g.line((6.2, 8.5), (12.2, 8.5))
            + g.line((6.2, 12.2), (16.8, 12.2))
            + g.line((6.2, 15.9), (14.4, 15.9)),
            "cut",
        ),
    ]


@icon("system-process", "A browser or engine process")
def system_process(g):
    pins = (
        g.line((9, 2.8), (9, 5.5))
        + g.line((15, 2.8), (15, 5.5))
        + g.line((9, 18.5), (9, 21.2))
        + g.line((15, 18.5), (15, 21.2))
        + g.line((2.8, 9), (5.5, 9))
        + g.line((2.8, 15), (5.5, 15))
        + g.line((18.5, 9), (21.2, 9))
        + g.line((18.5, 15), (21.2, 15))
    )
    return [L(pins), P(g.rect(5.5, 5.5, 13, 13, 2.8)), H(g.rect(9.2, 9.2, 5.6, 5.6, 1.2, snap=False))]


@icon("page-crashed", "This tab crashed", duotone=True)
def page_crashed(g):
    eyes = (
        g.line((8.2, 9.4), (10.4, 11.6))
        + g.line((10.4, 9.4), (8.2, 11.6))
        + g.line((13.6, 9.4), (15.8, 11.6))
        + g.line((15.8, 9.4), (13.6, 11.6))
    )
    frown = g.path("M8.8 16.8a4.2 4.2 0 0 1 6.4 0")
    return [S(page_shape(g)), L(eyes + frown, "cut")]


# General settings, default browser, spelling, and languages


@icon("general", "General browser settings", duotone=True)
def general(g):
    # Compass rose: general orientation and browser preferences.
    needle = g.poly([(12, 6.2), (14.4, 12), (12, 17.8), (9.6, 12)], [0.6, 0.6, 0.6, 0.6])
    return [S(g.circle(12, 12, 9.5)), C(needle), H(g.circle(12, 12, 1.4))]


@icon("default-browser", "Default web browser", duotone=True)
def default_browser(g):
    # Browser globe marked with a check badge.
    check = g.line((14.6, 17.4), (16.4, 19.2), (20.0, 15.2))
    return [
        S(g.circle(11.0, 11.0, 8.2)),
        L(g.line((4.4, 11.0), (17.6, 11.0)), "cut"),
        F(g.circle(17.2, 17.2, 4.8)),
        L(check, "hole"),
    ]


@icon("spelling", "Spell checking")
def spelling(g):
    # Check mark over a wavy spelling underline (letter-free, per IconGuide section 2).
    check = g.line((6.2, 9.6), (10.2, 13.6), (17.8, 5.6))
    wave = g.path("M3.5 18.6Q5.8 16.2 8.0 18.6T12.5 18.6T17.0 18.6T20.5 18.6")
    return [L(check), L(wave)]


@icon("languages", "Languages and dictionaries", duotone=True)
def languages(g):
    # Globe with meridian arcs, distinct from `translate` (two speech bubbles).
    meridian = g.path("M12 2.5C9.2 5.4 9.2 18.6 12 21.5M12 2.5C14.8 5.4 14.8 18.6 12 21.5")
    equator = g.line((3.0, 12.0), (21.0, 12.0))
    return [S(g.circle(12, 12, 9.5)), L(meridian + equator, "cut")]


# =====================================================================================================================
# What a submenu's rows do (every menu row has an icon: Documentation/IconGuide.md, section 5)


def _hidden_bars(g, tab_bar, top_bar):
    """The page, with a dotted line where the tab bar, the top bar or both are hidden."""
    r = 1.35 if not g.small else 1.5
    left, top = (7.5 if tab_bar else 2.5), (7.5 if top_bar else 2.5)
    dots = ""
    if tab_bar:
        dots += "".join(g.circle(3.6, y, r) for y in ((9.2, 14.5, 19.8) if top_bar else (4.2, 9.4, 14.6, 19.8)))
    if top_bar:
        dots += "".join(g.circle(x, 3.6, r) for x in ((9.2, 14.5, 19.8) if tab_bar else (4.2, 9.4, 14.6, 19.8)))
    return [P(g.rect(left, top, 21.5 - left, 21.5 - top, 3.2)), P(dots)]


@icon("compact-mode", "Compact mode: the bars tuck away and the page has the window")
def compact_mode(g):
    return [
        P(g.rect(2.5, 4, 19, 16, 3.5)),
        L(g.line((8.2, 4), (8.2, 20)) + g.line((16.4, 8.8), (13.2, 12), (16.4, 15.2)), "hole"),
    ]


@icon("hide-tab-bar", "Hide the tab bar in compact mode")
def hide_tab_bar(g):
    return _hidden_bars(g, True, False)


@icon("hide-top-bar", "Hide the top bar in compact mode")
def hide_top_bar(g):
    return _hidden_bars(g, False, True)


@icon("hide-both", "Hide the tab bar and the top bar in compact mode")
def hide_both(g):
    return _hidden_bars(g, True, True)


@icon("summarize", "Summarise: long text made into a few points")
def summarize(g):
    star = g.path(
        "M16.6 10.6c.2 0 .4.1.5.4l.8 2.3a4 4 0 0 0 2.4 2.4l2.3.8c.5.2.5.8 0 1l-2.3.8a4 4 0 0 0-2.4 2.4l-.8 2.3"
        "c-.2.5-.8.5-1 0l-.8-2.3a4 4 0 0 0-2.4-2.4l-2.3-.8c-.5-.2-.5-.8 0-1l2.3-.8a4 4 0 0 0 2.4-2.4l.8-2.3"
        "c.1-.3.3-.4.5-.4z"
    )
    lines = g.line((3.5, 4.5), (20.5, 4.5)) + g.line((3.5, 9.5), (12, 9.5)) + g.line((3.5, 14.5), (8, 14.5))
    return [L(lines), P(star)]


def _text_beside(g):
    return g.line((3.5, 5), (12.5, 5)) + g.line((3.5, 12), (12.5, 12)) + g.line((3.5, 19), (12.5, 19))


@icon("make-longer", "Make the text longer")
def make_longer(g):
    ends = head(g, (18.5, 3.6), 0, 4.6) + head(g, (18.5, 20.4), 180, 4.6)
    return [L(_text_beside(g) + g.line((18.5, 4.4), (18.5, 19.6)) + ends)]


@icon("make-shorter", "Make the text shorter")
def make_shorter(g):
    down = g.line((18.5, 2.8), (18.5, 9)) + head(g, (18.5, 9.8), 180, 4.4)
    up = g.line((18.5, 21.2), (18.5, 15)) + head(g, (18.5, 14.2), 0, 4.4)
    return [L(_text_beside(g) + down + up)]


@icon("reply", "Write a reply")
def reply(g):
    return [
        P(bubble(g)),
        L(g.line((8, 10.5), (16.2, 10.5)) + head(g, (7.6, 10.5), 270, 4.6), "hole"),
    ]


@icon("fact-check", "Check whether something is true")
def fact_check(g):
    return [
        P(g.circle(10.5, 10.5, 8)),
        L(g.line((6.9, 10.7), (9.5, 13.3), (14.2, 7.9)), "hole"),
        L(g.line((17.2, 17.2), (20.8, 20.8))),
    ]


@icon("extract-text", "Copy the text out of a picture")
def extract_text(g):
    corners = (
        g.line((3.5, 7.5), (3.5, 3.5), (7.5, 3.5))
        + g.line((16.5, 3.5), (20.5, 3.5), (20.5, 7.5))
        + g.line((20.5, 16.5), (20.5, 20.5), (16.5, 20.5))
        + g.line((7.5, 20.5), (3.5, 20.5), (3.5, 16.5))
    )
    return [L(corners + g.line((8, 9.6), (16, 9.6)) + g.line((8, 14.4), (13, 14.4)))]


@icon("compare", "Compare one with another")
def compare(g):
    # A pair of scales.
    pans = g.path("M1.8 13.2h8.4a4.2 4.2 0 0 1-8.4 0z") + g.path("M13.8 13.2h8.4a4.2 4.2 0 0 1-8.4 0z")
    return [
        P(pans),
        L(g.line((12, 3.4), (12, 20.6)) + g.line((8, 20.6), (16, 20.6)) + g.line((6, 13), (6, 6), (18, 6), (18, 13))),
    ]


@icon("tone", "The tone of a piece of writing")
def tone(g):
    return [
        P(g.circle(12, 12, 9.4)),
        H(g.circle(8.6, 9.8, 1.4) + g.circle(15.4, 9.8, 1.4)),
        L(g.path("M7.8 14.4c1 1.7 2.5 2.6 4.2 2.6s3.2-.9 4.2-2.6"), "hole"),
    ]


@icon("last-hour", "The last hour")
def last_hour(g):
    return [P(g.circle(12, 12, 9.4)), H(g.sector(12, 12, 6.8, 0, 60))]


@icon("last-12-hours", "The last twelve hours")
def last_12_hours(g):
    return [P(g.circle(12, 12, 9.4)), H(g.sector(12, 12, 6.8, 0, 180))]


def _calendar(g, days):
    return [
        P(g.rect(3, 4.5, 18, 17, 3.5)),
        L(g.line((7.8, 2.6), (7.8, 6)) + g.line((16.2, 2.6), (16.2, 6))),
        L(g.line((3, 9.4), (21, 9.4)), "hole"),
        H(days),
    ]


@icon("today", "Today")
def today(g):
    return _calendar(g, g.circle(12, 15.6, 2.4))


@icon("last-week", "The last week")
def last_week(g):
    return _calendar(g, g.rect(6, 14, 12, 3.2, 1.6, snap=False))


@icon("last-month", "The last month")
def last_month(g):
    days = "".join(g.circle(x, y, 1.25) for y in (13.7, 17.7) for x in (7.6, 12, 16.4))
    return _calendar(g, days)


@icon("clean", "Clear out what has piled up: old history, unused memory")
def clean(g):
    # A broom.
    bristles = g.path("M8.4 9.6l6 6c-.4 2.9-2.3 5-5.2 6.1-.6.2-1.2.1-1.7-.3L2.6 16.500c-.4-.5-.5-1.1-.3-1.700C3.4 11.9 5.5 10 8.4 9.600z")
    return [
        L(g.line((20.6, 3.4), (13.2, 10.8))),
        P(bristles),
        L(g.line((9.6, 7.4), (16.6, 14.4)), "front"),
    ]


@icon("tree", "A tree of nested parts, such as a page's elements")
def tree(g):
    return [
        L(g.line((6, 6), (6, 18.5), (13, 18.5)) + g.line((6, 11.5), (13, 11.5))),
        P(g.rect(2.5, 2.5, 9, 5, 1.8) + g.rect(12.5, 9, 9, 5, 1.8) + g.rect(12.5, 16, 9, 5, 1.8)),
    ]


@icon("graph", "Things and the links between them")
def graph(g):
    return [
        L(g.line((12, 5.5), (5.5, 18), (18.5, 18), (12, 5.5))),
        P(g.circle(12, 5.5, 3.3) + g.circle(5.5, 18, 3.3) + g.circle(18.5, 18, 3.3)),
    ]


@icon("page-layout", "How a page's boxes are laid out")
def page_layout(g):
    return [
        P(g.rect(2.5, 3.5, 19, 5, 1.8) + g.rect(2.5, 10.5, 6, 10, 1.8) + g.rect(10.5, 10.5, 11, 10, 1.8)),
    ]


@icon("text-cursor", "The text cursor")
def text_cursor(g):
    stem = g.line((12, 5.6), (12, 18.4))
    ends = g.path("M8 3.500c2 0 4 .6 4 2.4 0-1.8 2-2.4 4-2.400M8 20.500c2 0 4-.6 4-2.4 0 1.8 2 2.4 4 2.4")
    return [L(stem + ends)]


@icon("devices", "Another browser or device")
def devices(g):
    return [
        P(g.rect(2, 3.5, 17.5, 12.5, 3)),
        L(g.line((6.5, 20), (11, 20))),
        F(g.rect(14, 9, 8, 12.5, 2.4)),
    ]


def _contrast_disc(g):
    return [L(g.circle(12, 12, 8.6)), P(g.path("M12 6.4a5.6 5.6 0 0 1 0 11.200z"))]


@icon("contrast", "Contrast")
def contrast(g):
    return _contrast_disc(g)


@icon("contrast-less", "Less contrast")
def contrast_less(g):
    return [*_contrast_disc(g), *badge(g, "minus")]


@icon("contrast-more", "More contrast")
def contrast_more(g):
    return [*_contrast_disc(g), *badge(g, "plus")]


@icon("motion", "Movement and animations")
def motion(g):
    return [
        P(g.circle(15, 12, 6.5)),
        L(g.line((2.5, 7.5), (6.5, 7.5)) + g.line((2.5, 12), (5, 12)) + g.line((2.5, 16.5), (6.5, 16.5))),
    ]


@icon("motion-off", "Less movement")
def motion_off(g):
    return [*motion(g), slash(g)]


@icon("no-preference", "Nothing chosen")
def no_preference(g):
    return [L("".join(g.arc(12, 12, 8.6, a, a + 36) for a in range(12, 372, 60)))]


@icon("explain", "Explain something in plain words")
def explain(g):
    # A lamp that has just come on.
    bulb = g.path("M12 6.200a5.8 5.8 0 0 1 3.5 10.400c-.5.4-.8.9-.8 1.500v.100H9.300v-.100c0-.6-.3-1.1-.8-1.500A5.8 5.8 0 0 1 12 6.200z")
    rays = g.line((12, 1.8), (12, 3)) + g.line((3.6, 5), (4.7, 6)) + g.line((20.4, 5), (19.3, 6))
    return [P(bulb), L(g.line((10, 21.2), (14, 21.2)) + rays)]


@icon("define", "What a word means")
def define(g):
    # A dictionary: closed, a word on its cover.
    return [
        P(g.rect(4, 2.5, 16, 19, 3)),
        L(g.line((4, 17), (20, 17)), "hole"),
        L(g.line((8.5, 7.5), (15.5, 7.5)) + g.line((8.5, 11.5), (12.5, 11.5)), "hole"),
    ]


@icon("tone-formal", "A formal tone")
def tone_formal(g):
    # A necktie.
    knot = g.poly([(8.8, 2.5), (15.2, 2.5), (13.8, 7), (10.2, 7)], [1, 1, 0.6, 0.6])
    tie = g.poly([(10.2, 8.9), (13.8, 8.9), (16.2, 17.8), (12, 21.8), (7.8, 17.8)], [0.6, 0.6, 1, 1, 1])
    return [P(knot + tie)]


@icon("tone-friendly", "A friendly tone")
def tone_friendly(g):
    return [P(g.path("M12 20.600c-.4 0-.8-.1-1.1-.4C6 16.3 2.6 13 2.6 9.1 2.6 6.2 4.8 4 7.6 4c1.7 0 3.3.8 4.4 2.200C13.1 4.8 14.7 4 16.4 4c2.8 0 5 2.2 5 5.1 0 3.9-3.4 7.2-8.3 11.1-.3.3-.7.4-1.1.4z"))]


@icon("tone-confident", "A confident tone")
def tone_confident(g):
    # A flag on a summit.
    return [
        P(g.poly([(2, 21), (12, 10.5), (22, 21)], [1.6, 1.4, 1.6])),
        L(g.line((12, 11), (12, 3))),
        P(g.poly([(12, 2.4), (18.5, 4.9), (12, 7.4)], [0.4, 0.8, 0.4])),
    ]


@icon("tone-casual", "A casual tone")
def tone_casual(g):
    # A mug.
    return [
        P(g.rect(3.5, 8, 12.5, 12.5, (1.6, 1.6, 4.4, 4.4))),
        L(g.path("M16 10.800h1.600a2.9 2.9 0 0 1 0 5.800H16") + g.line((7.2, 2.8), (7.2, 5)) + g.line((12.2, 2.8), (12.2, 5))),
    ]


@icon("display-list", "What a page paints, in order")
def display_list(g):
    top = g.poly([(12, 2.5), (21.5, 7.5), (12, 12.5), (2.5, 7.5)], [1.4, 1, 1.4, 1])
    return [P(top), L(g.line((3.4, 12.2), (12, 16.7), (20.6, 12.2)) + g.line((3.4, 16.7), (12, 21.2), (20.6, 16.7)))]


@icon("developer", "Tools for people who make browsers and pages")
def developer(g):
    left = g.path("M8.5 3.500H8a2.5 2.5 0 0 0-2.5 2.500v3A2.5 2.5 0 0 1 3 12a2.5 2.5 0 0 1 2.5 3v3A2.5 2.5 0 0 0 8 20.500h.5")
    right = g.path("M15.5 3.500h.5a2.5 2.5 0 0 1 2.5 2.500v3A2.5 2.5 0 0 0 21 12a2.5 2.5 0 0 0-2.5 3v3a2.5 2.5 0 0 1-2.5 2.500h-.5")
    return [L(left + right), P(g.circle(12, 12, 1.9))]


@icon("engine-chrome", "Pages see Chrome's engine")
def engine_chrome(g):
    spokes = "".join(g.line(polar(12, 12, 4.4, a), polar(12, 12, 9.2, a + 38)) for a in (0, 120, 240))
    return [P(g.circle(12, 12, 9.4)), L(g.circle(12, 12, 4.6) + spokes, "hole")]


@icon("engine-gecko", "Pages see Firefox's engine")
def engine_gecko(g):
    flame = g.path("M12.8 2.200c.3-.2.7 0 .7.4.3 2.7 1.7 4.2 3.1 5.9 1.5 1.7 3 3.7 3 6.500a7.6 7.6 0 0 1-15.2 0c0-2.6 1.2-4.9 2.7-6.3.3-.3.8-.1.8.3.1 1.2.5 2 1.3 2.6.2-3.9 1.2-7.2 3.6-9.400z")
    return [P(flame), H(g.path("M12.2 13.200c1.8 1.3 2.8 2.5 2.8 4a3 3 0 0 1-6 0c0-1.5 1.4-2.7 3.2-4z"))]


@icon("engine-webkit", "Pages see Safari's engine")
def engine_webkit(g):
    needle = g.poly([(16.8, 7.2), (13.7, 13.7), (7.2, 16.8), (10.3, 10.3)], [0.5, 0.8, 0.5, 0.8])
    return [P(g.circle(12, 12, 9.4)), H(needle)]


# =====================================================================================================================
# Firefox account, Sync, devices and Send Tab


def _sync_arrows(g):
    layers = [
        *arc_arrow(g, 12, 12, 7.6, 20, 155, size=5.8),
        *arc_arrow(g, 12, 12, 7.6, 200, 335, size=5.8),
    ]
    for layer in layers:
        layer.name = "sync_arrows"
    return layers


@icon("sync", "Sync across devices", motion="Activity")
def sync(g):
    return _sync_arrows(g)


@icon("sync-off", "Sync paused or disconnected", motion="StateChange")
def sync_off(g):
    return [*_sync_arrows(g), slash(g)]


@icon("send-to-device", "Send a tab or link to another device")
def send_to_device(g):
    # Rounded device screen with a crisp arrow entering from the left.
    return [
        P(g.rect(8.5, 3.0, 13.0, 18.0, 3.2)),
        H(g.rect(11.5, 6.2, 7.0, 11.6, 1.4, snap=False)),
        L(g.line((2.5, 12.0), (14.5, 12.0)) + head(g, (15.0, 12.0), 90, 4.6), "front"),
    ]


@icon("device-desktop", "Desktop computer")
def device_desktop(g):
    # Monitor on a centred stand, distinct from `this-device` (laptop).
    return [
        P(g.rect(2.5, 3.5, 19.0, 13.0, 2.8)),
        L(g.line((12.0, 16.5), (12.0, 20.0))),
        L(g.line((7.5, 20.2), (16.5, 20.2))),
    ]


@icon("device-phone", "Phone")
def device_phone(g):
    # Rounded handset with a home bar cut-out at the foot.
    bar = g.line((10.0, 18.2), (14.0, 18.2))
    return [
        P(g.rect(6.2, 2.5, 11.6, 19.0, 3.0)),
        L(bar, "hole"),
    ]


@icon("device-tablet", "Tablet")
def device_tablet(g):
    # Wider portrait slab with a centred dot at the foot.
    return [
        P(g.rect(4.2, 2.5, 15.6, 19.0, 3.0)),
        H(g.dot(12.0, 18.4, max(1.1, g.w * 0.52))),
    ]


@icon("synced-tabs", "Tabs open on other devices", duotone=True)
def synced_tabs(g):
    # A back device window paired with a front browser tab.
    return [
        S(g.rect(2.5, 3.0, 14.5, 12.5, 2.8)),
        F(g.rect(7.0, 8.5, 14.5, 12.5, 2.8)),
        H(g.rect(9.6, 11.5, 9.3, 2.2, 1.0, snap=False)),
    ]


@icon("text-layout", "Text and layout controls for Reader View")
def text_layout(g):
    # A bold heading bar above body text lines with a vertical margin rule (letter-free, per IconGuide section 2).
    return [
        P(g.rect(3.5, 4.5, 11.5, 3.2, 1.4)),
        L(g.line((3.5, 11.5), (20.5, 11.5))),
        L(g.line((3.5, 15.5), (18.5, 15.5))),
        L(g.line((3.5, 19.5), (14.5, 19.5))),
    ]


@icon("read-aloud", "Read aloud (Narrate) in Reader View", motion="Activity")
def read_aloud(g):
    # Rounded headphones: arched headband and two filled earcups.
    band = g.path("M4.8 13.0V11.2A7.2 7.2 0 0 1 19.2 11.2V13.0")
    left_cup = g.rect(3.0, 12.5, 4.2, 7.2, 2.0)
    right_cup = g.rect(16.8, 12.5, 4.2, 7.2, 2.0)
    return [L(band), P(left_cup), P(right_cup)]


@icon("align-left", "Align text left")
def align_left(g):
    return [
        L(g.line((3.5, 5.5), (20.5, 5.5))),
        L(g.line((3.5, 10.0), (15.5, 10.0))),
        L(g.line((3.5, 14.5), (19.5, 14.5))),
        L(g.line((3.5, 19.0), (13.5, 19.0))),
    ]


@icon("align-center", "Align text center")
def align_center(g):
    return [
        L(g.line((3.5, 5.5), (20.5, 5.5))),
        L(g.line((6.0, 10.0), (18.0, 10.0))),
        L(g.line((4.5, 14.5), (19.5, 14.5))),
        L(g.line((7.0, 19.0), (17.0, 19.0))),
    ]


@icon("align-right", "Align text right")
def align_right(g):
    return [
        L(g.line((3.5, 5.5), (20.5, 5.5))),
        L(g.line((8.5, 10.0), (20.5, 10.0))),
        L(g.line((4.5, 14.5), (20.5, 14.5))),
        L(g.line((10.5, 19.0), (20.5, 19.0))),
    ]


@icon("align-justify", "Justify text")
def align_justify(g):
    return [
        L(g.line((3.5, 5.5), (20.5, 5.5))),
        L(g.line((3.5, 10.0), (20.5, 10.0))),
        L(g.line((3.5, 14.5), (20.5, 14.5))),
        L(g.line((3.5, 19.0), (20.5, 19.0))),
    ]


# =====================================================================================================================
# Download file types and video quality tiers


@icon("file-pdf", "A PDF document", duotone=True)
def file_pdf(g):
    # Folded document with a notched ribbon bookmark hanging from the top edge and two crisp lines below.
    ribbon = g.poly([(8.0, 2.5), (12.8, 2.5), (12.8, 11.4), (10.4, 9.2), (8.0, 11.4)], [0.6, 0.6, 0.6, 0.4, 0.6])
    return [
        S(page_shape(g)),
        C(ribbon),
        L(g.line((8.2, 14.6), (15.8, 14.6)) + g.line((8.2, 17.8), (13.6, 17.8)), "cut"),
    ]


@icon("file-spreadsheet", "A spreadsheet or table file", duotone=True)
def file_spreadsheet(g):
    # Rounded table with a solid top header bar and a crisp 2x2 cell grid below.
    return [
        P(g.rect(2.5, 3.5, 19.0, 4.6, (3.0, 3.0, 0.8, 0.8))),
        S(g.rect(2.5, 9.6, 19.0, 10.9, (0.8, 0.8, 3.0, 3.0))),
        L(g.line((10.0, 9.6), (10.0, 20.5)) + g.line((2.5, 15.0), (21.5, 15.0)), "cut"),
    ]


@icon("file-presentation", "A slide deck or presentation file", duotone=True)
def file_presentation(g):
    # Projection screen hanging from a top bar, tripod legs below, and rising chart bars inside.
    bars = (
        g.rect(7.2, 13.0, 2.2, 2.6, 0.8, snap=False)
        + g.rect(10.9, 10.8, 2.2, 4.8, 0.8, snap=False)
        + g.rect(14.6, 9.2, 2.2, 6.4, 0.8, snap=False)
    )
    return [
        P(g.rect(2.2, 3.2, 19.6, 2.6, 1.3)),
        S(g.rect(3.6, 7.0, 16.8, 10.4, (0.8, 0.8, 2.4, 2.4))),
        C(bars),
        L(g.line((12.0, 17.6), (12.0, 21.0)) + g.line((8.2, 21.0), (12.0, 18.8), (15.8, 21.0))),
    ]


@icon("file-ebook", "An e-book or publication", duotone=True)
def file_ebook(g):
    # Closed bound book with a distinct rounded spine on the left and a notched bookmark at the top.
    bookmark = g.poly([(13.8, 2.5), (17.8, 2.5), (17.8, 10.6), (15.8, 8.8), (13.8, 10.6)], [0.4, 0.4, 0.5, 0.4, 0.5])
    return [
        P(g.rect(3.6, 2.5, 4.2, 19.0, (3.0, 0.8, 0.8, 3.0))),
        S(g.rect(9.0, 2.5, 11.4, 19.0, (0.8, 3.0, 3.0, 0.8))),
        C(bookmark),
    ]


@icon("file-package", "An application, installer or package", duotone=True, aliases=("installer", "app-package"))
def file_package(g):
    # Isometric rounded 3D package cube: solid top diamond lid above two angled side faces.
    top = g.poly([(12.0, 2.4), (20.4, 7.0), (12.0, 11.4), (3.6, 7.0)], [1.6, 1.2, 1.0, 1.2])
    body = g.poly([(3.4, 8.6), (12.0, 13.1), (20.6, 8.6), (20.6, 16.9), (12.0, 21.6), (3.4, 16.9)], [1.0, 0.8, 1.0, 1.8, 1.8, 1.8])
    return [
        P(top),
        S(body),
        L(g.line((12.0, 12.8), (12.0, 21.4)), "cut"),
    ]


@icon("file-disk", "A disk image file", duotone=True, aliases=("disk-image", "iso"))
def file_disk(g):
    # Rounded drive enclosure with a circular disk platter ring (leaving the spindle solid) and base slot.
    return [
        S(g.rect(3.8, 2.4, 16.4, 19.2, 3.4)),
        L(g.circle(12.0, 9.8, 4.4), "cut"),
        L(g.line((8.0, 18.2), (16.0, 18.2)), "cut"),
    ]


@icon("file-font", "A font or typeface file", duotone=True)
def file_font(g):
    # Filled calligraphy fountain-pen nib over a rounded collar (letter-free, per IconGuide section 2).
    nib = g.poly(
        [(12.0, 2.6), (18.8, 10.4), (15.4, 16.2), (8.6, 16.2), (5.2, 10.4)],
        [0.9, 1.6, 1.0, 1.0, 1.6],
    )
    return [
        P(nib),
        S(g.rect(7.2, 17.6, 9.6, 3.6, 1.6)),
        H(g.circle(12.0, 10.6, 1.8)),
        L(g.line((12.0, 2.8), (12.0, 9.4)), "hole", weight=max(g.weight * 0.78, 1.0)),
    ]


@icon("quality-best", "Best available video quality", duotone=True)
def quality_best(g):
    # Filled rounded crown over a solid base band: immediately reads as top/recommended pick.
    crown = g.poly(
        [(3.2, 15.8), (2.8, 7.6), (8.2, 11.4), (12.0, 5.0), (15.8, 11.4), (21.2, 7.6), (20.8, 15.8)],
        [1.4, 1.4, 0.9, 1.5, 0.9, 1.4, 1.4],
    )
    return [
        S(crown),
        P(g.rect(3.6, 17.2, 16.8, 3.0, 1.5)),
    ]


@icon("quality-uhd", "4K Ultra HD video quality (2160p)", duotone=True)
def quality_uhd(g):
    # Filled cinema clapperboard: angled striped clap bar over a rounded slate body with a play cut-out.
    top = g.poly([(3.0, 8.2), (2.4, 5.2), (20.2, 2.4), (20.8, 5.4)], [1.0, 1.2, 1.2, 1.0])
    body = g.rect(2.6, 8.8, 18.8, 12.2, (1.2, 1.2, 3.2, 3.2))
    stripes = g.line((8.2, 4.0), (10.0, 7.2)) + g.line((14.2, 3.0), (16.0, 6.2))
    return [
        P(top),
        L(stripes, "hole", weight=max(g.weight * 0.85, 1.0)),
        S(body),
        C(play_shape(g, 12.2, 14.9, 6.8)),
    ]


@icon("quality-qhd", "1440p Quad HD video quality", duotone=True)
def quality_qhd(g):
    # Four filled rounded 16:9 widescreen tiles arranged in a 2x2 Quad HD grid.
    w, h = (8.6, 6.0) if g.small else (8.8, 6.0)
    gx, gy = 2.0, 2.2
    x0, x1 = 12.0 - gx / 2.0 - w, 12.0 + gx / 2.0
    y0, y1 = 12.0 - gy / 2.0 - h, 12.0 + gy / 2.0
    return [
        P(g.rect(x0, y0, w, h, 2.0, snap=False) + g.rect(x1, y1, w, h, 2.0, snap=False)),
        S(g.rect(x1, y0, w, h, 2.0, snap=False) + g.rect(x0, y1, w, h, 2.0, snap=False)),
    ]


@icon("quality-fhd", "1080p Full HD video quality", duotone=True)
def quality_fhd(g):
    # Filled 16:9 widescreen display on a rounded stand base with a play cut-out (Full HD).
    return [
        S(g.rect(2.0, 3.2, 20.0, 13.6, 3.4)),
        C(play_shape(g, 12.2, 10.0, 7.2)),
        P(g.rect(7.2, 18.6, 9.6, 2.4, 1.2)),
    ]


@icon("quality-hd", "720p HD video quality", duotone=True)
def quality_hd(g):
    # Filled horizontal filmstrip with rounded side sprocket holes and a centered frame cut-out (HD).
    holes = ""
    for y in (7.4, 12.0, 16.6):
        holes += g.rect(4.2, y - 1.1, 2.2, 2.2, 0.8, snap=False)
        holes += g.rect(17.6, y - 1.1, 2.2, 2.2, 0.8, snap=False)
    return [
        S(g.rect(2.2, 4.0, 19.6, 16.0, 3.4)),
        H(holes),
        C(g.rect(8.2, 7.2, 7.6, 9.6, 1.6, snap=False)),
    ]


@icon("quality-sd", "480p standard definition video quality", duotone=True)
def quality_sd(g):
    # Filled classic 4:3 SD TV with rounded V-antennae on top and a play cut-out (Standard Definition).
    return [
        L(g.line((8.2, 2.8), (12.0, 6.6), (15.8, 2.8))),
        S(g.rect(3.4, 6.6, 17.2, 14.4, 3.6)),
        C(play_shape(g, 12.2, 13.8, 6.6)),
    ]


@icon("audio-mp3", "MP3 audio format", duotone=True)
def audio_mp3(g):
    # Filled vinyl audio disc with center spindle hole and twin groove arcs.
    return [
        S(g.circle(12.0, 12.0, 9.2)),
        L(g.arc(12.0, 12.0, 5.8, 18, 92) + g.arc(12.0, 12.0, 5.8, 198, 272), "cut"),
        H(g.circle(12.0, 12.0, 2.4)),
    ]


@icon("audio-m4a", "M4A (AAC) audio format", duotone=True)
def audio_m4a(g):
    # Rounded album-art square tile with a bold single eighth-note cut out.
    return [
        S(g.rect(2.8, 2.8, 18.4, 18.4, 4.6)),
        C(g.ellipse(10.0, 15.6, 2.8, 2.3)),
        L(g.line((12.4, 15.2), (12.4, 7.6), (16.8, 6.8)), "cut"),
    ]


@icon("audio-opus", "Opus high-efficiency audio format", duotone=True)
def audio_opus(g):
    # Rounded acoustic capsule with a continuous smooth sine wave cut out.
    wave = g.path("M5.8 12C7.4 7.6 9.6 7.6 12 12C14.4 16.4 16.6 16.4 18.2 12")
    return [
        S(g.rect(2.2, 5.2, 19.6, 13.6, 6.8)),
        L(wave, "cut"),
    ]


# =====================================================================================================================
# Download tiles: the details popover, Properties and the video panel


@icon("choose", "Pick one from a list")
def choose(g):
    # Control Center's mark beside a value that opens a list: up and down, close together.
    return [L(g.line((7.4, 9.4), (12, 4.8), (16.6, 9.4)) + g.line((7.4, 14.6), (12, 19.2), (16.6, 14.6)))]


@icon("by-type", "Sorted by what kind of thing it is", duotone=True)
def by_type(g):
    # One of each: a triangle, a circle and a square.
    return [
        P(g.poly([(12, 2.2), (17.4, 11.0), (6.6, 11.0)], [2.0, 2.0, 2.0])),
        S(g.circle(6.8, 17.2, 4.4)),
        S(g.rect(13.2, 13.2, 8.2, 8.2, 2.4)),
    ]


@icon("trim", "Keep only a part of a video", motion="Event")
def trim(g):
    # A trimmer around a video: two grips joined by rails.
    y0, y1 = g.snap(4.4), g.snap(19.6)
    rail = g.half
    return [
        L(g.line((5.6, y0 + rail), (18.4, y0 + rail)) + g.line((5.6, y1 - rail), (18.4, y1 - rail))),
        P(g.rect(2.2, y0, 4.6, y1 - y0, 2.0), name="grip0"),
        P(g.rect(17.2, y0, 4.6, y1 - y0, 2.0), name="grip1"),
        P(play_shape(g, 12.2, 12, 5.4 if g.small else 6.4)),
    ]


@icon("chapters", "Chapters marked in a video", motion="Event")
def chapters(g):
    # A marker standing on a timeline that is split into parts.
    y0, y1 = g.snap(17.4), g.snap(21.0)
    r = (y1 - y0) / 2
    return [
        P(g.poly([(8.2, 2.6), (15.8, 2.6), (15.8, 14.4), (12, 11.4), (8.2, 14.4)], [1.8, 1.8, 0.8, 0.6, 0.8]), name="marker"),
        P(g.rect(2.2, y0, 5.4, y1 - y0, r, snap=False), name="part0"),
        P(g.rect(9.2, y0, 5.6, y1 - y0, r, snap=False), name="part1"),
        P(g.rect(16.4, y0, 5.4, y1 - y0, r, snap=False), name="part2"),
    ]


@icon("cover-art", "The picture shown on a song or a video file", duotone=True, motion="Event")
def cover_art(g):
    # A record sliding out of its sleeve.
    return [
        S(g.circle(14.8, 12, 7.2), name="disc"),
        F(g.rect(1.8, 4.0, 14.0, 16.0, 3.2)),
        C(play_shape(g, 8.9, 12, 6.4)),
    ]


@icon("skip-sponsors", "Skip the sponsored parts of a video", motion="Event")
def skip_sponsors(g):
    # A hop over a block standing on the timeline.
    base = g.snap(20.6)
    top = g.snap(14.2)
    return [
        P(g.rect(8.6, top, 6.8, base - top, 1.8)),
        L(g.arc(12, 13.6, 8.2, -82, 62), name="hop"),
        P(solid_head(g, (20.6, 14.6), 172, 6.4), name="hop_head"),
    ]


@icon("connections", "How many connections a download uses at once", motion="Event")
def connections(g):
    # Three streams running together into one.
    return [
        L(g.path("M4.4 3.6 V6.4 C4.4 11.2 12 10 12 15"), name="flow0"),
        L(g.path("M19.6 3.6 V6.4 C19.6 11.2 12 10 12 15"), name="flow2"),
        L(g.line((12, 3.6), (12, 19.8)), name="flow1"),
        L(head(g, (12, 20.3), 180, 6.2)),
    ]


@icon("file-check", "Check that a file arrived whole", duotone=True, motion="StateChange")
def file_check(g):
    # A seal: a scalloped disc with a tick.
    points, radii = [], []
    for i in range(16):
        out = i % 2 == 0
        points.append(polar(12, 12, 10.4 if out else 8.7, i * 22.5))
        radii.append(1.9 if out else 1.1)
    return [S(g.poly(points, radii)), L(g.line((7.9, 12.3), (10.7, 15.1), (16.1, 9.3)), "cut", name="tick")]


@icon("activity-log", "What happened, step by step", motion="Event")
def activity_log(g):
    # A timeline: steps down a line, the newest at the top.
    dot = 2.3
    return [
        L(g.line((5.2, 5), (5.2, 19)), weight=g.weight * 0.7),
        F(g.circle(5.2, 5, dot), name="step0"),
        F(g.circle(5.2, 12, dot), name="step1"),
        F(g.circle(5.2, 19, dot), name="step2"),
        L(g.line((11, 5), (20.6, 5)), name="step0"),
        L(g.line((11, 12), (17.6, 12)), name="step1"),
        L(g.line((11, 19), (20.6, 19)), name="step2"),
    ]


@icon("command-line", "Run a program", duotone=True)
def command_line(g):
    return [
        S(g.rect(2.2, 4.2, 19.6, 15.6, 4)),
        L(g.line((6.6, 9.0), (9.8, 12), (6.6, 15.0)), "cut"),
        L(g.line((12.6, 15.0), (17.2, 15.0)), "cut"),
    ]


@icon("open-file", "Open a finished file", duotone=True, motion="Event")
def open_file(g):
    return [
        S(page_shape(g, x=3.4, y=2.5, w=14.0, h=19.0)),
        L(g.line((12.4, 18.6), (20.6, 10.4)) + g.line((14.6, 10.4), (20.6, 10.4), (20.6, 16.4)), "front", name="out"),
    ]


@icon("playlist", "Several videos in one list", duotone=True)
def playlist(g):
    # Two more behind the one in front.
    return [
        L(g.line((7.6, 3.2), (16.4, 3.2))),
        L(g.line((5.2, 6.6), (18.8, 6.6))),
        S(g.rect(2.4, 9.8, 19.2, 11.6, 3.2)),
        C(play_shape(g, 12.2, 15.6, 6.4)),
    ]


@icon("numbered-links", "Addresses that count up, such as img001 to img120")
def numbered_links(g):
    # The number sign, leaning.
    return [L(g.line((9.6, 3.6), (7.2, 20.4)) + g.line((16.8, 3.6), (14.4, 20.4)) + g.line((4.4, 8.8), (20.6, 8.8)) + g.line((3.4, 15.2), (19.6, 15.2)))]


@icon("link-list", "Every address found in a text")
def link_list(g):
    # Rows of text, each with a link at its head.
    out = []
    for y in (5.2, 12.0, 18.8):
        out.append(P(g.rect(2.2, y - 2.3, 7.2, 4.6, 2.3, snap=False)))
        out.append(L(g.line((13.4, y), (21.0, y))))
    return out


@icon("upload", "Sending to other people", duotone=True, motion="Event")
def upload(g):
    tray = g.path(
        "M3 15.6c0-.6.5-1.1 1.1-1.1h3.3c.6 0 1.1.3 1.4.8l.4.7c.3.5.8.8 1.4.8h2.8c.6 0 1.1-.3 1.4-.8l.4-.7"
        "c.3-.5.8-.8 1.4-.8h3.3c.6 0 1.1.5 1.1 1.1V18a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3z"
    )
    return [S(tray, name="tray"), L(g.line((12, 3.8), (12, 13.4)) + g.line((7.8, 7.8), (12, 3.6), (16.2, 7.8)), "front", name="rise")]


@icon("peers", "The people a torrent is shared with", duotone=True)
def peers(g):
    # One in front, two behind.
    return [
        S(g.circle(5.4, 8.6, 2.7) + g.path("M1.2 17.4c0-2.7 1.8-4.6 4.2-4.6 1 0 1.8.3 2.5.8-1.2 1.2-1.9 2.8-1.9 4.9H2.3a1.1 1.1 0 0 1-1.1-1.1z")),
        S(g.circle(18.6, 8.6, 2.7) + g.path("M22.8 17.4c0-2.7-1.8-4.6-4.2-4.6-1 0-1.8.3-2.5.8 1.2 1.2 1.9 2.8 1.9 4.9h3.7a1.1 1.1 0 0 0 1.1-1.1z")),
        P(g.circle(12, 6.2 if g.small else 6.8, 3.4 if g.small else 3.8)),
        F(g.path("M5.8 19.6c0-3.8 2.6-6.6 6.2-6.6s6.2 2.8 6.2 6.6a1.4 1.4 0 0 1-1.4 1.4H7.2a1.4 1.4 0 0 1-1.4-1.4z")),
    ]


@icon("tracker", "A server that tells a torrent who else has it", motion="Event")
def tracker(g):
    # A mast calling out to both sides.
    near = g.arc(12, 9.2, 4.6, 52, 128) + g.arc(12, 9.2, 4.6, 232, 308)
    far = g.arc(12, 9.2, 8.6, 54, 126) + g.arc(12, 9.2, 8.6, 234, 306)
    return [
        P(g.circle(12, 9.2, 2.3)),
        L(g.line((12, 11.4), (12, 20.8)) + g.line((8.4, 20.8), (15.6, 20.8))),
        L(near, name="call0"),
        L(far, name="call1"),
    ]


@icon("pieces", "The pieces a torrent is made of, and which are here", duotone=True, motion="Event")
def pieces(g):
    # Three by three, two still to come. Every piece is a whole number of pixels, so they are all alike.
    unit = 1 / g.s
    if g.display:
        size, gap = 5.8, 1.6
    else:
        size, gap = max(3, round(5.6 * g.s)) * unit, max(1, round(1.5 * g.s)) * unit
    start = 12 - (3 * size + 2 * gap) / 2
    start = start if g.display else round(start * g.s) * unit
    out = []
    for row in range(3):
        for column in range(3):
            if (row, column) in ((0, 2), (2, 1)):
                continue
            x, y = start + column * (size + gap), start + row * (size + gap)
            here = P if (row + column) % 2 == 0 else S
            out.append(here(g.rect(x, y, size, size, size * 0.28, snap=False), name=f"piece{(row + column) % 3}"))
    return out


@icon("in-order", "Download from the start on, to play while it arrives", motion="Event")
def in_order(g):
    # A play mark over a line, played part of the way.
    return [
        P(play_shape(g, 12, 7.8, 11.6)),
        L(g.line((3.2, 19.2), (20.8, 19.2))),
        F(g.circle(9.4, 19.2, 3.0), name="played"),
    ]


@icon("find-peers", "Asking other people for a torrent's file list", motion="Activity")
def find_peers(g):
    # A magnet drawing pieces in.
    return [
        P(g.path("M13.6 2.8v5.4h-2.8a3.8 3.8 0 0 0 0 7.6h2.8v5.4h-2.8a9.2 9.2 0 0 1 0-18.4z")),
        L(g.line((9.8, 2.0), (9.8, 9.0)) + g.line((9.8, 15.0), (9.8, 22.0)), "hole"),
        P(g.rect(18.4, 3.9, 3.2, 3.2, 1.1, snap=False), name="bit0"),
        P(g.rect(16.2, 10.4, 3.2, 3.2, 1.1, snap=False), name="bit1"),
        P(g.rect(18.4, 16.9, 3.2, 3.2, 1.1, snap=False), name="bit2"),
    ]


@icon("archive-locked", "An archive that needs its password", duotone=True)
def archive_locked(g):
    return [
        P(g.rect(2.5, 3.5, 19, 5.5, 2.2)),
        S(g.rect(4, 10.5, 16, 10, (1.2, 1.2, 3, 3))),
        C(g.circle(12, 14.4, 1.7) + g.rect(11.1, 14.6, 1.8, 3.6, 0.9, snap=False)),
    ]


def _eye(g):
    return [
        P(g.path("M1.9 12.7a1.5 1.5 0 0 1 0-1.4C3.9 7.4 7.7 5 12 5s8.1 2.4 10.1 6.3a1.5 1.5 0 0 1 0 1.4C20.1 16.6 16.3 19 12 19s-8.1-2.4-10.1-6.3z")),
        H(g.circle(12, 12, 4.1)),
        P(g.circle(12, 12, 2.0)),
    ]


@icon("show-text", "Show what is typed", motion="StateChange")
def show_text(g):
    return _eye(g)


@icon("hide-text", "Hide what is typed", motion="StateChange")
def hide_text(g):
    return [*_eye(g), slash(g)]


@icon("look-up-video", "Finding out what a page's video offers", duotone=True, motion="Activity")
def look_up_video(g):
    # A lens travelling over a film frame.
    lens = g.circle(15.2, 14.6, 4.7)
    return [
        S(g.rect(1.8, 3.6, 18.4, 13.6, 3.4)),
        C(play_shape(g, 9.2, 10.2, 6.2)),
        F(lens, name="lens"),
        H(g.circle(15.2, 14.6, 4.7 - g.w), name="lens"),
        L(g.line((18.8, 18.2), (21.6, 21.0)), "front", name="lens"),
    ]


# =====================================================================================================================
# Settings and the space colour picker


_DROP = "M12 2.2c.5 0 .9.2 1.200.6 3.100 3.700 5.800 7.400 5.800 11.200a7 7 0 0 1-14 0c0-3.800 2.700-7.500 5.800-11.200.3-.4.7-.6 1.200-.6z"


@icon("tint", "How strongly something is coloured, such as glass", motion="Event")
def tint(g):
    # A drop, filled part of the way up.
    level = g.path("M5.100 12.800h13.800c.1.4.1.8.1 1.200a7 7 0 0 1-14 0c0-.4 0-.8.1-1.200z")
    if g.small:
        return [P(g.path(_DROP))]
    return [
        L(g.path("M12 3.200c3.100 3.600 6 7.200 6 10.800a6 6 0 0 1-12 0c0-3.600 2.900-7.200 6-10.800z")),
        P(g.path("M7.600 13.400h8.800a4.400 4.400 0 0 1-8.800 0z") if g.display else level, name="level"),
    ]


@icon("blur", "How soft what lies behind glass looks", motion="Event")
def blur(g):
    # A disc whose far side dissolves into dots.
    dots = [
        ((14.8, 5.4), (15.4, 9.8), (15.4, 14.2), (14.8, 18.6)),
        ((19.0, 7.6), (19.6, 12.0), (19.0, 16.4)),
    ]
    sizes = (1.35, 1.0)
    layers = [P(g.sector(11.4, 12, 9.2, 180, 360))]
    for index, column in enumerate(dots):
        layers.append(P("".join(g.circle(x, y, sizes[index]) for x, y in column), name=f"part{index}"))
    return layers


@icon("transparency", "How see-through surfaces are", motion="Event")
def transparency(g):
    # The checkerboard that stands for see-through, in a rounded square.
    x0, y0, side = 3.0, 3.0, 9.0
    r = 4.0
    return [
        P(g.rect(x0, y0, side, side, (r, 0.8, 0.8, 0.8)), name="piece0"),
        P(g.rect(12.0, 12.0, side, side, (0.8, 0.8, r, 0.8)), name="piece1"),
        L(g.line((14.6, 4.0), (17.0, 4.0)) + g.arc(17.0, 7.0, 3.0, 0, 90) + g.line((20.0, 7.0), (20.0, 9.4))),
        L(g.line((4.0, 14.6), (4.0, 17.0)) + g.arc(7.0, 17.0, 3.0, 270, 180) + g.line((7.0, 20.0), (9.4, 20.0))),
    ]


@icon("adaptive-glass", "Glass that turns light or dark with what is behind it", motion="Event")
def adaptive_glass(g):
    # A bar of glass, light at one end and dark at the other, over the lines of a page.
    y0, y1 = g.snap_line(3.6), g.snap_line(20.4)
    return [
        L(g.line((5.4, y0), (18.6, y0))),
        L(g.line((5.4, y1), (13.6, y1))),
        L(g.rect(2.4, 7.6, 19.2, 8.8, 4.4, snap=False)),
        P(g.rect(12, 7.6, 9.6, 8.8, (0, 4.4, 4.4, 0), snap=False), name="part0"),
    ]


@icon("frame-rate", "How many pictures a second are drawn", motion="Event")
def frame_rate(g):
    # A picture and the ones before it.
    return [
        P(g.rect(1.8, 7.6, 2.2, 8.8, 1.1), name="part0"),
        P(g.rect(5.6, 5.8, 2.8, 12.4, 1.4), name="part1"),
        P(g.rect(10.2, 4.0, 12.0, 16.0, 3.2), name="part2"),
    ]


@icon("swipe", "Swipe across the touchpad", motion="Event")
def swipe(g):
    # Two fingertips over an arrow both ways.
    y = g.snap_line(18.6)
    return [
        P(g.rect(5.8, 2.6, 4.8, 10.4, 2.4) + g.rect(13.4, 2.6, 4.8, 10.4, 2.4), name="glide"),
        L(g.line((3.4, y), (20.6, y)) + head(g, (2.8, y), 270, 3.8) + head(g, (21.2, y), 90, 3.8)),
    ]


@icon("pinch", "Pinch the touchpad", motion="Event")
def pinch(g):
    # Two fingertips moving apart.
    return [
        P(g.circle(8.6, 15.4, 3.0), name="finger0"),
        P(g.circle(15.4, 8.6, 3.0), name="finger1"),
        L(g.line((3.0, 15.6), (3.0, 21.0), (8.4, 21.0)) + g.line((15.6, 3.0), (21.0, 3.0), (21.0, 8.4))),
    ]


@icon("edge-hover", "What shows when the pointer nears the window's edge", motion="Event")
def edge_hover(g):
    return [
        P(g.rect(2.2, 3.2, 5.8, 17.6, 2.4), name="glide"),
        P(g.poly([(11.4, 5.4), (22.0, 13.8), (17.0, 14.4), (19.4, 18.8), (17.4, 19.8), (15.0, 15.4), (11.4, 18.6)], [1.0, 1.0, 0.5, 0.7, 0.7, 0.5, 1.0])),
    ]


@icon("flash-toolbar", "A toolbar that shows for a moment", motion="Event")
def flash_toolbar(g):
    # A bar that comes down and goes back up.
    return [
        P(g.rect(2.4, 2.6, 19.2, 6.0, 3.0)),
        L(g.line((7.6, 12.0), (7.6, 20.6)) + head(g, (7.6, 21.2), 180, 4.2), name="flow0"),
        L(g.line((16.4, 21.2), (16.4, 12.6)) + head(g, (16.4, 12.0), 0, 4.2), name="flow1"),
    ]


@icon("slide-sidebar", "A sidebar that slides into view", motion="Event")
def slide_sidebar(g):
    y = g.snap_line(12)
    return [
        P(g.rect(2.4, 3.2, 7.6, 17.6, 3.0), name="glide"),
        L(g.line((13.4, y), (20.8, y)) + head(g, (21.4, y), 90, 5.0)),
    ]


@icon("media-keys", "The keys for media on a keyboard or a headset")
def media_keys(g):
    return [
        P(g.rect(2.8, 2.8, 18.4, 18.4, 5.0)),
        H(play_shape(g, 12.6, 11.4, 8.4)),
    ]


@icon("recent-tabs", "The two tabs used last", motion="Event")
def recent_tabs(g):
    # Two tabs that change places.
    return [
        P(g.rect(2.2, 2.2, 9.8, 9.8, 2.8), name="piece0"),
        P(g.rect(12.0, 12.0, 9.8, 9.8, 2.8), name="piece1"),
        *([] if g.small else [L(g.arc(14.6, 9.4, 5.2, 0, 70)), L(g.arc(9.4, 14.6, 5.2, 180, 250))]),
        P(solid_head(g, (19.8, 9.8) if not g.small else (18.2, 8.6), 180, 5.2)),
        P(solid_head(g, (4.2, 14.2) if not g.small else (5.8, 15.4), 0, 5.2)),
    ]


@icon("sleeping-tab", "A tab that is not loaded", motion="StateChange")
def sleeping_tab(g):
    # The moon is cut out of the tab, so the tab keeps its shape.
    moon = g.path("M12.500 6.900c.5-.1.8.4.5.8a3.000 3.000 0 0 0 3.300 4.500c.5-.1.9.4.6.8A4.500 4.500 0 1 1 12.500 6.900z")
    return [P(_tab_shape(g, 3.4, 3.6, 17.2, 13.4)), H(moon), L(_strip(g))]


@icon("wake-tab", "Wake a sleeping tab", motion="StateChange")
def wake_tab(g):
    # Same tab silhouette as sleeping-tab, with a rounded play glyph cut out to resume it.
    return [P(_tab_shape(g, 3.4, 3.6, 17.2, 13.4)), H(play_shape(g, 12.5, 10.3, 6.4)), L(_strip(g))]


@icon("container", "A container: its own cookies and sign-ins")
def container(g):
    # A shipping container on its hook.
    ribs = (8.2, 15.8) if g.small else (7.2, 12.0, 16.8)
    return [
        P(g.rect(2.4, 9.4, 19.2, 11.6, 2.0)),
        L("".join(g.line((x, 12.8), (x, 17.6)) for x in ribs), "hole"),
        L(g.line((5.2, 8.6), (12, 3.2)) + g.line((12, 3.2), (18.8, 8.6))),
    ]


@icon("new-tab-top", "The new tab button above the tabs", motion="Event")
def new_tab_top(g):
    y1, y2 = g.snap_line(14.4), g.snap_line(19.8)
    return [
        P(g.rect(2.4, 2.6, 19.2, 7.8, 3.4), name="marker"),
        L(g.line((12, 4.6), (12, 8.4)) + g.line((10.1, 6.5), (13.9, 6.5)), "hole", name="marker"),
        L(g.line((3.6, y1), (20.4, y1))),
        L(g.line((3.6, y2), (14.4, y2))),
    ]


@icon("video-out", "A video that leaves the page by itself", motion="Event")
def video_out(g):
    return [
        P(g.rect(1.8, 9.4, 15.0, 11.6, 3.0)),
        H(play_shape(g, 9.8, 15.2, 5.6)),
        L(arrow(g, (14.6, 9.4), (21.0, 3.0), 4.6), "front", name="out"),
    ]


@icon("add-color", "Add a colour")
def add_color(g):
    return [P(g.path(_DROP)), *badge(g, "plus")]


@icon("remove-color", "Take a colour away")
def remove_color(g):
    return [P(g.path(_DROP)), *badge(g, "minus")]


@icon("harmony", "Colours that go together", motion="Event")
def harmony(g):
    dots = [
        F(g.circle(12, 5.2, 3.5), name="piece0"),
        F(g.circle(18.4, 16.3, 3.5), name="piece1"),
        F(g.circle(5.6, 16.3, 3.5), name="piece2"),
    ]
    return dots if g.small else [L(g.circle(12, 12.6, 7.4)), *dots]


@icon("texture", "A texture over the colour", motion="Event")
def texture(g):
    # A swatch of cloth, woven both ways.
    if g.small:
        return [
            P(g.rect(2.4, 2.4, 19.2, 19.2, 5.0)),
            L(g.line((8.0, 14.4), (14.4, 8.0)), "hole", name="part0"),
            L(g.line((12.4, 17.6), (17.6, 12.4)), "hole", name="part1"),
        ]
    return [
        P(g.rect(2.6, 2.6, 18.8, 18.8, 5.0)),
        L(g.line((6.6, 11.6), (11.6, 6.6)) + g.line((6.8, 17.2), (17.2, 6.8)), "hole", name="part0"),
        L(g.line((12.4, 17.4), (17.4, 12.4)), "hole", name="part1"),
    ]
