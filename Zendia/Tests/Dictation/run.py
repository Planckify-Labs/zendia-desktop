#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of dictation: that every word said while the key is down is written down, whatever the site does.

Runs the built browser on a hidden desktop (Performance/virtual_desktop.py) with a sound server and a microphone of its
own, so neither the person's microphone nor their speakers are used. The two chat sites are local pages (chat.html). Each
word is a tone of its own: the text that comes back names the words that arrived.

    Zendia/Tests/Dictation/run.py [--zendia PATH] [--hub PATH] [--only NAME[,NAME]] [--keep] [--verbose]

With --app DIR and --wine WINE it speaks to the Windows browser in DIR instead (windows.py), under Wine. --engine DIR takes
the engine from another folder than the app's.

Needs kwin_wayland, pipewire, wireplumber and pipewire-pulse. Every case has a browser of its own, --jobs at a time.
"""
import argparse, concurrent.futures, hashlib, http.server, json, math, os, random, re, shutil, signal, struct, subprocess, sys, tempfile
import threading, time, wave
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE.parent / "Performance"))
from virtual_desktop import Desktop  # noqa: E402
import windows  # noqa: E402

RATE = 48000
WORD, GAP = 0.16, 0.06  # seconds: people who speak fast say four to five words a second

PIPEWIRE = """
context.properties = { core.daemon = true core.name = pipewire-0 default.clock.rate = 48000 default.clock.quantum = 480 }
context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }
context.modules = [
  { name = libpipewire-module-protocol-native } { name = libpipewire-module-metadata }
  { name = libpipewire-module-spa-node-factory } { name = libpipewire-module-client-node }
  { name = libpipewire-module-access } { name = libpipewire-module-adapter }
  { name = libpipewire-module-link-factory } { name = libpipewire-module-session-manager }
]
context.objects = [ { factory = spa-node-factory args = { factory.name = support.node.driver node.name = Dummy-Driver
  node.group = pipewire.dummy node.sync-group = sync.dummy priority.driver = 200000 } } ]
"""


class Sound:
    """A sound server whose only microphone says what the test plays."""

    def __init__(self, home: Path, desktop: Desktop):
        self.runtime = Path(tempfile.mkdtemp(prefix="zs", dir=desktop.runtime))
        (self.runtime / "pw.conf").write_text(PIPEWIRE)
        environment = {"PATH": "/usr/bin", "HOME": str(home), "XDG_RUNTIME_DIR": str(self.runtime),
                       "PIPEWIRE_RUNTIME_DIR": str(self.runtime), "XDG_STATE_HOME": str(self.runtime / "state"),
                       "DBUS_SESSION_BUS_ADDRESS": desktop.bus_address}
        self.log = open(home / "sound.log", "w")
        self.processes = []
        self.server = f"unix:{self.runtime}/pulse/native"
        self.environment = environment | {"PULSE_SERVER": self.server}
        for command, ready in ((["pipewire", "-c", str(self.runtime / "pw.conf")], "pipewire-0"),
                               (["wireplumber", "-p", "policy"], None), (["pipewire-pulse"], "pulse/native")):
            self.processes.append(subprocess.Popen(command, env=environment, stdout=self.log, stderr=self.log))
            deadline = time.monotonic() + 5
            while ready and not (self.runtime / ready).exists() and time.monotonic() < deadline:
                time.sleep(0.02)
        for module in ("module-null-sink sink_name=voice", "module-remap-source master=voice.monitor source_name=mic"):
            self.control("load-module", *module.split())
        self.control("load-module", "module-null-sink", "sink_name=quiet")
        self.control("load-module", "module-remap-source", "master=quiet.monitor", "source_name=another")
        self.control("set-default-source", "mic")

    def control(self, *command: str) -> str:
        for _ in range(50):
            done = subprocess.run(["pactl", *command], env=self.environment, capture_output=True, text=True)
            if done.returncode == 0:
                return done.stdout
            time.sleep(0.1)
        raise RuntimeError(f"pactl {command}: {done.stderr}")

    def say(self, path: Path) -> subprocess.Popen:
        return subprocess.Popen(["paplay", "-d", "voice", "--latency-msec=20", str(path)], env=self.environment)

    def close(self) -> None:
        for process in reversed(self.processes):
            process.kill()
            process.wait()


def speech(path: Path, words: range, pauses: dict[int, float]) -> None:
    samples: list[int] = []
    for word in words:
        samples += [0] * int(RATE * pauses.get(word, 0))
        count, step = int(RATE * WORD), 2 * math.pi * (500 + 100 * word) / RATE
        edge = RATE * 0.008
        samples += [int(9800 * min(1, i / edge, (count - 1 - i) / edge) * math.sin(step * i)) for i in range(count)]
        samples += [0] * int(RATE * GAP)
    with wave.open(str(path), "wb") as file:
        file.setnchannels(1), file.setsampwidth(2), file.setframerate(RATE)
        file.writeframes(struct.pack(f"<{len(samples)}h", *samples))


class Sites:
    def __init__(self, behaviour: dict[str, dict]):
        self.behaviour, self.events, self.loads = behaviour, [], {"gemini": 0, "chatgpt": 0}
        self.start_page_at: float | None = None
        sites, page = self, (HERE / "chat.html").read_text()

        class Handler(http.server.BaseHTTPRequestHandler):
            def answer(self, body: str, kind: str = "text/html") -> None:
                data = body.encode()
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.send_header("Cache-Control", "no-store")
                # The real sites let no script run but their own, nor may the browser depend on one in the page.
                self.send_header("Content-Security-Policy", "script-src 'nonce-chat'")
                self.end_headers()
                try:
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def do_GET(self) -> None:
                path, _, site = self.path.partition("?")
                if path == "/behaviour":
                    return self.answer(json.dumps(sites.behaviour.get(site, {})), "application/json")
                name = path.strip("/")
                if name not in sites.loads:
                    if name == "empty":
                        sites.start_page_at = sites.start_page_at or time.monotonic()
                    return self.answer("<title>Empty</title>")
                behaviour = sites.behaviour.get(name, {})
                sites.loads[name] += 1
                if sites.loads[name] <= behaviour.get("fails_to_load", 0):
                    self.connection.close()
                    return None
                time.sleep(behaviour.get("load_ms", 0) / 1000)
                text = page.replace("%(site)s", name).replace("%(behaviour)s", json.dumps(behaviour))
                return self.answer(text)

            def do_POST(self) -> None:
                event = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                sites.events.append(event | {"time": time.monotonic()})
                self.answer("")

            def log_message(self, *args: object) -> None:
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.origin = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


class Dictation:
    """One browser, with one chat panel, and a person who speaks to it."""

    def __init__(self, args: argparse.Namespace, home: Path, desktop: Desktop, behaviour: dict, allowed: bool = True,
                 warm: bool = True, used_hours_ago: float | None = None, signed_out: tuple[str, ...] = (), speed: int = 1):
        self.home, self.desktop = home, desktop
        self.sites, self.sound = Sites(behaviour), Sound(home, desktop)
        self.wine = None
        if args.wine:
            self.wine = windows.Wine(args.wine, args.app, args.engine, home, desktop.runtime, self.sound.server)
        self.input = self.wine.input if self.wine else desktop.input
        profile = self.wine.profile if self.wine else home / "profile"
        settings = profile / "zendia"
        settings.mkdir(parents=True)
        (settings / "onboarding.conf").write_text("seen=true\n")
        (settings / "vim.conf").write_text("vim_enabled=false\nshield_enabled=false\n")
        if used_hours_ago is not None:
            now = {"secs_since_epoch": int(time.time()), "nanos_since_epoch": 0}
            used = now | {"secs_since_epoch": int(time.time() - used_hours_ago * 3600)}
            remembered = {"used_at": used, "signed_out": {site: now for site in signed_out}}
            (settings / "dictation.json").write_text(json.dumps(remembered))
        if allowed:
            decision = {"origin": self.sites.origin, "permission": "microphone", "decision": "allow"}
            permissions = json.dumps({"version": 1, "decisions": [decision], "embargoes": []})
            # The name `hub_profile_id` in BrowserCore's profiles.rs gives the engine's part of the profile.
            path = r"\\?\C:\profile" if self.wine else str(profile.resolve())
            engine = "z-" + hashlib.sha256(path.encode()).hexdigest()[:12]
            engine_settings = profile / "engine/config/Ladybird/Profiles" / engine
            engine_settings.mkdir(parents=True)
            (engine_settings / "Permissions.json").write_text(permissions)
        agent = home / "bin"
        agent.mkdir()
        (agent / "claude").write_text('#!/bin/sh\necho "2.1.0 (Claude Code)"\n')
        (agent / "claude").chmod(0o755)
        dead = "http://127.0.0.1:9/none"
        urls = {name: f"{self.sites.origin}/{name}" for name in ("gemini", "chatgpt")}
        environment = {
            "ZENDIA_NO_OS_KEYRING": "1", "ZENDIA_UPDATE_KIND": "source",
            "ZENDIA_RESOLVING_ENVIRONMENT": "1", "ZENDIA_UBLOCK_INSTALL_URL": dead, "ZENDIA_WIDEVINE_UPDATE_URL": dead,
            "ZENDIA_WEBCHAT_SITE_OVERRIDES": json.dumps(urls), "ZENDIA_DICTATION_DEBUG": "log",
            "ZENDIA_DICTATION_UPKEEP_SPEED": str(speed),
        }  # fmt: skip
        self.log_path = home / "browser.log"
        self.seen = 0
        start_page = f"{self.sites.origin}/empty"
        with open(self.log_path, "w") as log:
            if self.wine:
                self.process = self.wine.start(environment, start_page, log=log)
            else:
                environment |= {
                    "PATH": f"{agent}:/usr/bin", "LANG": "en_US.UTF-8", "HOME": str(home), "SHELL": "/bin/sh",
                    "XDG_CONFIG_HOME": str(home / "config"), "XDG_DATA_HOME": str(home / "data"),
                    "XDG_CACHE_HOME": str(home / "cache"), "LADYBIRD_HUB": args.hub, "PULSE_SERVER": self.sound.server,
                } | desktop.environment()  # fmt: skip
                self.process = subprocess.Popen(
                    [args.zendia, "--profile-path", str(profile), "--skip-profile-picker", start_page],
                    env=environment, stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
                )  # fmt: skip
        self.clock = threading.Thread(target=self.watch, daemon=True)
        self.lines: list[tuple[float, str]] = []
        self.clock.start()
        # The window has the keyboard once it shows the page.
        if not self.wait_for(lambda: self.sites.start_page_at, 90 if self.wine else 30):
            raise RuntimeError("the browser did not start")
        time.sleep(1.2)
        if self.wine:
            self.wine.take_the_keyboard()
        if warm:
            # The agent panel loads the page dictation is done with.
            self.tap("ctrl", "shift", "a")

    def watch(self) -> None:
        with open(self.log_path, errors="replace") as file:
            rest = ""
            while True:
                rest += file.read()
                *lines, rest = rest.split("\n")
                now = time.monotonic()
                self.lines += [(now, line.split("] ", 1)[1]) for line in lines if line.startswith("[zendia dictation]")]
                time.sleep(0.005)

    def wait_for(self, what, timeout: float = 30) -> bool:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            if what():
                return True
            time.sleep(0.01)
        return False

    def says(self, pattern: str, since: float = 0, timeout: float = 40) -> tuple[float, str] | None:
        found: list[tuple[float, str]] = []

        def look() -> bool:
            found[:] = [line for line in self.lines if line[0] >= since and re.search(pattern, line[1])]
            return bool(found)

        self.wait_for(look, timeout)
        return found[0] if found else None

    def tap(self, *keys: str) -> None:
        for key in keys:
            self.input.key(key, True)
        time.sleep(0.03)
        for key in reversed(keys):
            self.input.key(key, False)

    def hold(self) -> float:
        now = time.monotonic()
        self.input.key("alt", True)
        self.input.key("space", True)
        return now

    def let_go(self, first: str = "space") -> float:
        now = time.monotonic()
        for key in (first, "alt" if first == "space" else "space"):
            self.input.key(key, False)
            time.sleep(0.02)
        return now

    def speak(self, words: range, after: float = 0.15, let_go_after: float | None = 0.0, pauses: dict | None = None,
              first_up: str = "space", hold: bool = True) -> tuple[float, float]:
        """Holds the key, says the words, and lets go as many seconds after the last one."""
        path = self.home / f"speech-{words.start}-{words.stop}.wav"
        speech(path, words, pauses or {})
        length = len(words) * (WORD + GAP) - GAP + sum((pauses or {}).values())
        down = self.hold() if hold else time.monotonic()
        # NB: The player takes a moment to begin, and the sound is on its way to the microphone for a moment more.
        time.sleep(max(0.0, after - 0.06))
        spoken = time.monotonic() + 0.06
        self.sound.say(path)
        if let_go_after is None:
            return down, 0.0
        time.sleep(max(0.0, spoken + length + let_go_after - time.monotonic()))
        return down, self.let_go(first_up)

    def texts(self, since: float = 0) -> list[str]:
        """What was written, one text for each dictation."""
        parts = [""]
        for at, line in list(self.lines):
            if at < since:
                continue
            if match := re.match(r"text \(\d+\): (.*)", line):
                parts[-1] = match[1]
            elif line.startswith(("goes on with", "start")) and parts[-1]:
                parts.append("")
        return [part for part in parts if part]

    def text(self, since: float = 0) -> str:
        return " ".join(self.texts(since))

    def picture(self, path: Path) -> None:
        """What the hidden desktop shows, for looking at a case that failed."""
        if self.wine:
            return self.wine.picture(path)
        import gi

        gi.require_version("Gio", "2.0")
        from gi.repository import Gio, GLib
        from PIL import Image

        flags = Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
        bus = Gio.DBusConnection.new_for_address_sync(self.desktop.bus_address, flags, None, None)
        reader, writer = os.pipe()
        data: list[bytes] = []
        drain = threading.Thread(target=lambda: data.append(b"".join(iter(lambda: os.read(reader, 1 << 20), b""))))
        drain.start()
        files = Gio.UnixFDList.new_from_array([writer])
        reply, _ = bus.call_with_unix_fd_list_sync(
            "org.kde.KWin", "/org/kde/KWin/ScreenShot2", "org.kde.KWin.ScreenShot2", "CaptureWorkspace",
            GLib.Variant("(a{sv}h)", ({}, 0)), None, Gio.DBusCallFlags.NONE, 5000, files, None)
        del files
        drain.join(8)
        os.close(reader)
        image = reply.unpack()[0]
        order = "RGBA" if image["format"] in (16, 17, 18) else "BGRA"
        size = (image["width"], image["height"])
        Image.frombuffer("RGBA", size, data[0], "raw", order, image["stride"], 1).convert("RGB").save(path)

    def processes(self) -> dict[int, str]:
        mine, marker = {}, f"XDG_RUNTIME_DIR={self.desktop.runtime}".encode()
        for entry in Path("/proc").iterdir():
            try:
                if entry.name.isdigit() and marker in (entry / "environ").read_bytes().split(b"\0"):
                    mine[int(entry.name)] = (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
            except OSError:
                continue
        return mine

    def close(self) -> None:
        if self.wine:
            self.wine.close()
        for pid, command in self.processes().items():
            if "zendia" in command or "ladybird" in command:
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        self.process.wait()
        self.sound.close()


def said(words: range) -> str:
    return " ".join(f"w{word}" for word in words)


class Failed(Exception):
    pass


def expect(dictation: Dictation, words: str, since: float, timeout: float = 25) -> None:
    if not dictation.says(r"^start", since, 3):
        raise Failed("the key did not start dictation")
    ended = dictation.says(r"^idle:", since, timeout)
    text = dictation.text(since)
    if text != words:
        raise Failed(f"said «{words}», written «{text}»" + ("" if ended else ", and it never ended"))
    if not ended:
        raise Failed("it never ended")
    if ended[1] != "idle: -":
        raise Failed(f"ended with a warning: {ended[1]}")
    if not dictation.wait_for(lambda: "Audio Record Stream" not in dictation.sound.control("list", "source-outputs"), 3):
        raise Failed("the microphone is still open")


def ready(dictation: Dictation, site: str = "gemini") -> None:
    if not dictation.wait_for(lambda: any(e["site"] == site and e["what"] == "works" for e in dictation.sites.events)):
        raise Failed(f"{site} was not loaded with the panel")
    time.sleep(1.2)


CASES: dict[str, tuple[dict, dict, object]] = {}


def case(gemini: dict | None = None, chatgpt: dict | None = None, **options: object):
    def add(run):
        CASES[run.__name__.replace("_", "-")] = ({"gemini": gemini or {}, "chatgpt": chatgpt or {}}, options, run)
        return run

    return add


@case()
def quick_words(d: Dictation) -> None:
    """Three quick words, and the key is let go of with the last one."""
    ready(d)
    for words in (range(0, 3), range(3, 6), range(6, 7)):
        down, _ = d.speak(words)
        expect(d, said(words), down)
        time.sleep(0.4)


@case(gemini={"audio_start_ms": 900})
def let_go_before_the_site_listens(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 4), after=0.1)
    expect(d, said(range(0, 4)), down)


@case(gemini={"write_ms": 900, "drops_unfinished": True})
def a_site_that_drops_what_it_has_not_written(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 5))
    expect(d, said(range(0, 5)), down)


@case(gemini={"load_ms": 1500, "button_ms": 1500, "handler_ms": 800}, warm=False)
def the_first_time(d: Dictation) -> None:
    """The panel is closed and nothing is loaded: the user speaks as soon as the browser says so."""
    down = d.hold()
    if not d.says(r"^the browser listens", down):
        raise Failed("the browser never listened")
    d.speak(range(0, 6), after=0.1, hold=False)
    expect(d, said(range(0, 6)), down)


@case(gemini={"load_ms": 1500, "button_ms": 1500, "handler_ms": 800}, warm=False)
def speaking_before_there_is_a_page(d: Dictation) -> None:
    """The same, but the user doesn't look at what the browser says and speaks at once."""
    down, _ = d.speak(range(0, 4))
    expect(d, said(range(0, 4)), down)
    down, _ = d.speak(range(4, 7))
    expect(d, said(range(4, 7)), down)


@case(gemini={"button_ms": 1200}, warm=False)
def the_key_again_as_the_page_gets_ready(d: Dictation) -> None:
    """The user lets go, the page takes over what was said, and the user goes on in that very moment."""
    down, _ = d.speak(range(0, 3), after=0.33, let_go_after=0.24)
    time.sleep(0.3)
    d.speak(range(3, 8), after=0.3)
    expect(d, said(range(0, 8)), down)


@case(gemini={"load_ms": 400, "button_ms": 600, "reloads": 700}, warm=False)
def a_page_that_loads_itself_anew_as_it_takes_over(d: Dictation) -> None:
    down, _ = d.speak(range(0, 10), after=0.3)
    expect(d, said(range(0, 10)), down)


@case(gemini={"load_ms": 1500}, warm=False)
def a_tap_before_there_is_a_page(d: Dictation) -> None:
    """Somebody touches the key by mistake, and then dictates."""
    tapped = d.hold()
    time.sleep(0.06)
    d.let_go()
    time.sleep(0.3)
    d.speak(range(0, 3), after=0.3)
    expect(d, said(range(0, 3)), tapped)


@case(gemini={"load_ms": 1500, "button_ms": 1500}, warm=False, used_hours_ago=20)
def the_page_is_there_before_it_is_asked_for(d: Dictation) -> None:
    """Whoever dictated yesterday finds the page loaded today, without having opened the panel."""
    ready(d)
    if (loaded := d.sites.events[0]["time"] - d.sites.start_page_at) < 4:
        raise Failed(f"the page took part in the start, {loaded:.1f} s after it")
    down, up = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)
    if d.sites.loads != {"gemini": 1, "chatgpt": 0}:
        raise Failed(f"loaded more than one page: {d.sites.loads}")
    if (took := d.says(r"^text", down)[0] - up) > 1.5:
        raise Failed(f"the text took {took:.1f} s")


@case(gemini={"login": True}, warm=False, used_hours_ago=20, signed_out=("gemini",))
def the_site_without_an_account_is_not_loaded_ahead(d: Dictation) -> None:
    ready(d, "chatgpt")
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)
    if d.sites.loads["gemini"]:
        raise Failed("Gemini was loaded, where the user has no account")


@case(gemini={}, warm=False, used_hours_ago=100)
def whoever_stopped_dictating_has_no_page(d: Dictation) -> None:
    time.sleep(9)
    if d.sites.loads["gemini"]:
        raise Failed("the page was loaded for somebody who doesn't dictate")
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)


@case(gemini={}, speed=900)
def an_old_page_is_loaded_again(d: Dictation) -> None:
    """Three hours pass in twelve seconds, and nobody notices the new page."""
    ready(d)
    for words in (range(0, 3), range(3, 6)):
        loads = d.sites.loads["gemini"]
        down, _ = d.speak(words)
        expect(d, said(words), down)
        if not d.wait_for(lambda: d.sites.loads["gemini"] > loads):
            raise Failed("the page stayed as it was")
        time.sleep(random.random() * 0.3)


@case(gemini={}, speed=900)
def a_page_nobody_uses_is_let_go(d: Dictation) -> None:
    """The panel was opened an hour ago, and closed again."""
    ready(d)
    if not d.says("nobody has used the page"):
        raise Failed("the page stays although nobody dictates")
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)


@case(gemini={"handler_ms": 4000}, warm=False)
def a_button_that_does_nothing_yet(d: Dictation) -> None:
    down = d.hold()
    d.says(r"^the browser listens", down)
    d.speak(range(0, 4), after=0.1, hold=False)
    expect(d, said(range(0, 4)), down)


@case(gemini={"redraws_ms": 5000}, warm=False)
def a_button_that_is_drawn_anew(d: Dictation) -> None:
    down = d.hold()
    d.says(r"^the browser listens", down)
    d.speak(range(0, 4), after=0.1, hold=False)
    expect(d, said(range(0, 4)), down)


@case(gemini={"ignore_presses": 1})
def a_press_that_gets_lost(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 4))
    expect(d, said(range(0, 4)), down)


@case(gemini={"ignore_presses": 99})
def a_button_that_never_does_anything(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 4))
    expect(d, said(range(0, 4)), down, 14)
    time.sleep(0.3)
    # The site that works goes first from then on.
    down, let_go = d.speak(range(4, 8))
    expect(d, said(range(4, 8)), down, 5)


@case(gemini={"login": True}, chatgpt={"write_ms": 1500})
def the_other_site_gets_what_was_said(d: Dictation) -> None:
    d.wait_for(lambda: any(e["what"] == "loaded" for e in d.sites.events))
    time.sleep(1)
    down, _ = d.speak(range(0, 5))
    expect(d, said(range(0, 5)), down)
    # The site that wants an account is not asked first again.
    down, _ = d.speak(range(5, 8))
    expect(d, said(range(5, 8)), down)


@case(gemini={"load_ms": 14000}, warm=False)
def a_slow_site_makes_room_for_the_other(d: Dictation) -> None:
    down = d.hold()
    if not d.says(r"^the browser listens", down):
        raise Failed("the browser never listened")
    d.speak(range(0, 4), after=0.1, hold=False)
    expect(d, said(range(0, 4)), down)
    if not d.sites.loads["chatgpt"]:
        raise Failed("ChatGPT was not tried")


@case(gemini={"fails_to_load": 1}, warm=False)
def a_page_that_fails_to_load(d: Dictation) -> None:
    down = d.hold()
    if not d.says(r"^the browser listens", down):
        raise Failed("the browser never listened")
    d.speak(range(0, 4), after=0.1, hold=False)
    expect(d, said(range(0, 4)), down)


@case(gemini={"reloads": 1500, "button_ms": 1200}, warm=False)
def a_page_that_loads_itself_anew(d: Dictation) -> None:
    down = d.hold()
    if not d.says(r"^the browser listens", down):
        raise Failed("the browser never listened")
    d.speak(range(0, 4), after=0.05, hold=False)
    expect(d, said(range(0, 4)), down)


@case(gemini={"write_ms": 1500, "drops_unfinished": False})
def speaking_on_while_the_site_writes(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3))
    time.sleep(0.35)
    d.speak(range(3, 7), after=0.1)
    expect(d, said(range(0, 7)), down)


@case(gemini={"stops_after_quiet_ms": 900})
def a_pause_the_site_takes_for_the_end(d: Dictation) -> None:
    """The site stops listening by itself, and the user, who still holds the key, goes on."""
    ready(d)
    down, _ = d.speak(range(0, 6), pauses={3: 2.5})
    expect(d, said(range(0, 6)), down)


@case()
def a_tap_on_the_key(d: Dictation) -> None:
    ready(d)
    down = d.hold()
    time.sleep(0.06)
    d.let_go()
    # The microphone may not have opened by then, and the panel says to hold the key for longer.
    ended = d.says(r"^idle:", down, 5)
    if not ended or "Nothing was heard" not in ended[1] and d.says(r"^the browser listens", down, 0):
        raise Failed(f"ended with {ended}")
    # And right after that, somebody who means it.
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)


@case()
def a_tap_and_the_key_again_at_once(d: Dictation) -> None:
    """The silent first press is not over yet when the user begins to speak: it must not take that with it."""
    ready(d)
    for index, pause in enumerate((0.05, 0.2, 0.35, 0.5, 0.9)):
        tapped = d.hold()
        time.sleep(0.15)
        d.let_go()
        time.sleep(pause)
        words = range(index * 3, index * 3 + 3)
        _, done = d.speak(words, after=0.1)
        ended = d.says(r"^idle:", done, 12)
        if d.text(tapped) != said(words) or not ended or ended[1] != "idle: -":
            raise Failed(f"{pause} s after the tap: said «{said(words)}», written «{d.text(tapped)}», ended with {ended}")
        time.sleep(0.3)


@case(gemini={"write_ms": 2500})
def three_parts_one_after_the_other(d: Dictation) -> None:
    """All of them within the time the site takes to write the first."""
    ready(d)
    down, _ = d.speak(range(0, 3))
    for start, pause in ((3, 0.6), (6, 0.5), (9, 0.15)):
        time.sleep(pause)
        d.speak(range(start, start + 3), after=0.1)
    expect(d, said(range(0, 12)), down)


@case(gemini={"stops_after_quiet_ms": 900})
def a_site_that_stops_as_the_user_speaks_on(d: Dictation) -> None:
    """It takes a pause for the end, and the next word begins just before that, or just after."""
    ready(d)
    down, _ = d.speak(range(0, 15), pauses={3: 0.8, 6: 0.95, 9: 1.1, 12: 1.25})
    expect(d, said(range(0, 15)), down, 40)


@case(gemini={"stops_after_quiet_ms": 900})
def the_last_word_comes_after_the_site_has_stopped(d: Dictation) -> None:
    ready(d)
    for index, pause in enumerate((0.85, 1.0, 1.2)):
        words = range(index * 4, index * 4 + 4)
        down, _ = d.speak(words, pauses={words.start + 3: pause})
        expect(d, said(words), down)
        time.sleep(0.3)


@case(gemini={"stops_after_quiet_ms": 900})
def a_long_silence_before_the_first_word(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3), after=3.5)
    expect(d, said(range(0, 3)), down)


@case(gemini={"write_ms": 900})
def a_tap_while_the_site_writes(d: Dictation) -> None:
    """Nothing is said the second time, and what was said the first time stays."""
    ready(d)
    down, _ = d.speak(range(0, 4))
    time.sleep(0.2)
    d.hold()
    time.sleep(0.15)
    d.let_go()
    expect(d, said(range(0, 4)), down)
    ended = d.says(r"^idle:", down, 15)
    if not ended or ended[1] != "idle: -":
        raise Failed(f"ended with {ended}")


@case()
def alt_is_let_go_of_first(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3), first_up="alt")
    expect(d, said(range(0, 3)), down)


@case(gemini={"audio_start_ms": 700})
def many_words(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 24))
    expect(d, said(range(0, 24)), down, 60)


@case(gemini={"write_ms": 3000})
def the_page_crashes_while_it_writes(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3))
    time.sleep(0.9)
    d.sites.behaviour["gemini"]["write_ms"] = 200
    for pid, command in d.processes().items():
        if "ladybird-render" in command:
            os.kill(pid, signal.SIGKILL)
    expect(d, said(range(0, 3)), down)


@case(gemini={"device": "another"})
def a_site_that_asks_for_a_certain_microphone(d: Dictation) -> None:
    """The user chose one for the browser: what it hears counts, and nothing said before the site asked is lost."""
    ready(d)
    down, _ = d.speak(range(0, 4))
    expect(d, said(range(0, 4)), down)


@case(chatgpt={"write_ms": 300})
def a_site_that_writes_nothing(d: Dictation) -> None:
    ready(d)
    d.sites.behaviour["gemini"]["write_ms"] = 60000
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)


@case(allowed=False)
def the_first_question(d: Dictation) -> None:
    """The user has not allowed the microphone yet: the question comes, and the next dictation works."""
    ready(d)
    down = d.hold()
    if not d.says(r"asks for the microphone", down):
        raise Failed("the user was not asked")
    d.let_go()
    time.sleep(0.5)
    # "Allow"
    d.desktop.input.move(1388, 300)
    time.sleep(0.2)
    d.desktop.input._send(d.desktop.input.DEVICE, 2, struct.pack("<II", 0x110, 1))
    time.sleep(0.05)
    d.desktop.input._send(d.desktop.input.DEVICE, 2, struct.pack("<II", 0x110, 0))
    if not d.says(r"^idle:", down, 15):
        raise Failed("the question was not answered")
    down, _ = d.speak(range(0, 3))
    expect(d, said(range(0, 3)), down)


@case(gemini={"fails_to_load": 99}, chatgpt={"fails_to_load": 99}, warm=False)
def neither_site_can_be_reached(d: Dictation) -> None:
    """The user is told so, and soon."""
    down = d.hold()
    ended = d.says(r"^idle:", down, 25)
    d.let_go()
    if not ended or "could not be loaded" not in ended[1]:
        raise Failed(f"ended with {ended}")


@case(gemini={"login": True})
def speaking_while_the_sites_change(d: Dictation) -> None:
    """The user goes on speaking all the time that it takes to find out that the first site wants an account."""
    d.wait_for(lambda: any(e["what"] == "loaded" for e in d.sites.events))
    time.sleep(1)
    down, _ = d.speak(range(0, 22))
    expect(d, said(range(0, 22)), down)


@case(gemini={"write_ms": 60000}, chatgpt={"write_ms": 300})
def speaking_on_while_a_site_writes_nothing(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3))
    time.sleep(1.0)
    d.speak(range(3, 6), after=0.2)
    expect(d, said(range(0, 6)), down, 40)


@case(gemini={"write_ms": 2000})
def giving_up_and_starting_again(d: Dictation) -> None:
    ready(d)
    down, _ = d.speak(range(0, 3))
    time.sleep(0.2)
    # This closes the panel, which keeps what was said: the site writes it down first.
    d.tap("esc")
    ended = d.says(r"^idle:", down, 8)
    if not ended or d.text(down) != said(range(0, 3)):
        raise Failed(f"Escape ended it with {ended} and «{d.text(down)}»")
    d.sites.behaviour["gemini"]["write_ms"] = 200
    time.sleep(0.1)
    down, _ = d.speak(range(3, 6))
    expect(d, said(range(3, 6)), down)


def random_case(seed: int) -> None:
    """Somebody who speaks as it comes to them, with a site as it may be. The same seed makes the same case."""
    chance = random.Random(seed)
    gemini: dict = {"write_ms": chance.choice((100, 250, 900, 2500)), "audio_start_ms": chance.choice((50, 50, 400, 900))}
    if chance.random() < 0.45:
        gemini["stops_after_quiet_ms"] = chance.choice((700, 900, 1500))
    elif gemini["write_ms"] <= 900:
        gemini["drops_unfinished"] = chance.random() < 0.5
    gemini["ignore_presses"] = chance.choice((0, 0, 0, 0, 0, 0, 1, 99))
    gemini["login"] = chance.random() < 0.2
    # Somebody who begins to speak while the page still loads, or loads itself anew.
    warm = chance.random() < 0.6
    if not warm:
        gemini["load_ms"], gemini["button_ms"] = chance.choice((0, 400, 1500)), chance.choice((0, 300, 1200))
        gemini["reloads"] = chance.choice((0, 0, chance.randint(200, 2500)))
    chatgpt = {"write_ms": chance.choice((300, 1500))}

    def steps(d: Dictation) -> None:
        if warm:
            time.sleep(3) if gemini["login"] else ready(d)
        for _ in range(3):
            done, since, script = 0, time.monotonic(), []
            for _ in range(chance.randint(1, 4)):
                words = range(done, done + chance.randint(1, 5))
                pauses = {word: round(chance.uniform(0.1, 1.8), 2) for word in words[1:] if chance.random() < 0.3}
                after, late = round(chance.uniform(0.1, 0.5), 2), round(chance.uniform(0, 0.25), 2)
                gap = round(chance.choice((chance.uniform(0.03, 0.4), chance.uniform(0.3, 1.5))), 2)
                script.append(f"{len(words)} words after {after} s, pauses {pauses}, let go {late} s later, {gap} s until the next")
                _, let_go = d.speak(words, after=after, let_go_after=late, pauses=pauses)
                time.sleep(max(0.0, let_go + gap - time.monotonic()))
                done = words.stop
            ended = d.says(r"^idle:", let_go, 40)
            if d.text(since) != said(range(done)) or not ended or ended[1] != "idle: -":
                raise Failed(f"said «{said(range(done))}», written «{d.text(since)}», ended with {ended}; {gemini}; "
                             + "; ".join(script))
            time.sleep(0.3)

    CASES[f"random-{seed}"] = ({"gemini": gemini, "chatgpt": chatgpt}, {"warm": warm}, steps)


def run(args: argparse.Namespace, name: str) -> tuple[str, str | None, float, str]:
    behaviour, options, steps = CASES[name]
    home = Path(tempfile.mkdtemp(prefix=f"dictation-{name[:12]}-", dir=args.scratch))
    begun, error, lines = time.monotonic(), None, []
    try:
        os.environ["KWIN_SCREENSHOT_NO_PERMISSION_CHECKS"] = "1"
        with Desktop() as desktop:
            dictation = Dictation(args, home, desktop, json.loads(json.dumps(behaviour)), **options)
            begun = time.monotonic()
            try:
                steps(dictation)
            except Failed as failure:
                error = str(failure)
                if args.pictures:
                    dictation.picture(Path(args.pictures) / f"{name}.png")
            finally:
                took = time.monotonic() - begun
                events = [(e["time"], f"    site: {e['site']} {e['what']} {e.get('word') or e.get('heard') or e.get('error') or e.get('ms') or ''}")
                          for e in dictation.sites.events]
                lines = [f"  {at - begun:7.3f} {line[:230]}" for at, line in sorted(dictation.lines + events)]
                dictation.close()
    except Exception as failure:  # noqa: BLE001
        error, took = error or f"{type(failure).__name__}: {failure}", time.monotonic() - begun
    if not args.keep:
        shutil.rmtree(home, ignore_errors=True)
    return name, error, took, "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=str(REPO / "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=str(REPO / "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--app", type=Path, help="a packaged Windows build to try instead, with --wine")
    parser.add_argument("--engine", type=Path, help="with --app: take the engine from here, such as $ENGINE_DIR/bin")
    parser.add_argument("--wine", type=Path, help="Wine that can show windows on X11 (see Tests/Windows/run.py)")
    parser.add_argument("--only", help="cases to run, with commas between them")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--scratch", default=None, help="where profiles go for as long as they are used")
    parser.add_argument("--pictures", help="save a picture of every case that fails here")
    parser.add_argument("--keep", action="store_true", help="keep profiles and logs")
    parser.add_argument("--verbose", action="store_true", help="show what happened in every case")
    parser.add_argument("--random", metavar="FROM-TO", help="cases made up from these seeds, such as 1-20, instead")
    args = parser.parse_args()
    if bool(args.app) != bool(args.wine):
        parser.error("--app and --wine go together")
    if args.random:
        first, last = (args.random.split("-") * 2)[:2]
        for seed in range(int(first), int(last) + 1):
            random_case(seed)
        args.only = args.only or ",".join(name for name in CASES if name.startswith("random-"))
    names = args.only.split(",") if args.only else list(CASES)
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for name, error, took, log in pool.map(lambda name: run(args, name), names):
            print(f"{'FAILED' if error else 'ok    '} {name} ({took:.1f} s){': ' + error if error else ''}", flush=True)
            if error or args.verbose:
                print(log, flush=True)
            failed += bool(error)
    print(f"{len(names) - failed} of {len(names)} passed")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
