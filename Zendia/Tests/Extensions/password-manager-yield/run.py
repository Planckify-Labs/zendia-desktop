#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check that Zendia's built-in autofill/form-history dropdown yields cleanly to password manager
extensions via both universal DOM/overlay detection (closed shadow roots, popovers, late overlays) and
`chrome.privacy.services.*`, while staying active on normal fields (including fields with website-native inline
buttons or Web Components).

    Zendia/Tests/Extensions/password-manager-yield/run.py [--zendia PATH] [--hub PATH] [--keep]
"""
import argparse, ctypes, http.server, json, os, shutil, signal, subprocess, sys, tempfile, threading, time, urllib.parse

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "../../../.."))

PAGE_HTML = b"""<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>Password Manager Yield Test</title>
<style>
  body { margin: 0; font: 15px sans-serif; background: #f8f9fb; }
  .wrap { position: fixed; left: 80px; top: 80px; width: 640px; height: 56px; }
  #username {
    width: 100%; height: 100%; box-sizing: border-box;
    padding: 0 48px 0 14px; font-size: 16px; border: 1px solid #cbd5e1; border-radius: 8px;
  }
  /* Website-native inline icon inside the input right edge (must NOT cause a false positive). */
  .site-inline-btn {
    position: absolute; right: 10px; top: 14px; width: 28px; height: 28px;
    border: 0; border-radius: 6px; background: #e2e8f0; cursor: pointer;
  }
  /* Normal in-flow Web Component directly below the input (must NOT cause a false positive). */
  site-badge {
    display: block; position: fixed; left: 80px; top: 156px; width: 640px; height: 40px;
    line-height: 40px; padding: 0 12px; background: #eef2ff; color: #334155; border-radius: 8px;
  }
  #blur-btn {
    position: fixed; left: 80px; top: 380px; width: 640px; height: 56px;
    font-size: 15px; border: 1px solid #cbd5e1; border-radius: 8px; background: #fff;
  }
</style>
</head>
<body>
  <form id="f" onsubmit="return false;">
    <div class="wrap">
      <input id="username" name="username" type="text" placeholder="Username" autocomplete="username">
      <button type="button" class="site-inline-btn" tabindex="-1" aria-label="Show hint">i</button>
    </div>
    <site-badge>Normal page custom element below input</site-badge>
    <button id="blur-btn" type="button">Reset Focus</button>
  </form>
  <script>
    const send = (path, params) => fetch(path + "?" + new URLSearchParams(params));
    const input = document.getElementById("username");
    const blurBtn = document.getElementById("blur-btn");
    let seq = 0;

    input.addEventListener("focus", () => {
      send("/event", { kind: "focused", seq: String(++seq) });
    });
    blurBtn.addEventListener("focus", () => {
      input.value = "";
      send("/event", { kind: "blurred", seq: String(++seq) });
    });
    input.addEventListener("input", () => {
      send("/event", { kind: "value", val: input.value });
    });

    async function waitExt() {
      while (document.documentElement.dataset.pmReady !== "1") {
        await new Promise((r) => setTimeout(r, 50));
      }
      send("/event", { kind: "ready" });
    }
    waitExt();

    // Poll command queue from the test runner so the runner coordinates XTEST clicks with page state.
    async function pollCmd() {
      while (true) {
        try {
          const r = await fetch("/next-cmd");
          if (r.status === 200) {
            const cmd = await r.json();
            if (cmd.op === "mode") {
              await new Promise((resolve) => {
                const onMsg = (e) => {
                  if (e.data && e.data.type === "ztest-mode-ack") {
                    window.removeEventListener("message", onMsg);
                    resolve();
                  }
                };
                window.addEventListener("message", onMsg);
                window.postMessage({ type: "ztest-mode", mode: cmd.mode }, "*");
              });
              send("/event", { kind: "cmd-done", id: String(cmd.id) });
            } else if (cmd.op === "privacy") {
              await new Promise((resolve) => {
                const onMsg = (e) => {
                  if (e.data && e.data.type === "ztest-privacy-ack") {
                    window.removeEventListener("message", onMsg);
                    resolve();
                  }
                };
                window.addEventListener("message", onMsg);
                window.postMessage({ type: "ztest-privacy", autofillEnabled: cmd.autofillEnabled }, "*");
              });
              send("/event", { kind: "cmd-done", id: String(cmd.id) });
            } else if (cmd.op === "read") {
              send("/event", { kind: "read-done", id: String(cmd.id), val: input.value });
            }
          }
        } catch (_) {}
        await new Promise((r) => setTimeout(r, 60));
      }
    }
    pollCmd();
  </script>
</body>
</html>
"""


class User:
    def __init__(self, display):
        self.x = ctypes.CDLL("libX11.so.6")
        self.xtst = ctypes.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = ctypes.c_void_p
        self.x.XStringToKeysym.restype = ctypes.c_ulong
        self.display = ctypes.c_void_p(self.x.XOpenDisplay(display.encode()))

    def flush(self, dt=0.12):
        self.x.XFlush(self.display)
        time.sleep(dt)

    def move(self, x, y):
        self.xtst.XTestFakeMotionEvent(self.display, -1, x, y, 0)
        self.flush(0.06)

    def click(self, x, y):
        self.move(x - 3, y)
        self.move(x, y)
        for down in (1, 0):
            self.xtst.XTestFakeButtonEvent(self.display, 1, down, 0)
            self.flush(0.1)

    def focus_window(self):
        root, child = ctypes.c_ulong(), ctypes.c_ulong()
        ints = [ctypes.byref(ctypes.c_int()) for _ in range(5)]
        self.x.XDefaultRootWindow.restype = ctypes.c_ulong
        self.x.XQueryPointer(self.display, ctypes.c_ulong(self.x.XDefaultRootWindow(self.display)),
                             ctypes.byref(root), ctypes.byref(child), *ints)
        if child.value:
            self.x.XSetInputFocus(self.display, child, 1, ctypes.c_ulong(0))
        self.flush(0.1)

    def key(self, name):
        code = self.x.XKeysymToKeycode(self.display, ctypes.c_ulong(self.x.XStringToKeysym(name.encode())))
        for down in (1, 0):
            self.xtst.XTestFakeKeyEvent(self.display, code, down, 0)
            self.flush(0.12)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=os.path.join(REPO, "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=os.path.join(REPO, "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--keep", action="store_true")
    parser.add_argument("--shots", default="")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")

    events = []
    cmd_queue = []
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            if url.path == "/event":
                q = {k: v[0] for k, v in urllib.parse.parse_qs(url.query).items()}
                with lock:
                    events.append(q)
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.end_headers()
                self.wfile.write(b"ok")
                return
            if url.path == "/next-cmd":
                with lock:
                    cmd = cmd_queue.pop(0) if cmd_queue else None
                if cmd is None:
                    self.send_response(204)
                    self.end_headers()
                else:
                    body = json.dumps(cmd).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.end_headers()
                    self.wfile.write(body)
                return
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGE_HTML)

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_port

    home = tempfile.mkdtemp(prefix="z-pm-")
    prof = os.path.join(home, "profile")
    os.makedirs(os.path.join(prof, "zendia"))
    os.makedirs(os.path.join(home, "rt"), mode=0o700)
    open(os.path.join(prof, "zendia/onboarding.conf"), "w").write("seen=true\n")
    open(os.path.join(prof, "zendia/vim.conf"), "w").write("vim_enabled=false\nshield_enabled=false\n")
    now_ms = int(time.time() * 1000)
    json.dump(
        {
            "entries": [
                {
                    "field": "username",
                    "value": "sshx7k9m2",
                    "times_used": 3,
                    "first_used": now_ms,
                    "last_used": now_ms,
                }
            ]
        },
        open(os.path.join(prof, "zendia/formhistory.json"), "w"),
    )

    read_end, write_end = os.pipe()
    xvfb = subprocess.Popen(
        ["Xvfb", "-displayfd", str(write_end), "-screen", "0", "1400x900x24"],
        pass_fds=[write_end],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    os.close(write_end)
    display = os.read(read_end, 16).decode().strip()
    os.close(read_end)

    env = dict(
        os.environ,
        DISPLAY=f":{display}",
        FREYA_RENDERER="software",
        XDG_RUNTIME_DIR=os.path.join(home, "rt"),
        XDG_CONFIG_HOME=os.path.join(home, "cfg"),
        XDG_DATA_HOME=os.path.join(home, "data"),
        XDG_CACHE_HOME=os.path.join(home, "cache"),
        LADYBIRD_HUB=args.hub,
        ZENDIA_UBLOCK_INSTALL_URL="http://127.0.0.1:9/none.xpi",
    )
    env.pop("WAYLAND_DISPLAY", None)

    def wait_event(pred, timeout=15.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            with lock:
                for i, ev in enumerate(events):
                    if pred(ev):
                        return events.pop(i)
            time.sleep(0.05)
        return None

    cmd_id = 0

    def run_cmd(payload):
        nonlocal cmd_id
        cmd_id += 1
        cid = str(cmd_id)
        payload["id"] = cmd_id
        with lock:
            cmd_queue.append(payload)
        ev = wait_event(lambda e: e.get("id") == cid)
        if ev is None:
            raise RuntimeError(f"timed out waiting for cmd {payload}")
        return ev

    # Coordinates inside the 1400x900 window that reliably hit #username (top=80..136, left=80..720 + sidebar)
    # and #blur-btn (top=380..436).
    INPUT_XY = (540, 120)
    BLUR_XY = (540, 420)

    checks = []
    log_path = os.path.join(home, "browser.log")
    with open(log_path, "w") as log:
        app = subprocess.Popen(
            [
                args.zendia,
                "--profile-path",
                prof,
                "--load-extension",
                os.path.join(HERE, "extension"),
                f"http://127.0.0.1:{port}/",
            ],
            env=env,
            stdout=log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        try:
            if not wait_event(lambda e: e.get("kind") == "ready", timeout=args.seconds):
                raise RuntimeError("page/extension never became ready")
            user = User(f":{display}")
            user.move(*INPUT_XY)
            user.focus_window()

            def probe_round(label, wait_after_focus, expect_filled):
                user.click(*INPUT_XY)
                if not wait_event(lambda e: e.get("kind") == "focused", timeout=8.0):
                    checks.append((label, False, "input never received focus"))
                    return
                time.sleep(wait_after_focus)
                if args.shots:
                    os.makedirs(args.shots, exist_ok=True)
                    slug = "".join(c if c.isalnum() else "_" for c in label).strip("_")
                    subprocess.run(
                        ["import", "-display", f":{display}", "-window", "root", os.path.join(args.shots, f"{slug}.png")],
                        stdout=subprocess.DEVNULL,
                        stderr=subprocess.DEVNULL,
                    )
                user.key("Down")
                user.key("Return")
                time.sleep(0.25)
                val = run_cmd({"op": "read"}).get("val", "")
                ok = (val == "sshx7k9m2") if expect_filled else (val == "")
                checks.append((label, ok, f"value={val!r}"))
                user.click(*BLUR_XY)
                wait_event(lambda e: e.get("kind") == "blurred", timeout=5.0)
                time.sleep(0.2)

            # 1. Normal field with website-native inline button and Web Component below -> built-in dropdown works.
            probe_round("normal field opens builtin dropdown", 0.45, True)

            # 2. Extension inline icon + async closed-shadow popover overlay -> built-in dropdown yields.
            run_cmd({"op": "mode", "mode": "overlay"})
            probe_round("closed-shadow popover overlay yields builtin dropdown", 0.5, False)

            # 3. Late closed-shadow overlay appearing AFTER Zendia opened -> open dropdown is immediately dismissed.
            run_cmd({"op": "mode", "mode": "late_overlay"})
            probe_round("late overlay dismisses already-open builtin dropdown", 0.9, False)

            # 4. chrome.privacy.services.autofillEnabled = false -> built-in dropdown suppressed with no DOM overlay.
            run_cmd({"op": "mode", "mode": "plain"})
            run_cmd({"op": "privacy", "autofillEnabled": False})
            time.sleep(0.35)
            probe_round("privacy.services.autofillEnabled=false suppresses dropdown", 0.45, False)

            # 5. Clearing privacy.services.autofillEnabled -> built-in dropdown restored immediately.
            run_cmd({"op": "privacy", "autofillEnabled": None})
            time.sleep(0.35)
            probe_round("clearing privacy.services.autofillEnabled restores dropdown", 0.45, True)
        except Exception as exc:
            checks.append(("runner", False, str(exc)))
        finally:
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
    for name, ok, detail in checks:
        print(f"  {name}: {'ok' if ok else 'FAIL'} {'' if ok else detail}")
        if not ok:
            failed.append(name)
    if args.keep or failed:
        print(f"kept {home} (log: {log_path})" if args.keep else f"browser.log tail:")
        if failed and not args.keep:
            try:
                print("".join(open(log_path).readlines()[-30:]))
            except OSError:
                pass
    if not args.keep:
        shutil.rmtree(home, ignore_errors=True)
    print("FAILED: " + (", ".join(failed) if failed else "none"))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
