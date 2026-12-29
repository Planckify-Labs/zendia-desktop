# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""A hidden desktop to measure in: KWin with a virtual 60 Hz screen, drawing on the real GPU, and a keyboard and mouse
of its own. Nothing shows on, or takes input from, the desktop the person is using."""

import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

KEYS = {
    "esc": 1, "minus": 12, "tab": 15, "q": 16, "w": 17, "e": 18, "r": 19, "t": 20, "y": 21, "u": 22, "i": 23, "o": 24,
    "p": 25, "enter": 28, "ctrl": 29, "a": 30, "s": 31, "d": 32, "f": 33, "g": 34, "h": 35, "j": 36, "k": 37, "l": 38,
    "shift": 42, "z": 44, "x": 45, "c": 46, "v": 47, "b": 48, "n": 49, "m": 50, "alt": 56, "space": 57, "f10": 68,
    "f12": 88, "down": 108, "up": 103, "pagedown": 109,
}  # fmt: skip


class Input:
    """KWin's fake keyboard and mouse (org_kde_kwin_fake_input), spoken directly over the Wayland socket."""

    REGISTRY, CALLBACK, DEVICE = 2, 3, 4

    def __init__(self, path: str):
        self.socket = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.socket.connect(path)
        self._send(1, 1, struct.pack("<I", self.REGISTRY))  # wl_display.get_registry
        self._send(1, 0, struct.pack("<I", self.CALLBACK))  # wl_display.sync
        name = version = None
        buffer = b""
        self.socket.settimeout(5)
        done = False
        while not done:
            buffer += self.socket.recv(65536)
            while len(buffer) >= 8:
                sender, word = struct.unpack_from("<II", buffer)
                size, opcode = word >> 16, word & 0xFFFF
                if len(buffer) < size:
                    break
                body, buffer = buffer[8:size], buffer[size:]
                if sender == self.REGISTRY and opcode == 0:
                    global_name, length = struct.unpack_from("<II", body)
                    interface = body[8 : 8 + length - 1].decode()
                    if interface == "org_kde_kwin_fake_input":
                        name = global_name
                        version = struct.unpack_from("<I", body, 8 + (length + 3) // 4 * 4)[0]
                elif sender == self.CALLBACK:
                    done = True
        if name is None:
            raise RuntimeError("KWin does not offer its fake input device")
        text = self._string("org_kde_kwin_fake_input")
        self._send(self.REGISTRY, 0, struct.pack("<I", name) + text + struct.pack("<II", min(version, 4), self.DEVICE))
        self._send(self.DEVICE, 0, self._string("zendia-perf") + self._string("performance tests"))  # authenticate

    @staticmethod
    def _string(text: str) -> bytes:
        data = text.encode() + b"\0"
        return struct.pack("<I", len(data)) + data + b"\0" * (-len(data) % 4)

    def _send(self, target: int, opcode: int, body: bytes = b"") -> None:
        self.socket.sendall(struct.pack("<II", target, (8 + len(body)) << 16 | opcode) + body)

    def key(self, name: str, pressed: bool) -> None:
        self._send(self.DEVICE, 10, struct.pack("<II", KEYS[name], int(pressed)))

    def press(self, combo: str) -> int:
        """Presses e.g. `ctrl+k` and lets go. Returns when the last key went down, in monotonic nanoseconds."""
        *modifiers, last = combo.split("+")
        for modifier in modifiers:
            self.key(modifier, True)
        if modifiers:
            time.sleep(0.02)
        sent = time.monotonic_ns()
        self.key(last, True)
        time.sleep(0.02)
        self.key(last, False)
        for modifier in reversed(modifiers):
            self.key(modifier, False)
        return sent

    def move(self, x: float, y: float) -> None:
        self._send(self.DEVICE, 9, struct.pack("<ii", int(x * 256), int(y * 256)))

    def click(self, x: float, y: float) -> None:
        self.move(x, y)
        time.sleep(0.1)
        for pressed in (1, 0):
            self._send(self.DEVICE, 2, struct.pack("<II", 0x110, pressed))
            time.sleep(0.05)

    def scroll(self, amount: float) -> None:
        self._send(self.DEVICE, 3, struct.pack("<Ii", 0, int(amount * 256)))


class Desktop:
    WIDTH, HEIGHT = 1600, 1000

    def __enter__(self) -> "Desktop":
        self.processes: list[subprocess.Popen] = []
        try:
            self._start()
        except BaseException:
            self.__exit__()
            raise
        return self

    def _run(self, command: list[str], environment: dict[str, str], **options: object) -> subprocess.Popen:
        process = subprocess.Popen(command, env=environment, **options)
        self.processes.append(process)
        return process

    def _start(self) -> None:
        # NB: The Hub's socket lives under the runtime folder, and socket paths are short: so must this be.
        self.runtime = Path(tempfile.mkdtemp(prefix="zp", dir=os.environ.get("XDG_RUNTIME_DIR", "/tmp")))
        config = self.runtime / "kwin"
        config.mkdir()
        (config / "kwinrc").write_text(
            "[Windows]\nPlacement=Maximizing\nFocusStealingPreventionLevel=0\n[Plugins]\nblurEnabled=false\n"
        )
        (config / "kdeglobals").write_text("[KDE]\nAnimationDurationFactor=0\n")
        environment = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
        environment["XDG_RUNTIME_DIR"] = str(self.runtime)
        # A session bus of its own, without the installed services: nothing is started on the person's behalf.
        bus = self._run(
            ["dbus-daemon", "--session", "--nofork", "--print-address=1"],
            environment | {"XDG_DATA_DIRS": str(config), "XDG_DATA_HOME": str(config)},
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
        )
        self.bus_address = bus.stdout.readline().strip()
        # NB: Zendia asks the settings portal as it starts, and waits up to 400 ms for each answer it does not get. A
        #     desktop has a portal, so this one needs one too, or every start measures two time-outs.
        portal = self._run(
            [sys.executable, str(Path(__file__).with_name("settings_portal.py"))],
            environment | {"DBUS_SESSION_BUS_ADDRESS": self.bus_address},
            stdout=subprocess.PIPE,
            text=True,
        )
        if portal.stdout.readline().strip() != "ready":
            raise RuntimeError("the settings portal did not start (it needs Python's gi)")
        log = open(self.runtime / "kwin.log", "w")
        self._run(
            ["kwin_wayland", "--virtual", "--width", str(self.WIDTH), "--height", str(self.HEIGHT), "--no-lockscreen",
             "--no-global-shortcuts", "--socket", "wl"],
            environment | {"DBUS_SESSION_BUS_ADDRESS": self.bus_address, "XDG_CONFIG_HOME": str(config),
                           "KWIN_WAYLAND_NO_PERMISSION_CHECKS": "1"},
            stdout=log, stderr=log,
        )  # fmt: skip
        self.wayland = str(self.runtime / "wl")
        deadline = time.monotonic() + 10
        while True:
            try:
                self.input = Input(self.wayland)
                break
            except (OSError, TimeoutError):
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.05)

    def set_color_scheme(self, scheme: int) -> None:
        """Changes the desktop's color scheme: 0 for no preference, 1 for dark, 2 for light."""
        subprocess.run(
            ["gdbus", "call", "--address", self.bus_address, "--dest", "org.freedesktop.portal.Desktop",
             "--object-path", "/org/freedesktop/portal/desktop", "--method", "zendia.Test.SetColorScheme", str(scheme)],
            check=True, stdout=subprocess.DEVNULL, timeout=10,
        )  # fmt: skip

    def environment(self) -> dict[str, str]:
        return {
            "XDG_RUNTIME_DIR": str(self.runtime),
            "DBUS_SESSION_BUS_ADDRESS": self.bus_address,
            "WAYLAND_DISPLAY": self.wayland,
        }

    def __exit__(self, *_: object) -> None:
        for process in reversed(self.processes):
            process.terminate()
            try:
                process.wait(5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        shutil.rmtree(self.runtime, ignore_errors=True)
