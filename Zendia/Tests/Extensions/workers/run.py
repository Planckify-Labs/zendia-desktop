#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of workers and an extension's files.

An extension's own page starts workers from them (Proton Pass decrypts everything in such workers), and a website's worker
gets those files only that the extension made web-accessible. Runs the built browser once under Xvfb with the extension in
./extension, a throwaway profile and a local page. Takes about ten seconds.

    Zendia/Tests/Extensions/workers/run.py [--zendia PATH] [--hub PATH] [--keep]

Build first: `cargo build --release --workspace --bins` in Zendia/, and Ladybird's Build/release.
"""
import argparse, http.server, os, re, shutil, signal, subprocess, sys, tempfile, threading, time, urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))
OF_THE_EXTENSION = ["a classic worker", "a module worker", "a missing worker fails"]
OF_THE_PAGE = {"public.js": "public", "secret.js": "refused"}
PAGE = b"""<!doctype html><title>page</title><script>
const files = ["public.js", "secret.js"];
const wait = setInterval(() => {
  const at = document.documentElement.dataset.extension;
  if (!at) return;
  clearInterval(wait);
  const code = `onmessage = ({ data }) => { let seen; try { importScripts(data); seen = self.seen; } catch { seen = "refused"; } postMessage(seen); }`;
  for (const file of files) {
    const worker = new Worker(URL.createObjectURL(new Blob([code])));
    worker.onmessage = ({ data }) => fetch("/seen?" + new URLSearchParams({ file, data }));
    worker.postMessage(at + file);
  }
}, 100);
</script>"""


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--seconds", type=int, default=60, help="longest the browser may take")
    parser.add_argument("--keep", action="store_true", help="keep the profile and the log")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")

    seen = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            if url.path == "/seen":
                query = urllib.parse.parse_qs(url.query)
                seen[query["file"][0]] = query["data"][0]
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGE if url.path == "/" else b"")

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    home = tempfile.mkdtemp(prefix="zendia-extension-workers-")
    os.makedirs(os.path.join(home, "cfg/zendia"))
    os.makedirs(os.path.join(home, "rt"), mode=0o700)
    # Skip the first-run welcome, which covers the window.
    open(os.path.join(home, "cfg/zendia/onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(home, "cfg/zendia/vim.conf"), "w").write("vim_enabled=false\nshield_enabled=false\n")
    # Xvfb picks a free display by itself and says which.
    read_end, write_end = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write_end), "-screen", "0", "1400x900x24"], pass_fds=[write_end],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    os.close(write_end)
    display = os.read(read_end, 16).decode().strip()
    env = dict(os.environ, DISPLAY=f":{display}", FREYA_RENDERER="software", XDG_RUNTIME_DIR=os.path.join(home, "rt"),
               XDG_CONFIG_HOME=os.path.join(home, "cfg"), XDG_DATA_HOME=os.path.join(home, "data"),
               XDG_CACHE_HOME=os.path.join(home, "cache"), LADYBIRD_HUB=args.hub,
               # Never reach addons.mozilla.org: the Shield's first-run uBlock install gets a dead URL.
               ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi")
    env.pop("WAYLAND_DISPLAY", None)
    log_path = os.path.join(home, "browser.log")
    results = {}
    with open(log_path, "w") as log:
        app = subprocess.Popen([args.zendia, "--temporary-profile", "--load-extension", os.path.join(HERE, "extension"),
                                f"http://127.0.0.1:{server.server_port}/"],
                               env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        end = time.time() + args.seconds
        while time.time() < end and app.poll() is None and (len(results) < len(OF_THE_EXTENSION) or len(seen) < len(OF_THE_PAGE)):
            time.sleep(0.25)
            results = {m[1]: (m[2], m[3]) for m in
                       re.finditer(r'"ZTEST" "([^"]+)" "(ok|FAIL)" "(.*)"', open(log_path, errors="replace").read())}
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
    for name in OF_THE_EXTENSION:
        status, detail = results.get(name, ("MISSING", "never reported"))
        print(f"  extension: {name}: {status} {detail if status != 'ok' else ''}")
        if status != "ok":
            failed.append(name)
    for file, expected in OF_THE_PAGE.items():
        got = seen.get(file, "never reported")
        print(f"  website's worker loads {file}: {got}")
        if got != expected:
            failed.append(f"a website's worker and {file}")
    if args.keep:
        print(f"kept {home}")
    else:
        shutil.rmtree(home, ignore_errors=True)
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
