#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of the websites an extension may run on (Documentation/ExtensionSites.md).

Runs the built browser under Xvfb with the extension in ./extension and a throwaway profile. Keys bound to the real
commands change the rules; two local sites (127.0.0.1 and 127.0.0.2) then tell which of the extension's parts reached
them: its content script in the page and in a frame of the other site, and its network rule. The extension's log tells
what it saw of the requests, navigations, tabs and cookies. The browser is started again at the end: rules must last.
Takes about a minute.

    Zendia/Tests/Extensions/site-rules/run.py [--zendia PATH] [--hub PATH] [--shots DIR] [--keep]

Build first: `cargo build --release --workspace --bins` in Zendia/, and Ladybird's Build/release.
"""
import argparse, http.server, importlib.util, json, os, re, shutil, signal, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))
spec = importlib.util.spec_from_file_location("browser_events", os.path.join(HERE, "../browser-events/run.py"))
browser_events = importlib.util.module_from_spec(spec)
spec.loader.exec_module(browser_events)

EXTENSION = "site-rules@zendia.test"
KEYS = {
    "F6": ("extension.set_site_access", {"choice": "never"}),
    "F7": ("extension.set_site_access", {"choice": "always"}),
    "F8": ("extension.set_only_listed", {"only_listed": True}),
    "F9": ("extension.choose_sites", {}),
    "F10": ("extension.set_site_access", {"choice": "on_click"}),
    "F11": ("extension.invoke_action", {}),
}
PAGE = """<!doctype html><title>%(name)s</title><p>%(name)s</p>
<script>window.blocked = true</script><script src="/blocked.js"></script>
%(frame)s
<script>
let frame = null;
addEventListener("message", (e) => { frame = e.data; });
addEventListener("load", () => setTimeout(async () => {
  const ran = document.documentElement.dataset.ran === "yes";
  if (parent !== window) return parent.postMessage({ ran, blocked: window.blocked }, "*");
  await fetch("/report", { method: "POST", body: JSON.stringify({ ran, blocked: window.blocked, frame }) });
  for (;;) {
    const next = await (await fetch("/next")).text();
    if (next) { location.href = next; return; }
    await new Promise((done) => setTimeout(done, 150));
  }
}, parent === window ? 700 : 100));
</script>"""


class Sites:
    """The two sites, on one port, and what their pages said."""

    def __init__(self):
        self.reports, self.next = [], ""
        sites = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def answer(self, body, kind="text/html"):
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Cache-Control", "no-store")
                self.send_header("Set-Cookie", "seen=yes")
                self.end_headers()
                self.wfile.write(body.encode())

            def do_GET(self):
                host = self.headers["Host"].split(":")[0]
                path = self.path.split("?")[0]
                if path == "/blocked.js":
                    return self.answer("window.blocked = false;", "text/javascript")
                if path == "/next":
                    url, sites.next = sites.next, ""
                    return self.answer(url, "text/plain")
                other = "127.0.0.2" if host == "127.0.0.1" else "127.0.0.1"
                frame = "" if path == "/frame" else f'<iframe src="http://{other}:{sites.port}/frame"></iframe>'
                self.answer(PAGE % {"name": host, "frame": frame})

            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                sites.reports.append({"site": self.headers["Host"].split(":")[0], **json.loads(body)})
                self.answer("")

            def log_message(self, *args):
                pass

        first = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = first.server_port
        for server in (first, http.server.ThreadingHTTPServer(("127.0.0.2", self.port), Handler)):
            threading.Thread(target=server.serve_forever, daemon=True).start()

    def url(self, site):
        return f"http://{site}:{self.port}/"


class Browser:
    def __init__(self, args, home, display, start):
        env = dict(os.environ)
        env.pop("WAYLAND_DISPLAY", None)
        runtime = os.path.join(home, "rt")
        os.makedirs(runtime, mode=0o700, exist_ok=True)
        env.update(DISPLAY=display, FREYA_RENDERER="software", XDG_RUNTIME_DIR=runtime,
                   DBUS_SESSION_BUS_ADDRESS="unix:path=" + os.path.join(runtime, "no-bus"),
                   XDG_CONFIG_HOME=os.path.join(home, "cfg"), XDG_DATA_HOME=os.path.join(home, "data"),
                   XDG_CACHE_HOME=os.path.join(home, "cache"), LADYBIRD_HUB=args.hub,
                   ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi")
        self.log = os.path.join(home, "browser.log")
        self.app = subprocess.Popen([args.zendia, "--load-extension", os.path.join(home, "extension"), start], env=env,
                                    stdout=open(self.log, "a"), stderr=subprocess.STDOUT, start_new_session=True)

    def saw(self, since):
        text = open(self.log, errors="replace").read()[since:]
        return re.findall(r'"ZTEST-SAW" "([^"]+)" "([^"]*)"', text)

    def mark(self):
        return len(open(self.log, errors="replace").read())

    def stop(self):
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(self.app.pid, sig)
            except ProcessLookupError:
                return
            time.sleep(1.5)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--shots", help="save screenshots here")
    parser.add_argument("--keep", action="store_true", help="keep the profile and logs")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")

    home = tempfile.mkdtemp(prefix="zendia-site-rules-")
    config = os.path.join(home, "cfg/zendia")
    os.makedirs(config)
    open(os.path.join(config, "onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(config, "vim.conf"), "w").write("vim_enabled=true\nshield_enabled=false\n")
    maps = [["n", f"<{key}>", name, {"args": {"extension_id": EXTENSION, **extra}}] for key, (name, extra) in KEYS.items()]
    json.dump({"keymaps": maps}, open(os.path.join(config, "zendia.json"), "w"))
    shutil.copytree(os.path.join(HERE, "extension"), os.path.join(home, "extension"))

    sites = Sites()
    display = f":{browser_events.free_display()}"
    width, height = browser_events.SIZE
    xvfb = subprocess.Popen(["Xvfb", display, "-screen", "0", f"{width}x{height}x24"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    user = browser_events.User(display)
    failed = []

    def check(name, got, wanted):
        ok = got == wanted
        print(f"  {name}: {'ok' if ok else f'FAIL got {got}, wanted {wanted}'}", flush=True)
        if not ok:
            failed.append(name)

    def shot(name):
        if args.shots:
            path = os.path.join(args.shots, f"{name}.png")
            subprocess.run(["import", "-display", display, "-window", "root", path], check=False)

    def report(count, seconds=25):
        end = time.time() + seconds
        while len(sites.reports) < count and time.time() < end:
            time.sleep(0.1)
        if len(sites.reports) < count:
            shot("stuck")
            raise RuntimeError("the page never reported")
        time.sleep(0.4)
        return sites.reports[-1]

    def visit(site):
        """Opens `site`; what its page and the extension say of the visit."""
        since, count = browser.mark(), len(sites.reports)
        sites.next = sites.url(site)
        return report(count + 1), browser.saw(since)

    def press(key):
        user.move(width * 2 // 3, height // 2)
        user.focus_window()
        user.keys(key)
        time.sleep(0.6)

    def reached(result):
        """Whether the extension's script ran in the page and its rule blocked there, and the same for the frame in it."""
        page, frame = result[0], result[0]["frame"] or {}
        return page["ran"], page["blocked"], frame.get("ran"), frame.get("blocked")

    def seen(result, site):
        """The kinds of things the extension saw of `site`, or of what a page there loaded."""
        return sorted({kind for kind, what in result[1] if kind != "cookies" and f"//{site}:" in what})

    a, b = "127.0.0.1", "127.0.0.2"
    everything = ["navigation", "request", "tab"]
    browser = Browser(args, home, display, sites.url(a))
    try:
        report(1)
        result = visit(a)
        check("runs everywhere at first", reached(result), (True, True, True, True))
        check("and sees it all", seen(result, a), everything)

        press("F6")
        shot("off-here")
        result = visit(a)
        check("off on a site: page, network rule and frames", reached(result), (False, False, False, False))
        check("off on a site: sees nothing of it", seen(result, a) + seen(result, b), [])
        check("off on a site: its tab has no address", ("tab", "hidden") in result[1], True)
        check("off on a site: its cookies are gone", ("cookies", f"{a}=0") in result[1], True)
        result = visit(b)
        check("still on elsewhere, but not in a frame of that site", reached(result), (True, True, False, False))
        check("still sees elsewhere", seen(result, b), everything)
        check("and its cookies", {w for k, w in result[1] if k == "cookies"}, {f"{a}=0", f"{b}=1"})

        press("F8")
        check("only some, with none listed", reached(visit(b)), (False, False, False, False))
        press("F7")
        shot("only-here")
        # Site A keeps its own "never", which counts in frames of B too.
        check("only on B", reached(visit(b)), (True, True, False, False))
        check("not on A", reached(visit(a)), (False, False, False, False))
        press("F7")
        check("A listed as well: frames of B run in it", reached(visit(a)), (True, True, True, True))
        press("F10")
        check("only when clicked: not before", reached(visit(a)), (False, False, False, False))
        press("F11")
        shot("clicked")
        check("only when clicked: then for the visit", reached(visit(a)), (True, True, True, True))
        visit(b)
        check("only when clicked: and not after it", reached(visit(a)), (False, False, False, False))
        press("F7")
        press("F9")
        time.sleep(0.8)
        for key in [*"youtu", "period", *"be", "Return"]:
            user.keys(key)
        time.sleep(0.6)
        shot("sheet")
        user.keys("Escape")
        time.sleep(0.6)
        shot("closed")

        browser.stop()
        count = len(sites.reports)
        browser = Browser(args, home, display, sites.url(a))
        report(count + 1)
        check("the rules last", reached(visit(a)), (True, True, True, True))
        rules = [json.load(open(os.path.join(folder, name))) for folder, _, names in os.walk(home) for name in names
                 if name == "permissions.json"]
        saved = [(r["siteRules"]["onlyListed"], r["siteRules"]["sites"]) for r in rules if "siteRules" in r]
        listed = {f"{a}:{sites.port}": "on", f"{b}:{sites.port}": "on", "youtu.be": "on"}
        check("and are saved, with the one typed in the panel", saved, [(True, listed)])
    except RuntimeError as error:
        print(f"  {error}")
        failed.append(str(error))
    finally:
        browser.stop()
        xvfb.terminate()
        xvfb.wait()
    if args.keep:
        print(f"kept {home}")
    else:
        shutil.rmtree(home, ignore_errors=True)
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
