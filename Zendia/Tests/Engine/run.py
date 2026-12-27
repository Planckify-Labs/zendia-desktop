#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Checks that pages survive an extension that reads their style sheets while the engine changes them.

Extensions such as Dark Reader read every rule the moment a style sheet appears. The engine once let them do that in
the middle of its own work on the sheet, which crashed the tab. This check loads the extension in ./style-reader, which
does the same, into Ladybird's own test pages, and fails if a page crashes. It also plays protected media, which once
crashed tabs too.

    Zendia/Tests/Engine/run.py [--full] [--build-dir DIR]

It takes a few seconds, and `Zendia/Meta/zendia.py build` runs it after each engine build. After a merge with upstream,
run it with --full, which takes about a minute and goes through every crash page and the CSS text tests.
"""
import argparse
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
PAGES = REPO / "Tests" / "LibWeb"
SUMMARY = re.compile(r"^Pass: (\d+), Fail: (\d+), Skipped: (\d+), Timeout: (\d+), Crashed: (\d+)$", re.MULTILINE)


@dataclass
class Suite:
    name: str
    pages: Path
    filter: str
    with_extension: bool = True
    # A text test may well print something else with an extension in its page. It must not crash all the same.
    only_crashes_count: bool = False


QUICK = [
    Suite("the extension reaches the pages", HERE / "pages", "Crash/style-reader-is-running.html"),
    Suite("protected media reports to its page", HERE / "pages", "Crash/encrypted-media.html", with_extension=False),
    Suite("Zendia's own watching of every page", HERE / "pages", "Text/input/*", with_extension=False),
    Suite("CSS crash pages", PAGES, "Crash/CSS/*", with_extension=False),
    Suite("CSS crash pages, with the extension", PAGES, "Crash/CSS/*"),
]
FULL = [
    *QUICK[:3],
    Suite("all crash pages", PAGES, "Crash/*", with_extension=False),
    Suite("all crash pages, with the extension", PAGES, "Crash/*"),
    Suite("CSS text tests, with the extension", PAGES, "Text/input/css/*", only_crashes_count=True),
]


def run(suite: Suite, test_web: Path, results: Path) -> bool:
    command = [str(test_web), "--test-path", str(suite.pages), "--filter", suite.filter, "--results-dir", str(results)]
    command += ["--python-executable", sys.executable, "--per-test-timeout", "20"]
    if suite.with_extension:
        command += ["--load-extension", str(HERE / "style-reader")]
    output = subprocess.run(command, cwd=REPO, stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout
    output = output.decode(errors="replace")

    summary = SUMMARY.search(output)
    if not summary:
        print(f"FAILED  {suite.name}: the test runner stopped early\n{output[-2000:]}")
        return False
    passed, failed, _, timed_out, crashed = map(int, summary.groups())
    bad = crashed if suite.only_crashes_count else failed + timed_out + crashed
    if bad or not passed:
        kinds = "Crashed" if suite.only_crashes_count else "Crashed|Timeout|Fail"
        print(f"FAILED  {suite.name}: {bad} of {passed + failed + timed_out + crashed} pages")
        for line in re.findall(rf"^(?:{kinds}): \S+/.*$", output, re.MULTILINE):
            print(f"        {line}")
        return False
    print(f"passed  {suite.name}: {passed} pages")
    return True


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--full", action="store_true", help="Every crash page and the CSS text tests")
    parser.add_argument("--build-dir", type=Path, default=REPO / "Build" / "release", help="Ladybird's build directory")
    args = parser.parse_args()

    test_web = args.build_dir / "bin" / "test-web"
    if not test_web.exists():
        print(f"There is no {test_web}. Build it with: Meta/ladybird.py build test-web")
        return 1

    results = Path(tempfile.mkdtemp(prefix="zendia-engine-check-"))
    outcomes = [
        run(suite, test_web, results / str(index)) for index, suite in enumerate(FULL if args.full else QUICK)
    ]
    if all(outcomes):
        shutil.rmtree(results, ignore_errors=True)
        return 0
    print(f"What the pages printed is in {results}/*/index.html.")
    return 1


if __name__ == "__main__":
    sys.exit(main())
