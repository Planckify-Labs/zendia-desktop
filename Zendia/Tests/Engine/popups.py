#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that pages can open windows while an extension runs scripts in them.

Extensions such as Dark Reader and uBlock Origin run a script in the empty document a new window starts with. Zendia
once ran it while the engine was still making that document, before it was in its window. The first use of `window` then
crashed the tab, and with it the page that had opened it: Zendia 0.2.4 did so when Vercel asked GitHub for access.

    Zendia/Tests/Engine/popups.py PREFIX

PREFIX is an installed or unpacked Zendia, or `Zendia/target/release` for the last build. The check opens windows in the
ways a page can, and signs in with another site in one, on a hidden desktop with a profile of its own. That takes about
ten seconds. `run.py` cannot do this: its test runner has Ladybird's extension system, not Zendia's.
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

PAGE = f"""<!doctype html><title>Popups</title><body><script>{pages.REPORT}
const wait = ms => new Promise(done => setTimeout(done, ms));
const elsewhere = location.origin.replace('127.0.0.1', '127.0.0.2');
const WAYS = {{
  'an empty window': () => open(''),
  'a page of this site': () => open('/popup.html'),
  'a page of another site': () => open(elsewhere + '/popup.html'),
  'a small window': () => open('/popup.html', '', 'popup,width=400,height=300'),
  'a link with an opener': () => {{
    const link = Object.assign(document.createElement('a'), {{href: '/popup.html', target: 'named', rel: 'opener'}});
    document.body.append(link);
    link.click();
    return open('', 'named');
  }},
}};
const seen = popup => {{
  const root = popup?.document.documentElement;
  return ['isolated', 'main'].map(world => root?.getAttribute('data-window-user-' + world) ?? 'did not run');
}};
addEventListener('load', async () => {{
  for (const [way, openWindow] of Object.entries(WAYS)) {{
    // The scripts run before the page gets hold of the window: an ad blocker's must come first.
    const popup = openWindow();
    const [isolated, main] = seen(popup);
    report('step', {{way, isolated, main}});
    await wait(700);
    popup?.close();
  }}
  open('/popup.html', '', 'noopener');
  // As a "Sign in with ..." button does: the window goes to another site, comes back, and tells its opener.
  const answer = new Promise(done => addEventListener('message', event => done(event.data)));
  const back = encodeURIComponent(location.origin + '/signed-in.html');
  open(elsewhere + '/sign-in.html?' + back, '', 'popup,width=500,height=600');
  report('step', {{signIn: await Promise.race([answer, wait(10000)]) ?? 'the window never came back'}});
}});</script>"""

SIGN_IN = """<!doctype html><title>Sign in</title><script>
const back = decodeURIComponent(location.search.slice(1));
addEventListener('load', () => setTimeout(() => location.href = back, 300));</script>"""
SIGNED_IN = """<!doctype html><title>Signed in</title><script>
opener.postMessage(document.documentElement.dataset.windowUserMain ?? 'did not run', location.origin);
close();</script>"""


def main() -> int:
    prefix = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    leave_the_internet()
    pages.PAGES["/popups.html"] = lambda: PAGE
    pages.PAGES["/popup.html"] = lambda: "<!doctype html><title>Popup</title><p>A window"
    pages.PAGES["/sign-in.html"] = lambda: SIGN_IN
    pages.PAGES["/signed-in.html"] = lambda: SIGNED_IN
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-popups-"))
    settings = home / "profile" / "zendia"
    settings.mkdir(parents=True)
    (settings / "onboarding.conf").write_text("seen=true\n")
    (settings / "vim.conf").write_text("vim_enabled=false\nshield_enabled=false\n")
    (settings / "settings.json").write_text(json.dumps({"block_popups": False}))  # No one is there to click.
    windows, sign_in, has_crashed = [], None, False
    try:
        with Desktop() as desktop:
            arguments = ["--load-extension", str(HERE / "window-user"), server.url("/popups.html")]
            browser = Browser(desktop, prefix, home, arguments)
            try:
                deadline = time.monotonic() + 40
                while not sign_in and not has_crashed and time.monotonic() < deadline:
                    if step := server.wait("step", 0.5):
                        sign_in = step.get("signIn")
                        windows += [] if sign_in else [step]
                    has_crashed = "process crashed" in (home / "browser.log").read_text(errors="replace")
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    is_fine = sign_in == "ok" and not has_crashed
    if sign_in and sign_in != "ok":
        print(f"        signing in with another site: {sign_in}")
    for window in windows:
        for world in ("isolated", "main"):
            if window[world] != "ok":
                is_fine = False
                print(f"        {window['way']}, {world} world: {window[world]}")
    if not is_fine:
        why = "a process crashed" if has_crashed else "see above" if sign_in else "the page did not finish"
        print(f"FAILED: {why}, after {len(windows)} windows")
        return 1
    print(f"ok: an extension's scripts ran in {len(windows)} windows, and signing in with another site works")
    return 0


if __name__ == "__main__":
    sys.exit(main())
