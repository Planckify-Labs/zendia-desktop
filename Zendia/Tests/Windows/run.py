#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Opens pages in the browser built for Windows, in Wine, and has them say what works.

    run.py --app DIR --wine WINE [--engine DIR] [--shot FILE] [--open ADDRESS]

DIR is a packaged Windows build (its folder has `bin` in it). --engine takes the engine's files from a newer build instead
(`$ENGINE_DIR/bin`), so that an engine can be tried before anything else is built. WINE is the program `wine` of version 11
or newer, which must be able to show windows on X11, unlike the one `Meta/windows-cross` builds with. The package of a
Linux distribution does, also when it is only unpacked. Takes about a minute on a computer that does nothing else.

Wine lacks two things the engine needs: wait completion packets and local sockets. The two libraries in `wine` stand in
for them, in copies of the programs. It also lacks Control Flow Guard, with which Windows ends a program that calls
something through a pointer that is no function. `wine/call_guard.c` does that here, and says who called what. The browser
runs without its sandbox, and the graphics card isn't used, so this says nothing about either, nor about speed.

--open has it open another page instead, such as one that crashed, and only looks whether it lasts for --seconds.
"""

import argparse
import http.server
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
PAGES = ["basic", "dom", "draw", "code", "frames", "record"]

# What the programs use of each library besides what stands in for the rest, with the numbers that they know it by.
NTDLL = """NtCancelIoFileEx NtCreateFile NtCreateNamedPipeFile NtDeviceIoControlFile NtOpenFile NtQueryInformationFile
    NtQueryInformationProcess NtReadFile NtWriteFile RtlCaptureContext RtlDllShutdownInProgress RtlInitUnicodeString
    RtlLookupFunctionEntry RtlNtStatusToDosError RtlPcToFileHeader RtlVirtualUnwind"""
WS2_32 = """accept:1 closesocket:3 getpeername:5 getsockname:6 getsockopt:7 htonl:8 htons:9 ioctlsocket:10 listen:13 ntohl:14
    ntohs:15 recv:16 recvfrom:17 select:18 send:19 sendto:20 setsockopt:21 shutdown:22 WSAGetLastError:111
    WSASetLastError:112 WSAStartup:115 WSACleanup:116 WSAEventSelect WSAEnumNetworkEvents WSAPoll WSAIoctl WSASend WSARecv
    WSADuplicateSocketW getaddrinfo freeaddrinfo"""
LOCAL_SOCKETS = ["WSASocketW=shim_WSASocketW", "socket=shim_socket,@23", "bind=shim_bind,@2", "connect=shim_connect,@4"]
# The programs that use local sockets.
WITH_LOCAL_SOCKETS = ("lagom-core.dll", "lagom-webview.dll")


def handed_on(library, names):
    exports = []
    for name in names.split():
        name, _, number = name.partition(":")
        exports.append(f"{name}={library}.{name}" + (f",@{number}" if number else ""))
    return exports


def build_stand_in(sources, library, exports, out):
    """Compiles one of the libraries in `wine`. Its name is as long as that of the library whose place it takes."""
    environment = REPO / "Build/win-cross/env.sh"
    if not environment.is_file():
        sys.exit(f"{environment} is missing: run Zendia/Meta/windows-cross/setup.sh first")
    command = ["clang-cl", "--target=x86_64-pc-windows-msvc", "/nologo", "/O2", "/MT", "/LD", "/D_WIN32_WINNT=0x0A00",
               *(str(HERE / "wine" / source) for source in sources), f"/Fo{out.parent}/", "/link", f"/OUT:{out}",
               f"/IMPLIB:{out.with_suffix('.lib')}", f"/NODEFAULTLIB:{library}", *(f"/EXPORT:{e}" for e in exports)]
    script = f'. "{environment}"; exec "$@"'
    result = subprocess.run(["bash", "-c", script, "bash", *command], capture_output=True, text=True, cwd=out.parent)
    if result.returncode:
        sys.exit(f"{' or '.join(sources)} does not compile:\n{result.stdout}{result.stderr}")


def copy_app(app, engine, out):
    """Copies the browser's programs to `out`. Files that stay as they are become links where possible."""
    def place(source, target):
        if target.exists():
            target.unlink()
        try:
            os.link(source, target)
        except OSError:
            shutil.copyfile(source, target)

    shutil.copytree(app, out, copy_function=lambda source, target: place(Path(source), Path(target)))
    if engine:
        for target in (out / "bin").iterdir():
            if (engine / target.name).is_file() and target.name.startswith(("lagom-", "ladybird-")):
                place(engine / target.name, target)
    build_stand_in(["completion_packets.c", "call_guard.c"], "ntdll", handed_on("ntdll", NTDLL), out / "bin/ntdlw.dll")
    build_stand_in(["local_sockets.c"], "ws2_32", LOCAL_SOCKETS + handed_on("ws2_32", WS2_32), out / "bin/ws2_3w.dll")

    changed = 0
    for program in (out / "bin").iterdir():
        if program.suffix not in (".dll", ".exe") or program.name in ("ntdlw.dll", "ws2_3w.dll"):
            continue
        data = before = program.read_bytes()
        if b"WaitCompletionPacket" in data:
            for encoding in ("ascii", "utf-16le"):
                data = data.replace("ntdll.dll\0".encode(encoding), "ntdlw.dll\0".encode(encoding))
        if program.name in WITH_LOCAL_SOCKETS:
            data = re.sub(rb"(?i)ws2_32\.dll\0", b"ws2_3w.dll\0", data)
        if data != before:
            # NB: Never write into the file, which may be a link to the original.
            program.unlink()
            program.write_bytes(data)
            changed += 1
    if not changed:
        sys.exit(f"{app} holds no programs of the engine")


class Pages(http.server.SimpleHTTPRequestHandler):
    reports = {}

    def do_POST(self):
        report = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.reports[report["name"]] = report
        self.send_response(204)
        self.end_headers()

    def log_message(self, *args):
        pass


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", type=Path, required=True, help="a packaged Windows build")
    parser.add_argument("--engine", type=Path, help="take the engine from here, such as $ENGINE_DIR/bin")
    parser.add_argument("--wine", type=Path, default=shutil.which("wine"), help="Wine that can show windows on X11")
    parser.add_argument("--seconds", type=int, default=100, help="longest the pages may take")
    parser.add_argument("--open", metavar="ADDRESS", help="open this instead of the pages of the test")
    parser.add_argument("--shot", type=Path, help="save a picture of the window here at the end")
    parser.add_argument("--keep", action="store_true", help="keep the copy, the profile and the log")
    args = parser.parse_args()
    if not (args.app / "bin/zendia.exe").is_file():
        sys.exit(f"{args.app} has no bin/zendia.exe")
    if not args.wine or not args.wine.is_file():
        sys.exit("no Wine: name one with --wine")
    if not list(args.wine.resolve().parent.parent.glob("lib*/wine/x86_64-unix/winex11.so")):
        sys.exit(f"{args.wine} can't show windows on X11")
    # Tidies up when it is told to stop, too.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped"))

    scratch = Path(tempfile.mkdtemp(prefix="zendia-windows-"))
    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", 0), lambda *request: Pages(*request, directory=HERE / "pages"))
    threading.Thread(target=server.serve_forever, daemon=True).start()

    # Wine gets a home of its own, so that it writes nothing into the user's.
    reader, writer = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(writer), "-screen", "0", "1400x900x24"], pass_fds=[writer],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    display = ":" + os.read(reader, 16).decode().strip()
    nowhere = "http://127.0.0.1:9/none"
    environment = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "WINEPREFIX")} | {
        "HOME": str(scratch / "home"), "WINEPREFIX": str(scratch / "wine"), "DISPLAY": display, "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree,mshtml=;winemenubuilder.exe=d", "LIBGL_ALWAYS_SOFTWARE": "1",
        "GALLIUM_DRIVER": "llvmpipe", "ZENDIA_UBLOCK_INSTALL_URL": nowhere, "ZENDIA_WIDEVINE_UPDATE_URL": nowhere,
        "ZENDIA_UPDATE_KIND": "source",
        # Has scripts and WebAssembly run as compiled code soon, which they otherwise do only once a page is busy for long.
        "LIBJS_JIT": os.environ.get("LIBJS_JIT", "sync,threshold=20,warmup=2")}
    (scratch / "home").mkdir()
    wineserver = args.wine.with_name("wineserver")
    log_path = scratch / "browser.log"
    problems = []
    try:
        copy_app(args.app, args.engine, scratch / "app")
        subprocess.run([args.wine, "wineboot", "--init"], env=environment, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=120, check=True)
        subprocess.run([wineserver, "--wait"], env=environment, timeout=60, check=False)
        config = scratch / "wine/drive_c/profile/zendia"
        config.mkdir(parents=True)
        (config / "onboarding.conf").write_text("seen=true\n")
        (config / "vim.conf").write_text("vim_enabled=false\nshield_enabled=false\n")

        pages = [] if args.open else PAGES
        address = args.open or f"http://127.0.0.1:{server.server_port}/{PAGES[0]}.html#{','.join(PAGES[1:])}"
        with open(log_path, "wb") as log:
            browser = subprocess.Popen(
                [args.wine, "./zendia.exe", "--profile-path", r"C:\profile", "--skip-profile-picker", "--disable-sandbox",
                 address], cwd=scratch / "app/bin", env=environment, stdout=log, stderr=log)
        started = time.monotonic()
        while (args.open or len(Pages.reports) < len(pages)) and time.monotonic() - started < args.seconds:
            if b"process crashed" in log_path.read_bytes() or browser.poll() is not None:
                break
            time.sleep(0.2)
        took = time.monotonic() - started
        if browser.poll() is not None:
            problems.append(f"the browser ended with {browser.returncode}")
        if args.shot:
            time.sleep(1)
            subprocess.run(["import", "-window", "root", str(args.shot)], env=environment, check=False)

        for name in pages:
            report = Pages.reports.get(name)
            if not report:
                problems.append(f"{name}: no answer")
                break
            print(f"{name}: {report['passed']} right" + "".join(f"\n  FAILED {what}" for what in report["failed"]))
            problems += [f"{name}: {what}" for what in report["failed"]]
        text = log_path.read_text(errors="replace")
        problems += sorted({line.strip()[:200] for line in text.splitlines()
                            if re.search(r"process crashed|VERIFICATION FAILED|panicked at", line)})
        said = scratch / "wine/drive_c/call_guard.txt"
        said = said.read_text(errors="replace").splitlines() if said.is_file() else []
        problems += sorted({line for line in said if line.startswith("CALL GUARD")})
        if not any(re.match(r"guarding [1-9]\d* of .* ladybird-render\.exe", line) for line in said):
            problems.append("the call guard does not watch the pages: " + "; ".join(sorted(set(said))))
        print(f"{took:.0f} s in the browser")
    finally:
        subprocess.run([wineserver, "--kill"], env=environment, timeout=20, check=False)
        xvfb.kill()
        server.shutdown()
        if args.keep:
            print(f"kept in {scratch}")
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    print("\n".join(["FAILED:", *problems]) if problems else "FAILED: none")
    sys.exit(bool(problems))


if __name__ == "__main__":
    main()
