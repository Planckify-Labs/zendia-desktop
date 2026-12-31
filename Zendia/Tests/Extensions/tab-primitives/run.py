#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of the tab primitives extensions use (tabs.create, duplicate, update, reload, windows.create).

Runs the built browser twice under Xvfb with the extension in ./extension and one throwaway profile: the first launch
checks a fresh start, the second the tabs the session restores without views. Each check is a `ZTEST` line in the
browser's log; any FAIL, or a check that never reports, fails the run.

    Zendia/Tests/Extensions/tab-primitives/run.py [--zendia PATH] [--hub PATH] [--keep]

Build first: `cargo build --release --workspace --bins` in Zendia/ (zendia runs the extension server beside itself,
so a stale one tests old code), and Ladybird's Build/release.
"""
import argparse, os, re, shutil, signal, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))
FRESH = ["tabs.create", "browser.tabs.create with a callback", "tabs.duplicate", "windows.create",
         "tabs.update by id from a query"]
RESTORED = FRESH + ["tabs.update on an unloaded tab", "tabs.reload on an unloaded tab"]


def free_display():
    for n in range(70, 99):
        if not os.path.exists(f"/tmp/.X{n}-lock") and not os.path.exists(f"/tmp/.X11-unix/X{n}"):
            return n
    sys.exit("no free X display")


def read_results(log_path):
    results = {}
    for line in open(log_path, errors="replace"):
        m = re.search(r'"ZTEST" "([^"]+)" "(ok|FAIL)" "(.*)"\s*$', line)
        if m:
            results[m.group(1)] = (m.group(2), m.group(3))
    return results


def launch(args, home, seconds, expected):
    disp = free_display()
    xvfb = subprocess.Popen(["Xvfb", f":{disp}", "-screen", "0", "1400x900x24"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    env = dict(os.environ)
    env.pop("WAYLAND_DISPLAY", None)
    runtime = os.path.join(home, "rt")
    os.makedirs(runtime, mode=0o700, exist_ok=True)
    env.update(DISPLAY=f":{disp}", FREYA_RENDERER="software", XDG_RUNTIME_DIR=runtime,
               XDG_CONFIG_HOME=os.path.join(home, "cfg"), XDG_DATA_HOME=os.path.join(home, "data"),
               XDG_CACHE_HOME=os.path.join(home, "cache"), LADYBIRD_HUB=args.hub,
               # Never reach addons.mozilla.org: the Shield's first-run uBlock install gets a dead URL.
               ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi")
    log_path = os.path.join(home, "browser.log")
    with open(log_path, "w") as log:
        app = subprocess.Popen([args.zendia, "--temporary-profile", "--load-extension",
                                os.path.join(HERE, "extension"), "--load-extension",
                                os.path.join(HERE, "firefox-extension"), "about:blank"],
                               env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        end = time.time() + seconds
        while time.time() < end and app.poll() is None:
            time.sleep(1)
            if all(name in read_results(log_path) for name in expected + ["phase-done"]):
                break
        # The next launch restores this one's tabs: wait for the session save (debounced) to hold the test's pages.
        session = os.path.join(home, "cfg/zendia/session.conf")
        saved_by = time.time() + 30
        while time.time() < saved_by and app.poll() is None:
            if os.path.exists(session) and "page.html?first" in open(session, errors="replace").read():
                break
            time.sleep(0.5)
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(app.pid, sig)
            except ProcessLookupError:
                break
            time.sleep(1.5)
    xvfb.terminate()
    xvfb.wait()
    return read_results(log_path), log_path


def judge(label, results, expected):
    failed = []
    for name in expected:
        status, detail = results.get(name, ("MISSING", "never reported"))
        print(f"  {label}: {name}: {status} {detail}")
        if status != "ok":
            failed.append(f"{label}: {name}")
    return failed


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--seconds", type=int, default=90, help="longest a launch may take")
    parser.add_argument("--keep", action="store_true", help="keep the profile and logs")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")
    server = os.path.join(os.path.dirname(args.zendia), "zendia-extension-server")
    if os.path.exists(server) and os.path.getmtime(server) + 3600 < os.path.getmtime(args.zendia):
        print(f"warning: {server} is older than zendia; rebuild with --workspace --bins", file=sys.stderr)

    home = tempfile.mkdtemp(prefix="zendia-tab-primitives-")
    os.makedirs(os.path.join(home, "cfg/zendia"))
    # Skip the first-run welcome, which covers the window.
    open(os.path.join(home, "cfg/zendia/onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(home, "cfg/zendia/vim.conf"), "w").write("vim_enabled=false\nshield_enabled=false\n")
    try:
        print("fresh start:")
        fresh, log1 = launch(args, home, args.seconds, FRESH)
        failed = judge("fresh", fresh, FRESH)
        print("restored session:")
        again, log2 = launch(args, home, args.seconds, RESTORED)
        failed += judge("restored", again, RESTORED)
    finally:
        if not args.keep:
            shutil.rmtree(home, ignore_errors=True)
        else:
            print(f"kept {home}")
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
