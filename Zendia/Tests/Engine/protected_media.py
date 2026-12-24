#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that an installed Zendia plays protected media without crashing the tab.

It opens pages/Crash/encrypted-media.html, which `run.py` tests with the engine of the last build, in the programs people
get: they are built on another system, by another compiler, and that alone can turn a crash that hides here into one that
shows there. Zendia 0.2.0 was released with such a crash in music players.

    Zendia/Tests/Engine/protected_media.py PREFIX

PREFIX is an installed or unpacked Zendia. The check takes a few seconds, on a hidden desktop with a profile of its own.
"""

import base64
import shutil
import sys
import tempfile
import time

from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "Performance"))

import pages  # noqa: E402

from perf import Browser  # noqa: E402
from perf import leave_the_internet  # noqa: E402
from virtual_desktop import Desktop  # noqa: E402

PAGE = HERE / "pages" / "Crash" / "encrypted-media.html"
TONE = "encrypted-tone.mp4"
DONE = 'document.documentElement.classList.remove("test-wait");'


def page() -> str:
    html = PAGE.read_text()
    if html.count(f'"{TONE}"') != 1 or html.count(DONE) != 1:
        sys.exit(f"{PAGE.name} has changed: this check no longer knows where it loads the tone and where it ends")
    tone = base64.b64encode((PAGE.parent / TONE).read_bytes()).decode()
    html = html.replace(f'"{TONE}"', f'"data:audio/mp4;base64,{tone}"').replace(
        DONE, "report('played', {error: null});"
    )
    failed = "addEventListener('unhandledrejection', event => report('played', {error: String(event.reason)}));"
    return html.replace("<script>", f"<script>{pages.REPORT}{failed}", 1)


def main() -> int:
    prefix = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    leave_the_internet()
    pages.PAGES["/protected-media.html"] = page
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-protected-media-"))
    result, has_crashed = None, False
    try:
        with Desktop() as desktop:
            browser = Browser(desktop, prefix, home, [server.url("/protected-media.html")])
            try:
                deadline = time.monotonic() + 40
                while not result and not has_crashed and time.monotonic() < deadline:
                    result = server.wait("played", 0.5)
                    has_crashed = "process crashed" in (home / "browser.log").read_text(errors="replace")
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    if has_crashed or not result or result["error"]:
        why = "a process crashed" if has_crashed else result["error"] if result else "the page did not finish"
        print(f"FAILED: {why}")
        return 1
    print("ok: protected media reported to its page and played")
    return 0


if __name__ == "__main__":
    sys.exit(main())
