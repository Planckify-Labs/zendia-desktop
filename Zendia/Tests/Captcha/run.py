#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""End-to-end check of the pictures the CAPTCHA subagent takes, and of what it gives the agent with them.

Runs the built browser on a hidden desktop (Performance/virtual_desktop.py) with a throwaway profile and an agent of its
own, which writes down what it is asked. The challenges are local pages: a grid in the frame of another site, as a real
service's is, and one the page draws itself, each open from the start and each behind a checkbox, which the browser has to
tick. One more checkbox passes when it is ticked. One is a picture with a piece in it, all drawn in a canvas: the keys move
the piece. Two change to their audio challenge, which has to be playable in the panel then: it is played, on a sound server
of the test's own. The sound of one is of another site and comes late, by an audio element that is in no document. The tiles
have lines too fine for the screen, which only a picture drawn anew at twice its scale can show. Takes about a minute.

    Zendia/Tests/Captcha/run.py [--zendia PATH] [--hub PATH] [--shots DIR] [--keep]

Build first: `cargo build --release --workspace --bins` in Zendia/, and Ladybird's Build/release. Needs kwin_wayland,
PipeWire and Python's PIL.
"""
import argparse, concurrent.futures, http.server, io, json, math, os, shutil, signal, struct, subprocess, sys, tempfile
import threading, time, types, wave, zlib
from pathlib import Path

from PIL import Image, ImageStat

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE.parent / "Performance"))
from virtual_desktop import Desktop  # noqa: E402

sys.path.insert(0, str(HERE.parent / "Dictation"))
from run import Dictation, Sound  # noqa: E402

TICKED = ("framed-ticked", "own-ticked", "passes")
ASKS = "Select all images with stripes"
AGENT = """#!/usr/bin/python3 -I
import json, os, sys, time
if "--print" not in sys.argv:
    print("2.1.0 (Claude Code)")
    sys.exit()
asked = sys.stdin.readline()
if json.loads(asked).get("type") != "user":
    sys.exit()  # The browser wants to know the models.
folder = os.environ["CAPTCHA_TURNS"]
name = os.path.join(folder, f"{time.time_ns()}")
open(name + ".part", "w").write(asked)
os.rename(name + ".part", name + ".json")
for line in (
    {"type": "system", "subtype": "init", "session_id": "test"},
    {"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "1. Type the tag."}]}},
    {"type": "result", "subtype": "success", "is_error": False, "result": "1. Type the tag.", "session_id": "test"},
):
    print(json.dumps(line), flush=True)
"""


def stripes(side: int) -> bytes:
    """A PNG of black and white lines, each as thin as a pixel of it."""
    rows = b"".join(b"\0" + bytes(255 * (x % 2) for x in range(side)) for _ in range(side))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB", side, side, 8, 0, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")


GRID = f"""<!doctype html><meta charset=utf-8><title>Challenge</title>
<style>body{{margin:0;font:16px sans-serif;background:#fff}}.told{{display:flex;padding:12px;background:#1a6;color:#fff}}
.told p{{margin:0;flex:1}}.grid{{display:grid;grid-template-columns:repeat(3,120px);gap:8px;padding:12px}}
.grid img{{width:120px;height:120px;display:block}}</style>
<div class=told><p>{ASKS}</p><img src=/example.png width=60 height=60></div>
<div class=grid>{'''<img src=/tile.png onclick="fetch('/picked?CASE')">''' * 9}</div><button>Verify</button>"""
# A service's checkbox: it opens the challenge in the page around it, or passes. The page's own turns into the challenge.
BOX = """<!doctype html><meta charset=utf-8><title>Checkbox</title><body style="margin:0;font:16px sans-serif">
<div id=checkbox role=checkbox aria-checked=false style="width:28px;height:28px;border:1px solid"></div>I am human
<script>checkbox.onclick = () => { fetch("/ticked?CASE");
  setTimeout(() => PASSES ? checkbox.setAttribute("aria-checked", "true") : parent.postMessage("open", "*"), 400); }</script>"""
OWN_BOX = """<div class=captcha-challenge id=own style="width:410px"><label><input type=checkbox id=tick> I'm not a robot</label></div>
<script>tick.onclick = () => { fetch("/ticked?own-ticked");
  setTimeout(() => { own.innerHTML = document.querySelector("template").innerHTML; }, 400); }</script>"""
# A picture with a piece to move, all of it in a canvas that lies under the question too, as hCaptcha draws them.
PIECE = f"""<!doctype html><meta charset=utf-8><title>Challenge</title><body style="margin:0;font:16px sans-serif">
<div style="position:relative;height:470px"><h2 style="margin:0;font-size:16px;height:110px;background:#1a6;color:#fff">{ASKS}</h2>
<canvas id=board role=img width=800 height=940 style="position:absolute;left:0;top:0;width:400px;height:470px"></canvas></div>
<button>Verify</button><script>
const pen = board.getContext("2d"), piece = {{ x: 60, y: 190 }}; let from = null;
const paint = () => {{
  pen.setTransform(2, 0, 0, 2, 0, 0); pen.clearRect(0, 0, 400, 470); pen.fillStyle = "#ebebeb"; pen.fillRect(0, 120, 400, 350);
  for (let y = 130; y < 460; y += 10) for (let x = 10; x < 390; x += 10) {{
    pen.fillStyle = `rgb(${{x * 7 % 90}}, ${{60 + y * 5 % 80}}, 120)`; pen.fillRect(x, y, 10, 10); }}
  pen.fillStyle = "rgba(255, 255, 255, .4)"; pen.fillRect(piece.x - 44, piece.y - 48, 88, 90);
  pen.fillStyle = "#c80"; pen.fillRect(piece.x - 20, piece.y - 20, 40, 40);
  pen.fillStyle = "#2c3038"; pen.beginPath(); pen.roundRect(piece.x - 30, piece.y - 58, 60, 21, 10); pen.fill();
  pen.fillStyle = "#fff"; pen.font = "700 12px sans-serif"; pen.fillText("Move", piece.x - 15, piece.y - 43); }};
paint();
board.onmousedown = e => {{ if (Math.abs(e.offsetX - piece.x) < 44 && Math.abs(e.offsetY - piece.y) < 45) from = [e.offsetX, e.offsetY]; }};
board.onmousemove = e => {{ if (!from) return;
  piece.x += e.offsetX - from[0]; piece.y += e.offsetY - from[1]; from = [e.offsetX, e.offsetY]; paint(); }};
board.onmouseup = () => {{ if (from) fetch(`/dropped?${{Math.round(piece.x)}},${{Math.round(piece.y)}}`); from = null; }};
</script>"""
FILLER = "<p>Some words of the page.</p>" * 40


# The audio challenge of the grid's service. Its colour tells its picture from everything else on the screen.
PINK = (224, 33, 138)
SPOKEN = f"""<body style="margin:0;background:rgb{PINK}"><p>Type what you hear</p><input type=text>
<audio src=/spoken.wav preload=auto></audio>"""
SWITCH = f"<script>fetch('/switch?heard').then(() => {{ document.documentElement.innerHTML = `{SPOKEN}`; }})</script>"
# The same with a sound of another site, which is slow and played by an element that is in no document.
ELSEWHERE = f"""<script>fetch('/switch?elsewhere').then(() => {{ document.documentElement.innerHTML = `{SPOKEN.split("<audio")[0]}
<button aria-label="Listen to audio" class=round data-testid=play>Play</button>`;
  window.spoken = new Audio(`http://127.0.0.1:${{location.port}}/late.wav`); }})</script>"""
SWITCHES = {"heard": SWITCH, "elsewhere": ELSEWHERE}
RATE, TONE = 16000, 440


def tone() -> bytes:
    """Six seconds of one note, as a WAV file."""
    file = io.BytesIO()
    with wave.open(file, "wb") as sound:
        sound.setnchannels(1), sound.setsampwidth(2), sound.setframerate(RATE)
        notes = (int(12000 * math.sin(2 * math.pi * TONE * i / RATE)) for i in range(6 * RATE))
        sound.writeframes(b"".join(struct.pack("<h", note) for note in notes))
    return file.getvalue()


class Sites:
    """The page, on 127.0.0.1, and the service of the challenge, on 127.0.0.2."""

    def __init__(self):
        sites = self
        self.ticked: list[str] = []
        self.picked: list[str] = []
        self.dropped: list[str] = []
        self.switch = {name: threading.Event() for name in SWITCHES}

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                (path, _, query), kind = self.path.partition("?"), "text/html; charset=utf-8"
                service = f"http://127.0.0.2:{sites.port}"
                challenge = f'<iframe src="{service}/challenge?{path[1:]}#hcaptcha.com/frame=challenge" width=410 height=540></iframe>'
                if path.endswith(".png"):
                    body, kind = stripes(240 if path == "/tile.png" else 120), "image/png"
                elif path == "/challenge":
                    asked = PIECE if query == "dragged" else GRID + SWITCHES.get(query, "")
                    body = asked.replace("CASE", query).encode()
                elif path == "/switch":
                    sites.switch[query].wait(60)
                    body = b""
                elif path in ("/spoken.wav", "/late.wav"):
                    time.sleep(1.6 if path == "/late.wav" else 0)
                    body, kind = tone(), "audio/wav"
                elif path == "/dropped":
                    sites.dropped.append(query)
                    body = b""
                elif path == "/picked":
                    sites.picked.append(query)
                    body = b""
                elif path == "/ticked":
                    sites.ticked.append(query)
                    body = b""
                elif path == "/box":
                    body = BOX.replace("CASE", query).replace("PASSES", str(query == "passes").lower()).encode()
                elif path in ("/framed", "/heard", "/elsewhere", "/dragged"):
                    body = f"<!doctype html><title>Framed</title>{FILLER}{challenge}{FILLER}".encode()
                elif path in ("/framed-ticked", "/passes"):
                    body = f"""<!doctype html><title>Checkbox</title>{FILLER}
                        <iframe src="{service}/box?{path[1:]}#hcaptcha.com/frame=checkbox" width=304 height=78></iframe>
                        <div id=here></div><script>onmessage = () => here.innerHTML = `{challenge}`</script>
                        {FILLER}""".encode()
                else:
                    drawn = GRID.split("</style>")[1]
                    style = GRID.split("<style>")[1].split("</style>")[0]
                    body = f"""<!doctype html><title>Drawn</title><style>{style}</style>{FILLER}
                        {OWN_BOX if path == "/own-ticked" else f'<div class=captcha-challenge style="width:410px">{drawn}</div>'}
                        <template>{drawn}</template>{FILLER}""".replace("CASE", path[1:]).encode()
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                try:
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def log_message(self, *_: object) -> None:
                pass

        first = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = first.server_port
        for server in (first, http.server.ThreadingHTTPServer(("127.0.0.2", self.port), Handler)):
            threading.Thread(target=server.serve_forever, daemon=True).start()


def contrast(picture: Image.Image, x: int, y: int) -> float:
    """How much the pixels around a point differ: about 127 for lines of one pixel, about 0 where they ran together."""
    return ImageStat.Stat(picture.convert("L").crop((x - 20, y - 20, x + 20, y + 20))).stddev[0]


def play(desktop: Desktop, sound: Sound, home: Path) -> str:
    """Presses play under the picture of the audio challenge in the panel. Returns what is wrong with what is heard."""
    shown = home / "window.png"
    Dictation.picture(types.SimpleNamespace(wine=None, desktop=desktop), shown)
    picture = Image.open(shown).convert("RGB")
    pink = lambda x, y: all(abs(a - b) < 24 for a, b in zip(picture.getpixel((x, y)), PINK))
    spots = [(x, y) for x in range(940, 1360, 4) for y in range(60, 990, 4) if pink(x, y)]
    if not spots:
        return "no picture of the audio challenge in the panel"
    left, bottom = min(x for x, _ in spots), max(y for _, y in spots)
    recording = home / "heard.wav"
    recorder = subprocess.Popen(["parecord", "-d", "quiet.monitor", "--file-format=wav", f"--rate={RATE}", "--channels=1",
                                 str(recording)], env=sound.environment)  # fmt: skip
    time.sleep(0.5)
    desktop.input.click(left + 8, bottom + 41)
    time.sleep(3)
    Dictation.picture(types.SimpleNamespace(wine=None, desktop=desktop), home / "playing.png")
    recorder.send_signal(signal.SIGINT)
    recorder.wait(5)
    with wave.open(str(recording)) as file:
        count = file.getnframes()
        samples = struct.unpack(f"<{count}h", file.readframes(count))[-RATE:]
    if max(map(abs, samples), default=0) < 1000:
        return "nothing is heard after pressing play"
    turns = sum(a < 0 <= b for a, b in zip(samples, samples[1:]))
    return "" if abs(turns - TONE) < 8 else f"what is heard is not the sound of the challenge: {turns} Hz"


def shoot(args: argparse.Namespace, sites: Sites, name: str) -> list[str]:
    """Has the browser shoot the challenge of the page `name`. Returns what is wrong with what the agent got."""
    wrong: list[str] = []

    def check(what: str, holds: object) -> None:
        if not holds:
            wrong.append(what)

    home = Path(tempfile.mkdtemp(prefix=f"zendia-captcha-{name}-"))
    turns, profile, tools = home / "turns", home / "profile", home / "bin"
    settings = profile / "zendia"
    for folder in (turns, tools, settings):
        folder.mkdir(parents=True)
    (settings / "onboarding.conf").write_text("seen=true\n")
    (settings / "vim.conf").write_text("vim_enabled=true\nshield_enabled=false\n")
    (settings / "zendia.json").write_text(json.dumps({"keymaps": [["n", "<F10>", "agent.summarize_captcha", {}]]}))
    (tools / "claude").write_text(AGENT)
    (tools / "claude").chmod(0o755)
    dead = "http://127.0.0.1:9/none"
    log_path = home / "browser.log"
    with Desktop() as desktop, open(log_path, "w") as log:
        sound = Sound(home, desktop) if name in SWITCHES else None
        environment = {
            "PATH": f"{tools}:/usr/bin", "LANG": "en_US.UTF-8", "HOME": str(home), "SHELL": "/bin/sh",
            "XDG_CONFIG_HOME": str(home / "config"), "XDG_DATA_HOME": str(home / "data"),
            "XDG_CACHE_HOME": str(home / "cache"), "LADYBIRD_HUB": args.hub, "CAPTCHA_TURNS": str(turns),
            "ZENDIA_NO_OS_KEYRING": "1", "ZENDIA_UPDATE_KIND": "source", "ZENDIA_RESOLVING_ENVIRONMENT": "1",
            "ZENDIA_UBLOCK_INSTALL_URL": dead, "ZENDIA_WIDEVINE_UPDATE_URL": dead, "ZENDIA_CAPTCHA_DEBUG": "1",
        } | desktop.environment()  # fmt: skip
        if sound:
            sound.control("set-default-sink", "quiet")
            environment["PULSE_SERVER"] = sound.server
        browser = subprocess.Popen(
            [args.zendia, "--profile-path", str(profile), "--skip-profile-picker", f"http://127.0.0.1:{sites.port}/{name}"],
            env=environment, stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
        )  # fmt: skip
        try:
            wait = time.monotonic() + 40
            said = lambda: log_path.read_text(errors="replace")
            found = "unchecked (" if name in TICKED else "open ("
            while found not in said() and time.monotonic() < wait:
                time.sleep(0.1)
            check("the CAPTCHA was found on the page", found in said())
            check("nothing was clicked before it was asked for", name not in sites.ticked)
            time.sleep(1.5)
            desktop.input.move(400, 500)
            desktop.input.press("f10")
            wait = time.monotonic() + 40
            done = lambda: name == "passes" and "ended: passed" in said()
            while not (asked := sorted(turns.glob("*.json"))) and not done() and time.monotonic() < wait:
                time.sleep(0.1)
            # Long enough for a second shot, or a second click, to show.
            time.sleep(4 if name in TICKED else 1.5)
            if name == "dragged":
                # The picture's label comes first, then the piece's. Held by its middle, the piece goes where the first place
                # of the grid is, and one step on.
                for key in ("s", "a", "a", "l", "space"):
                    desktop.input.press(key)
                    time.sleep(0.5)
                wait = time.monotonic() + 4
                while not sites.dropped and time.monotonic() < wait:
                    time.sleep(0.05)
                check("the label of the piece holds it, and it is let go elsewhere", len(sites.dropped) == 1)
                if sites.dropped:
                    x, y = map(int, sites.dropped[0].split(","))
                    check(f"the piece was moved within the picture: {x}, {y}", (x, y) != (60, 190) and 0 < x < 400 and 120 < y < 470)
            elif name != "passes":
                # The checkbox of the service is still there, and comes first.
                desktop.input.press("s" if name == "framed-ticked" else "a")
                wait = time.monotonic() + 4
                while name not in sites.picked and time.monotonic() < wait:
                    time.sleep(0.05)
                check("the label of a tile picks it", sites.picked.count(name) == 1)
            if sound:
                check("the pictures alone have no player", "sound: none" in said() and "sound: audio" not in said())
                sites.switch[name].set()
                wait = time.monotonic() + 15
                while "sound: audio/wav" not in said() and time.monotonic() < wait:
                    time.sleep(0.1)
                check("the sound of the audio challenge was read", "sound: audio/wav" in said())
                time.sleep(2.5)
                heard = play(desktop, sound, home)
                check(heard, not heard)
            asked = sorted(turns.glob("*.json"))
            if args.shots:
                if sound:
                    for file in home.glob("*ing.png"):
                        shutil.copy(file, Path(args.shots) / f"{name}-{file.name}")
                Dictation.picture(types.SimpleNamespace(wine=None, desktop=desktop), Path(args.shots) / f"{name}.png")
        finally:
            try:
                os.killpg(browser.pid, signal.SIGTERM)
                browser.wait(8)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                pass
            try:
                os.killpg(browser.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            if sound:
                sound.close()

    clicks = sites.ticked.count(name)
    check(f"the checkbox was ticked once: {clicks}", clicks == (name in TICKED))
    if name == "passes":
        check("the check passed", "ended: passed" in said())
        check("the agent was not asked", not asked)
        return finish(args, name, home, said(), wrong)
    check("the engine drew the pictures", "shots:" in said() and "from the last frame" not in said())
    prompt = asked[0].read_text() if asked else ""
    check("the agent was asked once", len(asked) == 1)
    check("the agent was told the instruction", ASKS in prompt)
    check("the agent was told of the labels", "is labeled for the keys, and the labels are in the pictures" in prompt)
    pictures = {path.name: Image.open(io.BytesIO(path.read_bytes())) for path in home.rglob("attachments/*/*.jpg")}
    if args.shots:
        for file, picture in pictures.items():
            picture.save(Path(args.shots) / f"{name}-{file.replace('.jpg', '.png')}")
    area = pictures.get("captcha-challenge-area.jpg")
    example = pictures.get("captcha-instruction-example.jpg")
    check("the agent got the area", area)
    check("the agent got the instruction's example", example or name == "dragged")
    if area and name == "dragged":
        # What is drawn is 400 by 350, with a little room around it.
        check(f"the area is what is drawn, not the question: {area.size}", 800 <= area.width <= 812 and 700 <= area.height <= 740)
    elif area:
        # The box of the grid is 410 by 400, and there is a little room around it where the challenge goes on.
        check(f"the area is the grid alone, twice its size: {area.size}", area.width == 820 and 800 <= area.height <= 820)
        check("the area starts where the frame's page does", area.convert("L").crop((0, 200, 3, 600)).getextrema()[0] > 200)
        # The first tile is 12 from there.
        check("the tiles are where they are on the page", contrast(area, 24 + 20, 200) > 90)
        middle = (area.width // 2, area.height // 2)
        check(f"the area is as sharp as its size: {contrast(area, *middle):.0f}", contrast(area, *middle) > 90)
    if example:
        at = (example.width - 100, example.height // 2)
        check(f"the example is as sharp as its size: {contrast(example, *at):.0f}", contrast(example, *at) > 90)
    return finish(args, name, home, said(), wrong)


def finish(args: argparse.Namespace, name: str, home: Path, log: str, wrong: list[str]) -> list[str]:
    if wrong:
        wrong.append(f"the end of the log:\n{chr(10).join(l for l in log.splitlines() if 'captcha' in l)[-2500:]}")
    if args.keep:
        print(f"  {name}: kept in {home}")
    else:
        shutil.rmtree(home, ignore_errors=True)
    return wrong


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--zendia", default=str(REPO / "Zendia/target/release/zendia"))
    parser.add_argument("--hub", default=str(REPO / "Build/release/libexec/ladybird-hub"))
    parser.add_argument("--shots", help="save the pictures, and one of the window, here")
    parser.add_argument("--keep", action="store_true", help="keep the profiles and logs")
    args = parser.parse_args()
    for path in (args.zendia, args.hub):
        if not os.access(path, os.X_OK):
            sys.exit(f"not built: {path}")
    if args.shots:
        Path(args.shots).mkdir(parents=True, exist_ok=True)

    sites = Sites()
    names = ["heard", "elsewhere", "framed", "drawn", "dragged", *TICKED]
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        outcomes = list(pool.map(lambda name: shoot(args, sites, name), names))
    for name, wrong in zip(names, outcomes):
        print(f"{name}: {'ok' if not wrong else 'FAILED'}")
        for what in wrong:
            print(f"  {what}")
    return int(any(outcomes))


if __name__ == "__main__":
    sys.exit(main())
