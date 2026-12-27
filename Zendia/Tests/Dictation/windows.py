# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The browser built for Windows, in Wine, for run.py to dictate to. Wine records from the test's sound server."""

import ctypes
import importlib.util
import os
import shutil
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("windows_pages", HERE.parent / "Windows/run.py")
pages = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(pages)

KEYS = {"alt": "Alt_L", "space": "space", "ctrl": "Control_L", "shift": "Shift_L", "a": "a", "enter": "Return"}


class Input:
    """A keyboard and a mouse for one X11 screen (XTEST)."""

    def __init__(self, display: str):
        self.x11, self.xtest = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
        self.x11.XOpenDisplay.restype = ctypes.c_void_p
        self.x11.XStringToKeysym.restype = ctypes.c_ulong
        self.display = ctypes.c_void_p(self.x11.XOpenDisplay(display.encode()))
        if not self.display:
            raise RuntimeError(f"no screen at {display}")

    def key(self, name: str, pressed: bool) -> None:
        symbol = self.x11.XStringToKeysym(KEYS.get(name, name).encode())
        code = self.x11.XKeysymToKeycode(self.display, ctypes.c_ulong(symbol))
        self.xtest.XTestFakeKeyEvent(self.display, code, int(pressed), ctypes.c_ulong(0))
        self.x11.XFlush(self.display)

    def click(self, x: int, y: int) -> None:
        self.xtest.XTestFakeMotionEvent(self.display, -1, x, y, ctypes.c_ulong(0))
        self.x11.XFlush(self.display)
        time.sleep(0.15)
        for pressed in (1, 0):
            self.xtest.XTestFakeButtonEvent(self.display, 1, pressed, ctypes.c_ulong(0))
            self.x11.XFlush(self.display)
            time.sleep(0.05)


class Wine:
    """One screen, one Windows, and the programs to try on it."""

    def __init__(self, wine: Path, app: Path, engine: Path | None, home: Path, runtime: Path, sound_server: str):
        self.wine, self.home = wine, home
        reader, writer = os.pipe()
        self.xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(writer), "-screen", "0", "1400x900x24"],
                                     pass_fds=[writer], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        display = ":" + os.read(reader, 16).decode().strip()
        self.input = Input(display)
        self.prefix = home / "wine"
        self.environment = {
            "PATH": "/usr/bin", "LANG": "en_US.UTF-8", "HOME": str(home), "WINEPREFIX": str(self.prefix), "DISPLAY": display,
            "WINEDEBUG": os.environ.get("ZENDIA_TEST_WINEDEBUG", "-all"), "XDG_RUNTIME_DIR": str(runtime),
            "WINEDLLOVERRIDES": "mscoree,mshtml=;winemenubuilder.exe=d", "LIBGL_ALWAYS_SOFTWARE": "1",
            "GALLIUM_DRIVER": "llvmpipe", "PULSE_SERVER": sound_server, "WINEPATH": r"C:\agents",
        }
        pages.copy_app(app, engine, home / "app")
        self.run("wineboot", "--init")
        self.run("reg", "add", r"HKCU\Software\Wine\Drivers", "/v", "Audio", "/d", "pulse", "/f")
        subprocess.run([wine.with_name("wineserver"), "--wait"], env=self.environment, timeout=60, check=False)
        agents = self.prefix / "drive_c/agents"
        agents.mkdir()
        (agents / "claude.cmd").write_text("@echo 2.1.0 (Claude Code)\r\n")
        self.profile = self.prefix / "drive_c/profile"

    def run(self, *command: str) -> None:
        subprocess.run([self.wine, *command], env=self.environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       timeout=120, check=True)

    def start(self, environment: dict[str, str], *arguments: str, log) -> subprocess.Popen:
        return subprocess.Popen(
            [self.wine, "./zendia.exe", "--profile-path", r"C:\profile", "--skip-profile-picker", "--disable-sandbox",
             *arguments], cwd=self.home / "app/bin", env=self.environment | environment, stdout=log, stderr=log,
            start_new_session=True)

    def take_the_keyboard(self) -> None:
        """No window manager runs, so the window only gets the keyboard once it is clicked."""
        self.input.click(500, 500)

    def picture(self, path: Path) -> None:
        subprocess.run(["import", "-window", "root", str(path)], env=self.environment, check=False)

    def close(self) -> None:
        subprocess.run([self.wine.with_name("wineserver"), "--kill"], env=self.environment, timeout=20, check=False)
        self.xvfb.kill()
        self.xvfb.wait()
        shutil.rmtree(self.home / "app", ignore_errors=True)
