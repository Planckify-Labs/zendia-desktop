#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Records which code of the engine runs while Zendia browses, which the release build is then optimized with.

    Zendia/Meta/linux-release/build.sh instrumented
    Zendia/Meta/record_engine_profile.py --speedometer DIR

It opens the last release build of Zendia with the instrumented engine on a hidden desktop, runs Speedometer 3 and the
pages of the performance tests, and writes one merged profile to Build/linux-release/profiles. The next
`build.sh engine` picks up the newest one there. Record a new one after a merge with upstream: code that has changed
since counts as never run. It does not use the internet or the person's own Zendia.
"""

import argparse
import datetime
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ZENDIA_ROOT = Path(__file__).resolve().parents[1]
SOURCE_ROOT = ZENDIA_ROOT.parent
RELEASE = SOURCE_ROOT / "Build" / "linux-release"
IMAGE = "zendia-jammy"  # Has the llvm-profdata of the Clang that built the engine.

sys.path.insert(0, str(ZENDIA_ROOT / "Tests" / "Performance"))
import perf  # noqa: E402
from pages import Server  # noqa: E402
from virtual_desktop import Desktop  # noqa: E402


def install(prefix: Path, engine: Path) -> None:
    with tempfile.TemporaryDirectory() as other:
        # The libraries both builds share are only in the release's folder.
        joined = Path(other) / "engine"
        joined.mkdir()
        for name in ("lib", "libexec", "share"):
            (joined / name).symlink_to(engine / name)
        (joined / "vcpkg_installed").symlink_to(RELEASE / "release" / "vcpkg_installed")
        subprocess.run(
            [sys.executable, str(ZENDIA_ROOT / "Meta" / "zendia.py"), "package", "local", "--prefix", str(prefix),
             "--engine-build-dir", str(joined), "--bin-dir", f"{other}/bin", "--xdg-data-home", f"{other}/data",
             "--xdg-config-home", f"{other}/config"],
            check=True, stdout=subprocess.DEVNULL,
        )  # fmt: skip
    # Helpers in the sandbox cannot write their counts.
    hub = prefix / "libexec" / "ladybird-hub"
    hub.rename(hub.with_name("ladybird-hub-instrumented"))
    hub.write_text('#!/bin/sh\nexec "$(dirname "$0")/ladybird-hub-instrumented" --disable-sandbox "$@"\n')
    hub.chmod(0o755)


def leave(browser: perf.Browser) -> None:
    """Closes the browser and waits for its helpers: each writes its counts as it exits, and none when it is killed."""
    helpers = set(browser.processes())
    browser.desktop.input.press("ctrl+shift+w")
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline and any(Path(f"/proc/{pid}/exe").exists() for pid in helpers):
        browser.process.poll()
        time.sleep(0.1)
    left = [name for pid, name in browser.processes().items() if pid in helpers]
    if left:
        print(f"  killed, so not in the profile: {', '.join(left)}")
    kill(browser)


kill = perf.Browser.kill


def record(prefix: Path, speedometer: Path, iterations: int, raw: Path) -> None:
    perf.leave_the_internet()
    perf.Browser.kill = leave
    environment = Desktop.environment
    # Processes of the same program add to the same two files: one for each would take gigabytes.
    Desktop.environment = lambda self: environment(self) | {"LLVM_PROFILE_FILE": f"{raw}/%2m.profraw"}
    server = Server(speedometer)
    try:
        with tempfile.TemporaryDirectory(prefix="zendia-profile-") as scratch:
            for name in ("engine", "page"):
                print(f"{name}:", flush=True)
                with Desktop() as desktop:
                    session = perf.Session(desktop, server, prefix, Path(scratch) / name)
                    session.speedometer, session.iterations = speedometer, iterations
                    perf.SUITES[name](session, perf.Results())
    finally:
        server.close()


def merge(raw: Path, profiles: Path) -> Path:
    files = sorted(file for file in raw.glob("*.profraw") if file.stat().st_size)
    if not files:
        sys.exit("no process wrote its counts")
    profiles.mkdir(parents=True, exist_ok=True)
    # The build does not see a file that changes, so each has a name of its own.
    out = profiles / f"engine-{datetime.datetime.now():%Y%m%d-%H%M%S}.profdata"

    def profdata(*arguments: str) -> str:
        return subprocess.run(
            ["docker", "run", "--rm", "--network", "none", "--user", f"{os.getuid()}:{os.getgid()}",
             "-v", f"{raw}:/raw:ro", "-v", f"{profiles}:/profiles", IMAGE, "llvm-profdata", *arguments],
            check=True, stdout=subprocess.PIPE, text=True,
        ).stdout  # fmt: skip

    profdata("merge", "-o", f"/profiles/{out.name}", *(f"/raw/{file.name}" for file in files))
    total = re.search(r"Total count: (\d+)", profdata("show", f"/profiles/{out.name}"))
    if total and int(total.group(1)) < 1_000_000_000:
        out.unlink()
        sys.exit("the engine ran too little code for a profile")
    print(f"{len(files)} files of counts, {out.stat().st_size / 1e6:.0f} MB")
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--speedometer", type=Path, required=True, help="github.com/WebKit/Speedometer, release/3.1")
    parser.add_argument("--engine", type=Path, default=RELEASE / "instrumented", help="The instrumented build")
    parser.add_argument("--iterations", type=int, default=3)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="zendia-instrumented-") as folder:
        prefix, raw = Path(folder) / "zendia", Path(folder) / "raw"
        raw.mkdir()
        install(prefix, args.engine.resolve())
        record(prefix, args.speedometer, args.iterations, raw)
        print("wrote", merge(raw, RELEASE / "profiles"))


if __name__ == "__main__":
    main()
