#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of manifest `externally_connectable`, webpage `chrome.runtime.sendMessage` / `connect`, and
`runtime.onMessageExternal` / `onConnectExternal` (used by Chrome MV3 Proton Pass on account.proton.me).

Runs the built browser under Xvfb with the extension in ./extension, a throwaway profile, and two origins:
  - http://127.0.0.1:<port>/  (matched by externally_connectable.matches)
  - http://localhost:<port>/  (not matched; must not see chrome.runtime.sendMessage)

    Zendia/Tests/Extensions/externally-connectable/run.py [--zendia PATH] [--hub PATH] [--keep]
"""
import argparse, http.server, os, shutil, signal, subprocess, sys, tempfile, threading, time, urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))

ALLOWED_PAGE = b"""<!doctype html><title>allowed</title><script>
const report = (name, ok, detail = "") => fetch("/report?" + new URLSearchParams({ name, ok: ok ? "ok" : "FAIL", detail }));
const wait = setInterval(async () => {
  const extId = document.documentElement.dataset.extId;
  if (!extId) return;
  clearInterval(wait);
  try {
    report("webpage runtime exposed", typeof chrome === "object" && typeof chrome.runtime === "object" && typeof chrome.runtime.sendMessage === "function" && chrome.runtime.id === undefined);
    const cbRes = await new Promise((resolve) =>
      chrome.runtime.sendMessage(extId, { type: "fork", payload: "abc" }, (res) => resolve({ res, err: chrome.runtime.lastError }))
    );
    report("sendMessage callback", cbRes.err === undefined && cbRes.res && cbRes.res.type === "success" && cbRes.res.senderOk === true && cbRes.res.payload === "abc", JSON.stringify(cbRes));

    const promRes = await chrome.runtime.sendMessage(extId, { type: "probe" });
    report("sendMessage promise", promRes && promRes.authenticated === false && promRes.senderOk === true, JSON.stringify(promRes));

    const missRes = await new Promise((resolve) =>
      chrome.runtime.sendMessage("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", { type: "probe" }, (res) => resolve({ res, err: chrome.runtime.lastError }))
    );
    report("unknown extension lastError", missRes.res === undefined && missRes.err && typeof missRes.err.message === "string", JSON.stringify(missRes));

    const portRes = await new Promise((resolve, reject) => {
      const port = chrome.runtime.connect(extId, { name: "pass-channel" });
      port.onMessage.addListener((msg) => { port.disconnect(); resolve(msg); });
      port.onDisconnect.addListener(() => reject(new Error(chrome.runtime.lastError ? chrome.runtime.lastError.message : "disconnected")));
      port.postMessage({ ping: 42 });
    });
    report("connect external port", portRes && portRes.echo && portRes.echo.ping === 42 && portRes.name === "pass-channel" && portRes.senderOk === true, JSON.stringify(portRes));
  } catch (e) {
    report("unexpected error", false, String(e && e.stack ? e.stack : e));
  }
}, 100);
</script>"""

UNMATCHED_PAGE = b"""<!doctype html><title>unmatched</title><script>
const exposed = typeof chrome === "object" && chrome && typeof chrome.runtime === "object" && chrome.runtime && typeof chrome.runtime.sendMessage === "function";
fetch("/report?" + new URLSearchParams({ name: "unmatched origin hidden", ok: exposed ? "FAIL" : "ok", detail: String(exposed) }));
</script>"""

EXPECTED = [
    "webpage runtime exposed",
    "sendMessage callback",
    "sendMessage promise",
    "unknown extension lastError",
    "connect external port",
    "unmatched origin hidden",
]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")

    results = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            if url.path == "/report":
                q = urllib.parse.parse_qs(url.query)
                results[q["name"][0]] = (q["ok"][0], q.get("detail", [""])[0])
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.end_headers()
                self.wfile.write(b"ok")
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(UNMATCHED_PAGE if url.path == "/unmatched" else ALLOWED_PAGE)

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_port

    home = tempfile.mkdtemp(prefix="z-extconn-")
    os.makedirs(os.path.join(home, "cfg/zendia"))
    os.makedirs(os.path.join(home, "rt"), mode=0o700)
    open(os.path.join(home, "cfg/zendia/onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(home, "cfg/zendia/vim.conf"), "w").write("vim_enabled=false\nshield_enabled=false\n")
    read_end, write_end = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write_end), "-screen", "0", "1400x900x24"], pass_fds=[write_end],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(write_end)
    display = os.read(read_end, 16).decode().strip()
    os.close(read_end)
    env = dict(os.environ, DISPLAY=f":{display}", FREYA_RENDERER="software", XDG_RUNTIME_DIR=os.path.join(home, "rt"),
               XDG_CONFIG_HOME=os.path.join(home, "cfg"), XDG_DATA_HOME=os.path.join(home, "data"),
               XDG_CACHE_HOME=os.path.join(home, "cache"), LADYBIRD_HUB=args.hub,
               ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi")
    env.pop("WAYLAND_DISPLAY", None)
    log_path = os.path.join(home, "browser.log")
    with open(log_path, "w") as log:
        app = subprocess.Popen(
            [args.zendia, "--temporary-profile", "--load-extension", os.path.join(HERE, "extension"),
             f"http://127.0.0.1:{port}/", f"http://localhost:{port}/unmatched"],
            env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        end = time.time() + args.seconds
        while time.time() < end and app.poll() is None and len(results) < len(EXPECTED):
            time.sleep(0.25)
        for sig in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(app.pid, sig)
            except ProcessLookupError:
                break
            time.sleep(1)
        app.wait()
    xvfb.terminate()
    xvfb.wait()

    failed = []
    for name in EXPECTED:
        status, detail = results.get(name, ("MISSING", "never reported"))
        print(f"  {name}: {status} {detail if status != 'ok' else ''}")
        if status != "ok":
            failed.append(name)
    for name, (status, detail) in results.items():
        if name not in EXPECTED and status != "ok":
            print(f"  {name}: {status} {detail}")
            failed.append(name)
    if args.keep:
        print(f"kept {home}")
    else:
        shutil.rmtree(home, ignore_errors=True)
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
