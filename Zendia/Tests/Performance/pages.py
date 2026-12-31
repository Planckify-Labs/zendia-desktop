# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The pages the performance tests load, and the local server for them. The pages are the same bytes on every run."""

import io
import json
import math
import mimetypes
import queue
import random
import threading
import time
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlsplit

HOSTS = 12  # 127.0.0.1 to 127.0.0.12: each is a site of its own, with a process of its own.

WORDS = "river stone light paper window garden signal copper thread meadow engine harbor velvet cinder orbit".split()


def article(paragraphs: int, seed: int = 1) -> str:
    rng = random.Random(seed)
    parts = []
    for index in range(paragraphs):
        words = " ".join(rng.choice(WORDS) for _ in range(45))
        parts.append(
            f'<section class="card c{index % 7}"><h2>{rng.choice(WORDS).title()} {index}</h2><p>{words} '
            f'<a href="#s{index}">{rng.choice(WORDS)}</a> <code>{rng.choice(WORDS)}()</code></p>'
            f"<ul>{''.join(f'<li><span>{rng.choice(WORDS)}</span><b>{n}</b></li>' for n in range(6))}</ul></section>"
        )
    return "".join(parts)


STYLE = """body{font:15px/1.5 sans-serif;margin:0;background:#fafafa;color:#222}main{max-width:960px;margin:auto;
display:grid;grid-template-columns:repeat(2,1fr);gap:12px;padding:12px}.card{border-radius:8px;padding:12px;
background:#fff;box-shadow:0 1px 4px #0003}.card h2{font-size:18px;margin:0 0 6px}.card ul{display:flex;gap:6px;
flex-wrap:wrap;padding:0;list-style:none}.card li{border:1px solid #ddd;border-radius:4px;padding:2px 6px}
.card li:nth-child(odd) b{color:#06c}""" + "".join(
    f".c{n} h2{{color:hsl({n * 50} 60% 40%)}}.c{n} a:hover{{color:red}}" for n in range(7)
)

REPORT = """const report = (kind, data) => navigator.sendBeacon('/report', JSON.stringify({kind, ...data}));"""


def hum() -> bytes:
    """A second of a sound too quiet to hear."""
    file = io.BytesIO()
    with wave.open(file, "wb") as sound:
        sound.setnchannels(1)
        sound.setsampwidth(2)
        sound.setframerate(8000)
        sound.writeframes(
            b"".join(round(40 * math.sin(math.tau * 200 * n / 8000)).to_bytes(2, "little", signed=True) for n in range(8000))
        )
    return file.getvalue()


# A click anywhere starts the sound, as pages may not start it themselves.
PLAYER = f"""<audio src=/hum.wav loop></audio><script>{REPORT}const audio = document.querySelector('audio');
addEventListener('click', () => audio.play()); audio.onplaying = () => report('playing', {{}});
onload = () => report('ready', {{}});</script>"""

PAGES = {
    # Changes colour on each key: the next frame of the page is that key's answer.
    "/key.html": lambda: f"""<!doctype html><title>Key</title><style>{STYLE}</style><main>{article(8)}</main>
<script>{REPORT}let on = false;
addEventListener('keydown', event => {{ on = !on; document.body.style.background = on ? '#cde' : '#fafafa'; }});
onload = () => report('ready', {{}});</script>""",
    # A long article to scroll. Reports how evenly its frames came.
    "/scroll.html": lambda: f"""<!doctype html><title>Scroll</title><style>{STYLE}</style><main>{article(600)}</main>
<script>{REPORT}let times = [], idle;
const step = now => {{ times.push(now); if (idle) requestAnimationFrame(step); }};
addEventListener('scroll', () => {{ if (!idle) {{ times = []; requestAnimationFrame(step); }} clearTimeout(idle);
  idle = setTimeout(() => {{ idle = null; report('scroll', {{times, y: scrollY}}); }}, 300); }});
onload = () => report('ready', {{}});</script>""",
    # Loads itself again and again, and reports how each load went.
    "/load.html": lambda: f"""<!doctype html><title>Load</title><link rel=stylesheet href=/style.css>
<main>{article(400)}</main><script src=/work.js></script>
<script>{REPORT}onload = () => requestAnimationFrame(() => setTimeout(() => {{
  const nav = performance.getEntriesByType('navigation')[0], paint = performance.getEntriesByName('first-contentful-paint')[0];
  const n = +new URLSearchParams(location.search).get('n');
  report('load', {{n, response: nav?.responseEnd, dcl: nav?.domContentLoadedEventEnd, load: nav?.loadEventStart, fcp: paint?.startTime}});
  if (n > 0) setTimeout(() => location.replace('/load.html?n=' + (n - 1)), 300);
}}, 50));</script>""",
    "/style.css": lambda: STYLE,
    "/work.js": lambda: """const totals = new Map(); for (const card of document.querySelectorAll('.card')) {
  const name = card.querySelector('h2').textContent.split(' ')[0];
  totals.set(name, (totals.get(name) || 0) + card.querySelectorAll('li').length);
  card.dataset.total = totals.get(name); }""",
    "/hum.wav": hum,
    # Music: a sound, and nothing that moves.
    "/sound.html": lambda: f"<!doctype html><title>Sound</title>{PLAYER}",
    # A film: a sound, and 30 pictures a second.
    "/film.html": lambda: f"""<!doctype html><title>Film</title><canvas width=1280 height=720></canvas>{PLAYER}
<script>const canvas = document.querySelector('canvas').getContext('2d'); let picture = 0;
audio.addEventListener('playing', () => setInterval(() => {{ canvas.fillStyle = `hsl(${{++picture % 360}} 50% 50%)`;
  canvas.fillRect(0, 0, 1280, 720); }}, 1000 / 30), {{once: true}});</script>""",
    "/tab.html": lambda: f"""<!doctype html><title>Tab</title><style>{STYLE}</style><main>{article(120)}</main>
<script>{REPORT}onload = () => report('ready', {{}});</script>""",
}  # fmt: skip

SPEEDOMETER_HOOK = f"""<script>{REPORT}const watch = setInterval(() => {{
  const metrics = globalThis.benchmarkClient?.metrics; if (!metrics?.Score) return; clearInterval(watch);
  report('speedometer', {{score: metrics.Score.mean, delta: metrics.Score.percentDelta, values: metrics.Score.values,
    tests: Object.fromEntries(Object.entries(metrics).filter(([k, m]) => !m.parent && !/^(Score|Geomean|Iteration-.*)$/.test(k)).map(([k, m]) => [k, m.mean]))}});
}}, 500);
addEventListener('error', e => report('error', {{text: String(e.message)}}));</script></head>"""


class Server:
    def __init__(self, speedometer: Path | None = None):
        self.reports: queue.Queue[dict] = queue.Queue()
        cache = self.pages = {
            path: body if isinstance(body := make(), bytes) else body.encode() for path, make in PAGES.items()
        }
        reports = self.reports

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_: object) -> None:
                pass

            def answer(self, status: int, body: bytes = b"", kind: str = "text/html; charset=utf-8") -> None:
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
                reports.put(json.loads(body) | {"t": time.monotonic_ns()})
                self.answer(204)

            def do_GET(self) -> None:
                path = urlsplit(self.path).path
                if path in cache:
                    self.answer(200, cache[path], mimetypes.guess_type(path)[0] or "text/html; charset=utf-8")
                    return
                if speedometer and path.startswith("/speedometer/"):
                    file = (speedometer / path.removeprefix("/speedometer/")).resolve()
                    if file.is_dir():
                        file /= "index.html"
                    if file.is_relative_to(speedometer.resolve()) and file.is_file():
                        body = file.read_bytes()
                        if path == "/speedometer/index.html":
                            body = body.replace(b"</head>", SPEEDOMETER_HOOK.encode(), 1)
                        self.answer(200, body, mimetypes.guess_type(file.name)[0] or "application/octet-stream")
                        return
                self.answer(404)

        self.servers = []
        port = 0
        for host in range(1, HOSTS + 1):
            server = ThreadingHTTPServer((f"127.0.0.{host}", port), Handler)
            server.daemon_threads = True
            port = server.server_address[1]
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.servers.append(server)
        self.port = port

    def url(self, path: str, host: int = 1) -> str:
        return f"http://127.0.0.{host}:{self.port}{path}"

    def wait(self, kind: str, timeout: float) -> dict | None:
        deadline = time.monotonic() + timeout
        while (left := deadline - time.monotonic()) > 0:
            try:
                report = self.reports.get(timeout=left)
            except queue.Empty:
                break
            if report["kind"] == "error":
                print("  page error:", report["text"], flush=True)
            if report["kind"] == kind:
                return report
        return None

    def close(self) -> None:
        for server in self.servers:
            server.shutdown()
            server.server_close()
