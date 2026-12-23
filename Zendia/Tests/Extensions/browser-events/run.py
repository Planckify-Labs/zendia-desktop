#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of what extensions learn of the browser and change in it: bookmarks, cookie changes, notifications,
offscreen pages and idle time.

Runs the built browser once under Xvfb with the extension in ./extension and a throwaway profile that has bookmarks. The
extension prints a `ZTEST` line for each check, and asks with `ZTEST-WANT` for what only a user does; this script then
moves the pointer, clicks or types through XTEST. Takes about a minute, mostly the wait to be idle.

    Zendia/Tests/Extensions/browser-events/run.py [--zendia PATH] [--hub PATH] [--keep]

Build first: `cargo build --release --workspace --bins` in Zendia/, and Ladybird's Build/release.
"""
import argparse, ctypes, http.server, json, os, re, shutil, signal, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))
CHECKS = ["the user's bookmarks", "bookmarks.create", "bookmarks move, update, removeTree",
          "cookies.onChanged for an extension's cookie", "cookies.onChanged for a page's cookie",
          "offscreen.createDocument", "notifications", "a notification's button", "the user's own bookmark edit",
          "idle.onStateChanged"]
SIZE = (1400, 900)
# The second button of the only notification, in the window's corner.
BUTTON = (159, 110)


class User:
    """A pointer and a keyboard for one X display."""

    def __init__(self, display):
        self.x = ctypes.CDLL("libX11.so.6")
        self.xtst = ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = ctypes.c_void_p
        self.x.XStringToKeysym.restype = ctypes.c_ulong
        self.display = ctypes.c_void_p(self.x.XOpenDisplay(display.encode()))

    def flush(self):
        self.x.XFlush(self.display)
        time.sleep(0.15)

    def move(self, x, y):
        self.xtst.XTestFakeMotionEvent(self.display, -1, x, y, 0)
        self.flush()

    def click(self, x, y):
        self.move(x - 3, y)
        self.move(x, y)
        for down in (1, 0):
            self.xtst.XTestFakeButtonEvent(self.display, 1, down, 0)
            self.flush()

    def focus_window(self):
        """Gives the window under the pointer the keyboard, as a window manager would."""
        root, child = ctypes.c_ulong(), ctypes.c_ulong()
        ints = [ctypes.byref(ctypes.c_int()) for _ in range(5)]
        self.x.XDefaultRootWindow.restype = ctypes.c_ulong
        self.x.XQueryPointer(self.display, ctypes.c_ulong(self.x.XDefaultRootWindow(self.display)),
                             ctypes.byref(root), ctypes.byref(child), *ints)
        self.x.XSetInputFocus(self.display, child, 1, ctypes.c_ulong(0))
        self.flush()

    def keys(self, *names):
        codes = [self.x.XKeysymToKeycode(self.display, ctypes.c_ulong(self.x.XStringToKeysym(n.encode()))) for n in names]
        for code, down in [(c, 1) for c in codes] + [(c, 0) for c in reversed(codes)]:
            self.xtst.XTestFakeKeyEvent(self.display, code, down, 0)
            self.flush()


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Set-Cookie", "from-page=yes")
        self.end_headers()
        self.wfile.write(b"<title>A page</title><p>A page")

    def log_message(self, *args):
        pass


def free_display():
    for n in range(70, 99):
        if not os.path.exists(f"/tmp/.X{n}-lock") and not os.path.exists(f"/tmp/.X11-unix/X{n}"):
            return n
    sys.exit("no free X display")


def read_log(path):
    text = open(path, errors="replace").read()
    results = {m[0]: (m[1], m[2]) for m in re.findall(r'"ZTEST" "([^"]+)" "(ok|FAIL)" "(.*)"\s*$', text, re.M)}
    return results, re.findall(r'"ZTEST-WANT" "([^"]+)"', text)


def make_profile(home):
    config = os.path.join(home, "cfg/zendia")
    os.makedirs(config)
    # Skip the first-run welcome, which covers the window.
    open(os.path.join(config, "onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(config, "vim.conf"), "w").write("vim_enabled=false\nshield_enabled=false\n")
    page = {"title": "User's own", "url": "https://user.test/", "folder_id": 1, "id": 1, "created_at_unix": 1700000000}
    inner = {**page, "title": "Inner", "url": "https://inner.test/", "folder_id": 4, "id": 2}
    folder = {"id": 4, "title": "Folder", "parent": 1}
    record = {"version": 1, "folders": [folder], "bookmarks": [page, inner]}
    json.dump(record, open(os.path.join(config, "bookmarks.json"), "w"))
    return os.path.join(config, "bookmarks.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--seconds", type=int, default=150, help="longest the run may take")
    parser.add_argument("--shots", help="save a screenshot here whenever the extension wants something")
    parser.add_argument("--keep", action="store_true", help="keep the profile and logs")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")

    home = tempfile.mkdtemp(prefix="zendia-browser-events-")
    store = make_profile(home)
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    extension = os.path.join(home, "extension")
    shutil.copytree(os.path.join(HERE, "extension"), extension)
    json.dump({"origin": f"http://127.0.0.1:{site.server_port}"}, open(os.path.join(extension, "config.json"), "w"))

    display = f":{free_display()}"
    xvfb = subprocess.Popen(["Xvfb", display, "-screen", "0", f"{SIZE[0]}x{SIZE[1]}x24"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    env = dict(os.environ)
    env.pop("WAYLAND_DISPLAY", None)
    runtime = os.path.join(home, "rt")
    os.makedirs(runtime, mode=0o700)
    # No session bus: notifications are then shown in the window, and never on the desktop of whoever runs this.
    env.update(DISPLAY=display, FREYA_RENDERER="software", XDG_RUNTIME_DIR=runtime,
               DBUS_SESSION_BUS_ADDRESS="unix:path=" + os.path.join(runtime, "no-bus"),
               XDG_CONFIG_HOME=os.path.join(home, "cfg"), XDG_DATA_HOME=os.path.join(home, "data"),
               XDG_CACHE_HOME=os.path.join(home, "cache"), LADYBIRD_HUB=args.hub,
               ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi")
    log_path = os.path.join(home, "browser.log")
    user = User(display)
    done = 0
    with open(log_path, "w") as log:
        app = subprocess.Popen([args.zendia, "--temporary-profile", "--load-extension", extension, "about:blank"],
                               env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        end = time.time() + args.seconds
        while time.time() < end and app.poll() is None:
            results, wants = read_log(log_path)
            for want in wants[done:]:
                time.sleep(1.5)
                if args.shots:
                    shot = os.path.join(args.shots, f"{done}-{want}.png")
                    subprocess.run(["import", "-display", display, "-window", "root", shot], check=False)
                if want == "button":
                    user.click(*BUTTON)
                elif want == "bookmark":
                    user.move(SIZE[0] // 3, SIZE[1] // 2)
                    user.focus_window()
                    user.keys("Control_L", "d")
                elif want == "activity":
                    user.move(SIZE[0] // 2, SIZE[1] // 2 + done)
                done += 1
            if "phase-done" in results:
                break
            time.sleep(0.3)
        time.sleep(1.5)
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(app.pid, sig)
            except ProcessLookupError:
                break
            time.sleep(1.5)
    xvfb.terminate()
    xvfb.wait()

    results, _ = read_log(log_path)
    saved = [bookmark["title"] for bookmark in json.load(open(store))["bookmarks"]]
    kept = "Kept" in saved and "User's own" in saved and "Renamed" not in saved
    results["saved to disk"] = ("ok" if kept else "FAIL", "" if kept else str(saved))
    failed = []
    for name in CHECKS + ["saved to disk"]:
        status, detail = results.get(name, ("MISSING", "never reported"))
        print(f"  {name}: {status} {detail}")
        if status != "ok":
            failed.append(name)
    if args.keep:
        print(f"kept {home}")
    else:
        shutil.rmtree(home, ignore_errors=True)
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
