#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that Zendia and its pages follow the desktop between light and dark while the browser runs (Linux).

winit says nothing about the desktop's color scheme on Linux, so Zendia listens to the settings portal itself. A page gets
the scheme Zendia's own interface has, so what a page sees here is what the interface shows too, unless the user chose
another one for websites. That choice is the engine's setting, so this also notices if a merge from upstream changes its
name, how it is sent, or what "system" means.

    Zendia/Tests/Engine/color_scheme.py PREFIX

PREFIX is an installed or unpacked Zendia, or `Zendia/target/release` for the last build. The check changes the scheme of a
hidden desktop, with a profile of its own, and takes about 45 seconds.
"""

import json
import shutil
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "Performance"))

import pages  # noqa: E402
from perf import Browser, leave_the_internet  # noqa: E402
from virtual_desktop import Desktop  # noqa: E402

PAGE = f"""<!doctype html><title>Color scheme</title><script>{pages.REPORT}
const dark = matchMedia('(prefers-color-scheme: dark)');
const tell = () => report('scheme', {{dark: dark.matches}});
dark.addEventListener('change', tell);
addEventListener('load', tell);</script>"""

# Keys that run Zendia's commands: a theme, which websites follow again, and a scheme for websites only.
KEYS = {"f10": ("theme.set", "dark"), "f12": ("theme.set_websites", "light")}

NO_PREFERENCE, DARK, LIGHT = 0, 1, 2
NAMES = {NO_PREFERENCE: "no preference", DARK: "dark", LIGHT: "light"}


def check(theme: str, start: int, changes: list[tuple[int, bool]], starts_dark: bool) -> bool:
    """Starts Zendia with `theme` on a desktop with the scheme `start`, then goes through `changes`: each scheme, and
    whether the page is dark after it."""
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-scheme-"))
    settings = home / "profile" / "zendia"
    settings.mkdir(parents=True)
    (settings / "onboarding.conf").write_text("seen=true\n")
    (settings / "vim.conf").write_text("vim_enabled=false\nshield_enabled=false\n")
    (settings / "settings.json").write_text(json.dumps({"theme_scheme": theme}))
    is_dark, is_fine = None, True

    def settle(expected: bool, timeout: float) -> None:
        """Waits until the page is as expected, then a little longer, in case it does not stay so."""
        nonlocal is_dark
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if step := server.wait("scheme", 0.25):
                is_dark = step["dark"]
            if is_dark == expected:
                deadline = min(deadline, time.monotonic() + 1)

    def expect(what: str, expected: bool, timeout: float) -> None:
        nonlocal is_fine
        settle(expected, timeout)
        if is_dark != expected:
            is_fine = False
            seen = {None: "nothing", True: "dark", False: "light"}[is_dark]
            print(f"        theme {theme}, {what}: the page is {seen}, not {'dark' if expected else 'light'}")

    try:
        with Desktop() as desktop:
            desktop.set_color_scheme(start)
            browser = Browser(desktop, PREFIX, home, [server.url("/color-scheme.html")])
            try:
                expect(f"started with {NAMES[start]}", starts_dark, 20)
                for scheme, expected in changes:
                    desktop.set_color_scheme(scheme)
                    expect(f"changed to {NAMES[scheme]}", expected, 5)
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    return is_fine


def check_websites() -> bool:
    """Changes the scheme of websites with Zendia's command, on a light desktop with a dark theme. The profile starts with
    light websites, saved before Zendia had a setting for them: they follow the theme from the next start, once."""
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-scheme-"))
    profile = home / "profile"
    (profile / "zendia").mkdir(parents=True)
    (profile / "zendia" / "onboarding.conf").write_text("seen=true\n")
    (profile / "zendia" / "vim.conf").write_text("vim_enabled=true\nshield_enabled=false\n")
    (profile / "zendia" / "settings.json").write_text(json.dumps({"theme_scheme": "dark"}))
    keymaps = [
        ["n", f"<{key.upper()}>", command, {"args": {"scheme": scheme}}] for key, (command, scheme) in KEYS.items()
    ]
    (profile / "zendia" / "zendia.json").write_text(json.dumps({"keymaps": keymaps}))
    problems = []

    def expect(what: str, dark: bool, timeout: float) -> None:
        deadline = time.monotonic() + timeout
        seen = None
        while seen != dark and time.monotonic() < deadline:
            if step := server.wait("scheme", 0.25):
                seen = step["dark"]
        if seen != dark:
            problems.append(f"{what}: the page did not turn {'dark' if dark else 'light'}")

    def saved() -> dict:
        files = list(profile.rglob("Settings.json"))
        return json.loads(files[0].read_text()).get("appearance", {}) if files else {}

    def ask_for_light_websites_as_before() -> None:
        engine = next(iter(profile.rglob("Settings.json")))
        settings = json.loads(engine.read_text())
        settings["appearance"]["websiteColorScheme"] = "light"
        engine.write_text(json.dumps(settings))
        own = profile / "zendia" / "settings.json"
        own.write_text(json.dumps({"theme_scheme": "dark"}))

    try:
        with Desktop() as desktop:
            desktop.set_color_scheme(LIGHT)
            browser = Browser(desktop, PREFIX, home, [server.url("/color-scheme.html")])
            try:
                expect("first start", True, 20)
                time.sleep(1)
            finally:
                browser.kill()
            ask_for_light_websites_as_before()
            browser = Browser(desktop, PREFIX, home, [server.url("/color-scheme.html")])
            try:
                expect("started with light websites from before", True, 20)
                time.sleep(1)  # Until the page has the keyboard.
                for key, scheme, dark in (("f12", "light", False), ("f10", "system", True), ("f12", "light", False)):
                    before = saved()
                    desktop.input.press(key)
                    expect(f"websites set to {scheme}", dark, 5)
                    deadline = time.monotonic() + 3
                    while saved().get("websiteColorScheme") != scheme and time.monotonic() < deadline:
                        time.sleep(0.1)
                    after = saved()
                    if after.get("websiteColorScheme") != scheme:
                        problems.append(f"websites set to {scheme}: saved as {after.get('websiteColorScheme')}")
                    if before and before | {"websiteColorScheme": scheme} != after:
                        problems.append(f"websites set to {scheme}: other settings changed too, {before} to {after}")
            finally:
                browser.kill()
            browser = Browser(desktop, PREFIX, home, [server.url("/color-scheme.html")])
            try:
                expect("restarted with light websites, now chosen", False, 20)
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    for problem in problems:
        print(f"        {problem}")
    return not problems


def main() -> int:
    leave_the_internet()
    pages.PAGES["/color-scheme.html"] = lambda: PAGE
    follows = check("system", LIGHT, [(DARK, True), (LIGHT, False), (DARK, True), (NO_PREFERENCE, False)], False)
    starts_dark = check("system", DARK, [(LIGHT, False)], True)
    stays = check("dark", LIGHT, [(DARK, True), (LIGHT, True)], True)
    websites = check_websites()
    if not (follows and starts_dark and stays and websites):
        print("FAILED: see above")
        return 1
    print("ok: pages follow the desktop between light and dark, and a choice of the user stays")
    return 0


if __name__ == "__main__":
    PREFIX = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    sys.exit(main())
