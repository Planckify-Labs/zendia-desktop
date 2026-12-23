#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that the browser lets go of frames that are gone.

Zendia runs scripts of its own in every page and frame, in a world of their own (`PageClient::ensure_embedder_world`).
It once kept each of those worlds, and with it the whole document, until the tab closed. Speedometer, which opens a new
frame for each of its tests, then used gigabytes until its tab was ended.

    Zendia/Tests/Engine/frames.py PREFIX

PREFIX is an installed Zendia: `Zendia/Tests/Performance/perf.py install DIR` makes one from the last release build. The
check opens and removes 60 frames on a hidden desktop, which takes about 20 seconds, and counts the documents that are
still reachable.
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

FRAMES = 60
# The page, the frames' last leftovers, and those of the browser's own.
MOST_DOCUMENTS = 12

PAGE = f"""<!doctype html><title>Frames</title><body><script>{pages.REPORT}
const wait = ms => new Promise(done => setTimeout(done, ms));
addEventListener('load', async () => {{
  for (let i = 0; i < {FRAMES}; i++) {{
    const frame = document.createElement('iframe');
    frame.src = '/frame.html?' + i;
    document.body.append(frame);
    await new Promise(done => frame.onload = done);
    await wait(120);  // Zendia's own scripts reach the frame a moment after it has loaded.
    frame.remove();
  }}
  await wait(1500);
  internals.gc();
  await wait(200);
  const count = {{Document: 0, ExtensionWorld: 0}};
  for (const allocator of JSON.parse(internals.heapCensus()).allocators)
    for (const name in count) count[name] += allocator.classes[name]?.live_cells ?? 0;
  report('frames', count);
}});</script>"""


def main() -> int:
    prefix = Path(sys.argv[1]).resolve() if len(sys.argv) == 2 else sys.exit(__doc__)
    leave_the_internet()
    pages.PAGES["/frames.html"] = lambda: PAGE
    pages.PAGES["/frame.html"] = lambda: "<!doctype html><title>Frame</title><p>A frame<script>var kept = {};</script>"
    server = pages.Server()
    home = Path(tempfile.mkdtemp(prefix="zendia-frames-"))
    try:
        with Desktop() as desktop:
            browser = Browser(desktop, prefix, home, ["--expose-internals-object", server.url("/frames.html")])
            try:
                report = server.wait("frames", 60)
            finally:
                browser.kill()
    finally:
        server.close()
        shutil.rmtree(home, ignore_errors=True)
    if not report:
        print("FAILED: the page did not finish")
        return 1
    is_fine = report["Document"] <= MOST_DOCUMENTS
    print(
        f"{'ok' if is_fine else 'FAILED'}: {report['Document']} documents and {report['ExtensionWorld']} worlds "
        f"are left after {FRAMES} frames"
    )
    return 0 if is_fine else 1


if __name__ == "__main__":
    sys.exit(main())
