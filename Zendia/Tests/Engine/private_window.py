#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that every tab of a private window is private when the window opens with several addresses.

Up to 0.3.1 only the first one was. The others looked private, but the engine had made them as normal tabs: they sent
the cookies of the normal windows, and were kept in the disk cache.

    Zendia/Tests/Engine/private_window.py PREFIX

PREFIX is an installed or unpacked Zendia, or `Zendia/target/release` for the last build. The check sets a cookie in a
normal tab, then has the running browser open a normal and a private window with three addresses each, and looks which
tabs have the cookie. It runs on a hidden desktop with a profile of its own, and takes a few seconds.
"""

import shutil
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "Performance"))

import pages  # noqa: E402
from perf import Browser, leave_the_internet  # noqa: E402
from virtual_desktop import Desktop  # noqa: E402

TABS = 3

SEED = f"""<!doctype html><title>Seed</title><script>{pages.REPORT}
document.cookie = 'normal=1; max-age=3600';
addEventListener('load', () => report('seed', {{cookie: document.cookie}}));</script>"""
TAB = f"""<!doctype html><title>Tab</title><script>{pages.REPORT}
addEventListener('load', () => report('tab', {{name: location.search.slice(1), cookie: document.cookie}}));</script>"""


def cookies_of_window(browser: Browser, server: pages.Server, name: str, *arguments: str) -> dict[str, str]:
    """Opens a window with several addresses, and returns the cookies that each of its tabs has."""
    expected = {f"{name}-{number}" for number in range(1, TABS + 1)}
    browser.launch_again("--new-window", *arguments, *(server.url(f"/tab.html?{tab}") for tab in sorted(expected)))
    cookies = {}
    while expected - cookies.keys() and (report := server.wait("tab", 20)):
        # A slow tab of the window before this one may report only now.
        if report["name"] in expected:
            cookies[report["name"]] = report["cookie"]
    return cookies


def main() -> int:
    prefix = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    leave_the_internet()
    pages.PAGES["/seed.html"] = lambda: SEED
    pages.PAGES["/tab.html"] = lambda: TAB
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-private-"))
    normal, private = {}, {}
    try:
        with Desktop() as desktop:
            browser = Browser(desktop, prefix, home, [server.url("/seed.html")])
            try:
                seed = server.wait("seed", 40)
                if seed and seed["cookie"]:
                    # The normal window shows that the cookie is there to be seen.
                    normal = cookies_of_window(browser, server, "normal")
                    private = cookies_of_window(browser, server, "private", "--private")
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    if not seed or not seed["cookie"]:
        print(f"FAILED: the page that sets the cookie {'did not keep it' if seed else 'did not finish'}")
        return 1
    problems = [f"only {len(tabs)} of {TABS} tabs of the {name} window opened"
                for name, tabs in (("normal", normal), ("private", private)) if len(tabs) < TABS]  # fmt: skip
    problems += [f"{tab} lacks the cookie, so this checked nothing" for tab in sorted(normal) if not normal[tab]]
    problems += [f"{tab} has the cookie of the normal windows" for tab in sorted(private) if private[tab]]
    for problem in problems:
        print(f"FAILED: {problem}")
    if not problems:
        print(f"ok: none of the {TABS} tabs of a private window has the cookie of the normal windows")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
