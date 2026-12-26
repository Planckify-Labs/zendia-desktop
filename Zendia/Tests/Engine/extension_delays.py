#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that an extension cannot keep a page from opening, or make it take seconds.

Two things in Zendia 0.2.4 did so, and both looked like a page that loads for ever:

- A page waits for the extensions that may change its request. With one that never answered, it waited for ever.
- Dark Reader inserts rules with thousands of custom properties. The engine looked through all of the earlier ones for
  each it added, so that a rule twice as long took four times as long.

    Zendia/Tests/Engine/extension_delays.py PREFIX

PREFIX is an installed or unpacked Zendia, or `Zendia/target/release` for the last build. The check runs on a hidden
desktop with a profile of its own. Most of its time is the wait for the extension, which is ten seconds.
"""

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

# The core lets a request go on after `ANSWER_TIMEOUT_MS`, ten seconds (cgx-webext, network.rs). The page asks for the
# held one two seconds after it is done.
SHORTEST_WAIT, LONGEST_WAIT = 9, 25
FEW, MANY = 500, 8000
# How much longer a custom property may take in the long rule than in the short one. It is about 1 now, and was about 7.
MOST_GROWTH = 3

RULES = f"""<!doctype html><title>Rules</title><style id="style"></style><body><script>{pages.REPORT}
const rule = (count, value) =>
  ':root {{' + Array.from({{length: count}}, (_, i) => `--a-name-as-long-as-real-ones-${{i}}: ${{value}};`).join('') + '}}';
const microsecondsEach = count => {{
  const sheet = document.getElementById('style').sheet;
  let best = Infinity;
  for (let turn = 0; turn < 7; ++turn) {{
    const text = rule(count, `rgb(${{turn}}, 20, 30)`);
    const start = performance.now();
    for (let i = 0; i < {MANY} / count; ++i) {{
      sheet.insertRule(text, 0);
      sheet.deleteRule(0);
    }}
    best = Math.min(best, performance.now() - start);
  }}
  return best * 1000 / {MANY};
}};
addEventListener('load', () => {{
  report('step', {{few: microsecondsEach({FEW}), many: microsecondsEach({MANY})}});
  // Not at once, as the request must be the only one there is: nothing else may end its wait.
  setTimeout(() => location.href = '/held.html', 2000);
}});</script>"""
HELD = f"""<!doctype html><title>Held</title><script>{pages.REPORT}
addEventListener('load', () => report('step', {{opened: true}}));</script>"""


def main() -> int:
    prefix = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    leave_the_internet()
    pages.PAGES["/rules.html"] = lambda: RULES
    pages.PAGES["/held.html"] = lambda: HELD
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-delays-"))
    opened = None
    try:
        with Desktop() as desktop:
            arguments = ["--load-extension", str(HERE / "never-answers"), server.url("/rules.html")]
            browser = Browser(desktop, prefix, home, arguments)
            try:
                rules = server.wait("step", 40)
                start = time.monotonic()
                if rules:
                    opened = server.wait("step", LONGEST_WAIT)
                waited = time.monotonic() - start
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    if not rules:
        print("FAILED: the page with the long rules did not finish")
        return 1
    is_fine = True
    growth = rules["many"] / rules["few"]
    times = f"{rules['few']:.1f} µs for each of {FEW} custom properties, {rules['many']:.1f} µs for each of {MANY}"
    if growth > MOST_GROWTH:
        is_fine = False
        print(f"FAILED: long rules take too long to insert: {times}")
    if not opened:
        is_fine = False
        print(f"FAILED: a page whose extension never answers did not open in {LONGEST_WAIT} s")
    elif waited < SHORTEST_WAIT:
        is_fine = False
        print(f"FAILED: the extension did not hold the page ({waited:.0f} s), so this checked nothing")
    if is_fine:
        print(f"ok: {times}; a page whose extension never answers opened after {waited:.0f} s")
    return 0 if is_fine else 1


if __name__ == "__main__":
    sys.exit(main())
