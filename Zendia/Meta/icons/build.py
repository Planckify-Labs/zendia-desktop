#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Writes Zendia's icons from their drawings (Documentation/IconGuide.md).

    Meta/icons/build.py            write Base/res/icons/{ui,spaces}/<size>/<name>.svg and the Rust table
    Meta/icons/build.py --check    fail if the written files are not what the drawings give
    Meta/icons/build.py --sheet D  also render contact sheets into directory D (needs resvg and ImageMagick)
"""

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import iconkit  # noqa: E402
import interface  # noqa: E402
import spaces  # noqa: E402

ZENDIA = HERE.parents[1]
OUT = ZENDIA / "Base" / "res" / "icons"
TABLE = ZENDIA / "UI" / "Freya" / "src" / "ui" / "kit" / "icon_table.rs"
SIZES = tuple(iconkit.SIZES)

HEADER = """/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// Written by Meta/icons/build.py from the drawings in Meta/icons/. Do not edit by hand.
"""


def rust_string(text: str) -> str:
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def table_source() -> str:
    lines = [HEADER, "use super::icon_set::{IconEntry, IconMotion};", ""]

    def entries(const: str, folder: str, icons, doc: str) -> None:
        lines.append(f"/// {doc}")
        lines.append(f"pub const {const}: &[IconEntry] = &[")
        for icon in icons:
            files = ", ".join(
                f'include_bytes!("../../../../../Base/res/icons/{folder}/{size}/{icon.name}.svg")' for size in SIZES
            )
            lines.append("    IconEntry {")
            lines.append(f"        name: {rust_string(icon.name)},")
            lines.append(f"        meaning: {rust_string(icon.meaning)},")
            lines.append(f"        duotone: {'true' if icon.duotone else 'false'},")
            lines.append(f"        motion: IconMotion::{icon.motion or 'Still'},")
            lines.append(f"        files: [{files}],")
            lines.append("    },")
        lines.append("];")
        lines.append("")

    entries("ICON_TABLE", "ui", interface.ICONS, "Every interface meaning and its drawing at 12, 16, 20 and 32px.")
    entries(
        "SPACE_ICON_TABLE",
        "spaces",
        spaces.ICONS,
        "The icons people pick for a space: never used as interface icons.",
    )

    lines.append("/// Other names for a meaning: synonyms only (IconGuide.md, section 9).")
    lines.append("pub const ICON_ALIASES: &[(&str, &str)] = &[")
    for icon in interface.ICONS:
        for alias in icon.aliases:
            lines.append(f"    ({rust_string(alias)}, {rust_string(icon.name)}),")
    lines.append("];")
    lines.append("")
    lines.append("/// Names spaces were given before the redesign, and the space icon each now shows.")
    lines.append("pub const SPACE_ICON_ALIASES: &[(&str, &str)] = &[")
    for old, new in spaces.FORMER_NAMES.items():
        lines.append(f"    ({rust_string(old)}, {rust_string(new)}),")
    lines.append("];")
    lines.append("")
    return "\n".join(lines)


def rustfmt(source: str) -> str:
    """The table as `cargo fmt` would leave it, so `zendia.py check` and `--check` agree."""
    result = subprocess.run(
        ["rustfmt", "--edition", "2024", "--config-path", str(ZENDIA.parent / "rustfmt.toml"), "--emit", "stdout"],
        input=source,
        capture_output=True,
        text=True,
        check=True,
    )
    return result.stdout


def expected_files() -> dict:
    files = {}
    for folder, icons in (("ui", interface.ICONS), ("spaces", spaces.ICONS)):
        for icon in icons:
            for size in SIZES:
                files[OUT / folder / str(size) / f"{icon.name}.svg"] = iconkit.svg(icon, size)
    files[TABLE] = rustfmt(table_source())
    return files


def validate() -> None:
    names = set()
    for folder, icons in (("ui", interface.ICONS), ("spaces", spaces.ICONS)):
        seen = set()
        for icon in icons:
            assert icon.name not in seen, f"{folder}: {icon.name} is drawn twice"
            seen.add(icon.name)
            assert icon.meaning, f"{icon.name} has no meaning written down"
            for size in SIZES:
                layers = icon.layers(size)
                assert layers, f"{icon.name} draws nothing at {size}px"
                roles = {layer.role for layer in layers}
                for layer in layers:
                    assert not (layer.role == "secondary" and layer.line), f"{icon.name}: a secondary layer must be an area"
                if icon.duotone:
                    assert "secondary" in roles, f"{icon.name} is duotone but has no secondary layer"
                    assert roles & {"primary", "front", "cut"}, f"{icon.name}'s main layer is missing"
        if folder == "ui":
            names = seen
    for icon in interface.ICONS:
        for alias in icon.aliases:
            assert alias not in names, f"alias {alias} is also a meaning"
    for old, new in spaces.FORMER_NAMES.items():
        assert new in {icon.name for icon in spaces.ICONS}, f"space alias {old} -> {new}: no such space icon"


def sheet(directory: Path, only: str | None = None) -> None:
    """Contact sheets: each icon at 12, 16, 20 and 32px at 1x and 2x, and enlarged, black on white."""
    directory.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as scratch:
        scratch = Path(scratch)
        for folder, icons in (("ui", interface.ICONS), ("spaces", spaces.ICONS)):
            if only and only != folder:
                continue
            tiles = []
            for icon in icons:
                rows = []
                for zooms, cell in (((1,), 40), ((2,), 72), ((None,), 72)):
                    pngs = []
                    for size in SIZES:
                        zoom = zooms[0] or max(1, 64 // size)
                        source = OUT / folder / str(size) / f"{icon.name}.svg"
                        png = scratch / f"{folder}-{icon.name}-{size}-{cell}-{zoom}.png"
                        subprocess.run(
                            ["resvg", "--zoom", str(zoom), "--background", "white", str(source), str(png)], check=True
                        )
                        pngs.append(str(png))
                    row = scratch / f"row-{folder}-{icon.name}-{cell}-{zooms[0]}.png"
                    subprocess.run(
                        ["magick", *pngs, "-background", "white", "-gravity", "center", "-extent", f"{cell}x{cell}",
                         "+append", str(row)],
                        check=True,
                    )
                    rows.append(str(row))
                tile = scratch / f"tile-{folder}-{icon.name}.png"
                subprocess.run(
                    ["magick", *rows, "-background", "white", "-gravity", "center", "-append",
                     "-gravity", "north", "-splice", "0x14", "-gravity", "northwest", "-pointsize", "11", "-fill", "#333",
                     "-annotate", "+4+1", icon.name, "-bordercolor", "#ccc", "-border", "1", str(tile)],
                    check=True,
                )
                tiles.append(str(tile))
            per_page = 24
            for page in range(0, len(tiles), per_page):
                subprocess.run(
                    ["magick", "montage", *tiles[page : page + per_page], "-tile", "6x", "-geometry", "+4+4",
                     "-background", "white", str(directory / f"{folder}-{page // per_page + 1:02}.png")],
                    check=True,
                )


# Names that are drawn elsewhere: brand logos (IconGuide.md, section 9) and agents' emblems, which are content.
BRANDS = {
    "agent-antigravity", "agent-claude", "agent-codex", "agent-cursor", "agent-kiro", "agent-opencode", "antigravity",
    "chatgpt", "claude", "copilot", "deepseek", "gemini", "grok", "kimi", "perplexity", "chrome", "firefox",
    "discord", "figma", "github", "notion", "obsidian", "slack", "trello", "tuta", "calendar",
}

# Firefox's container icon names: the icon a synced container carries on the wire (Firefox Sync's identity records).
# Firefox only shows names from its own set, so these are protocol values, never Zendia icons.
FIREFOX_CONTAINER_ICONS = {
    "briefcase", "cart", "chill", "circle", "dollar", "fence", "fingerprint", "food", "fruit", "gift", "pet", "tree",
    "vacation",
}

# Calls that ask for an interface meaning: they must name one.
INTERFACE_USE = re.compile(
    r"""(?x)
    (?:AnimatedIcon::new|Icon::new|GlassIcon::new|IconButton::new|PanelHeaderButton::new|\.icon|colored_icon|white_icon|Named|action_btn
      |MediaButton::new\(\s*session,|TabItem::new\([^)]*?,[^)]*?,)\(?\s*"([a-z0-9/-]+)"
    """
)
# Fields that may hold an interface meaning or a space's icon (a space, a tab's stand-in favicon).
FIELD_USE = re.compile(r'\b(?:icon|favicon)[a-z_]*\s*[:=]\s*(?:Some\()?"([a-z0-9/-]+)"')


def check_uses() -> list[str]:
    """Every icon name the code asks for must be a meaning, a synonym, a space icon or a brand drawn elsewhere."""
    names = {icon.name for icon in interface.ICONS} | {a for icon in interface.ICONS for a in icon.aliases}
    space_names = {icon.name for icon in spaces.ICONS}
    roots = [ZENDIA / "UI" / "Freya" / "src", ZENDIA / "Libraries" / "BrowserCore" / "src"]
    problems = []
    function = re.compile(r"fn (\w+)")
    for root in roots:
        for path in sorted(root.rglob("*.rs")):
            if path.name in ("icon_table.rs", "flags.rs", "logos.rs"):
                continue
            current = ""
            for number, line in enumerate(path.read_text().splitlines(), 1):
                found = function.search(line)
                if found:
                    current = found.group(1)
                strict = [name for match in INTERFACE_USE.finditer(line) for name in match.groups() if name]
                loose = FIELD_USE.findall(line)
                if "icon" in current.lower():
                    found_names = re.findall(r'=> (?:Some\()?"([a-z0-9/-]+)"', line)
                    # `profiles/look.rs` returns space icons rendered via `SpaceIcon::new`.
                    if path.name == "look.rs":
                        loose += found_names
                    else:
                        strict += found_names
                for name in strict:
                    if name in names or name in BRANDS:
                        continue
                    problems.append(f"{path.relative_to(ZENDIA)}:{number}: `{name}` is not an interface meaning")
                for name in loose:
                    if name in names or name in space_names or name in BRANDS:
                        continue
                    # A synced container's icon (the sync stub) is Firefox's name for it.
                    if name in FIREFOX_CONTAINER_ICONS and "sync" in path.name:
                        continue
                    problems.append(f"{path.relative_to(ZENDIA)}:{number}: unknown icon `{name}`")
    return problems


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="Fail if the written files are out of date")
    parser.add_argument("--sheet", type=Path, help="Render contact sheets into this directory")
    parser.add_argument("--only", choices=("ui", "spaces"), help="Sheets for one set only")
    args = parser.parse_args()

    validate()
    files = expected_files()
    if args.check:
        problems = check_uses()
        for problem in problems:
            print(problem, file=sys.stderr)
        if problems:
            sys.exit(1)
        stale = [path for path, text in files.items() if not path.exists() or path.read_text() != text]
        written = {path for path in files}
        for folder in ("ui", "spaces"):
            for path in (OUT / folder).rglob("*.svg"):
                if path not in written:
                    stale.append(path)
        if stale:
            for path in stale:
                print(f"out of date: {path.relative_to(ZENDIA)}", file=sys.stderr)
            print("Run Meta/icons/build.py", file=sys.stderr)
            sys.exit(1)
        return

    for folder in ("ui", "spaces"):
        for path in (OUT / folder).rglob("*.svg") if (OUT / folder).exists() else []:
            if path not in files:
                path.unlink()
    for path, text in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        if not path.exists() or path.read_text() != text:
            path.write_text(text)
    if args.sheet:
        sheet(args.sheet, args.only)


if __name__ == "__main__":
    main()
