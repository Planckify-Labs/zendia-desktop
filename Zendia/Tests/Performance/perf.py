#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Measures an installed Zendia and compares measurements. See Zendia/Documentation/Performance.md.

    perf.py install DIR                                 (a private copy of the last release build)
    perf.py run --prefix DIR --out FILE [suite ...]     (suites: size startup ui page memory idle engine)
    perf.py show FILE
    perf.py compare BEFORE AFTER

Measure a copy from `install`, not the build folder or the Zendia in use: cold starts drop its files from memory, which
only works while no running browser holds them. Suites run one after another, never at once.
"""

import argparse
import datetime
import json
import os
import platform
import re
import select
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from pages import HOSTS, Server
from virtual_desktop import Desktop

SOURCE_ROOT = Path(__file__).resolve().parents[3]
FRAME_MS = 1000 / 60


def percentile(values: list[float], percent: float) -> float:
    values = sorted(values)
    position = (len(values) - 1) * percent / 100
    low = int(position)
    high = min(low + 1, len(values) - 1)
    return values[low] + (values[high] - values[low]) * (position - low)


class Results:
    def __init__(self) -> None:
        self.metrics: dict[str, dict] = {}

    def add(self, name: str, unit: str, values: list[float] | float, better: str = "lower") -> None:
        samples = [round(float(v), 3) for v in (values if isinstance(values, list) else [values]) if v is not None]
        if not samples:
            print(f"  {name}: NOT MEASURED", flush=True)
            self.metrics[name] = {"unit": unit, "better": better, "samples": []}
            return
        entry = {"unit": unit, "better": better, "median": round(statistics.median(samples), 3)}
        if len(samples) > 1:
            entry |= {"min": min(samples), "p95": round(percentile(samples, 95), 3), "max": max(samples)}
        self.metrics[name] = entry | {"samples": samples}
        spread = f"  (min {entry['min']}, p95 {entry['p95']}, n={len(samples)})" if len(samples) > 1 else ""
        print(f"  {name}: {entry['median']} {unit}{spread}", flush=True)


class Browser:
    """One run of Zendia on the hidden desktop, with its performance log."""

    ad_blocker: str | None = None  # Where profiles get uBlock Origin from. Without one they have no ad blocker.

    def __init__(self, desktop: Desktop, prefix: Path, home: Path, urls: list[str]):
        self.desktop = desktop
        self.log_path = desktop.runtime / "perf.jsonl"
        self.log_path.unlink(missing_ok=True)
        self.records: list[dict] = []
        self.offset = 0
        # NB: A profile of its own, not `--temporary-profile`: a real start does not make a new engine profile, and the
        #     Hub keeps temporary ones in /tmp for good when the browser is killed.
        profile = home / "profile"
        settings = profile / "zendia"
        if not settings.exists():
            settings.mkdir(parents=True)
            (settings / "onboarding.conf").write_text("seen=true\n")
            shield = "true" if self.ad_blocker else "false"
            (settings / "vim.conf").write_text(f"vim_enabled=false\nshield_enabled={shield}\n")
        for name in ("session.json", "session.conf", "last-session.conf"):
            (settings / name).unlink(missing_ok=True)  # Every start has the same tabs: those in `urls`.
        dead = "http://127.0.0.1:9/none"
        self.environment = {
            "PATH": "/usr/bin", "LANG": "en_US.UTF-8", "HOME": str(home), "SHELL": "/bin/sh",
            "XDG_CONFIG_HOME": str(home / "config"), "XDG_DATA_HOME": str(home / "data"),
            "XDG_CACHE_HOME": str(home / "cache"),
            "ZENDIA_NO_OS_KEYRING": "1", "ZENDIA_UPDATE_KIND": "source", "ZENDIA_UBLOCK_INSTALL_URL": self.ad_blocker or dead,
            "ZENDIA_WIDEVINE_UPDATE_URL": dead, "ZENDIA_PERF_LOG": str(self.log_path),
        } | desktop.environment()  # fmt: skip
        self.output = open(home / "browser.log", "a")
        self.started = time.monotonic_ns()
        self.command = [str(prefix / "zendia"), "--profile-path", str(profile), "--skip-profile-picker"]
        self.process = subprocess.Popen(
            [*self.command, *urls],
            env=self.environment, stdout=self.output, stderr=self.output, start_new_session=True,
        )  # fmt: skip

    def launch_again(self, *arguments: str) -> None:
        """Starts Zendia once more on the same profile: the browser that runs takes what it is asked to open."""
        # The log is the running browser's: this process would add a start of its own to it.
        environment = {name: value for name, value in self.environment.items() if name != "ZENDIA_PERF_LOG"}
        subprocess.run(
            [*self.command, *arguments],
            env=environment, stdout=self.output, stderr=self.output, timeout=40, check=True,
        )  # fmt: skip

    def read(self) -> list[dict]:
        try:
            with open(self.log_path, "rb") as file:
                file.seek(self.offset)
                data = file.read()
        except FileNotFoundError:
            return self.records
        end = data.rfind(b"\n") + 1
        self.offset += end
        self.records += [json.loads(line) for line in data[:end].splitlines()]
        return self.records

    def wait(self, event: str, since: int = 0, timeout: float = 20, **fields: object) -> dict | None:
        deadline = time.monotonic() + timeout
        seen = 0
        while time.monotonic() < deadline:
            records = self.read()
            for record in records[seen:]:
                if record["e"] == event and record["t"] >= since and all(record.get(k) == v for k, v in fields.items()):
                    return record
            seen = len(records)
            if self.process.poll() is not None:
                raise RuntimeError(f"Zendia ended early ({self.process.returncode}); see {self.output.name}")
            time.sleep(0.002)
        return None

    def since(self, start: int, event: str = "frame") -> list[dict]:
        return [record for record in self.read() if record["t"] >= start and record["e"] == event]

    def settle(self, quiet: float = 0.3, timeout: float = 4) -> bool:
        """Waits until no window has drawn for `quiet` seconds. False when it never stopped drawing."""
        deadline = time.monotonic() + timeout
        begin = time.monotonic_ns()
        while time.monotonic() < deadline:
            last = max((r["t"] for r in self.read()[-50:] if r["e"] in ("frame", "stall")), default=0)
            if time.monotonic_ns() - max(last, begin) > quiet * 1e9:
                return True
            time.sleep(0.01)
        return False

    def processes(self) -> dict[int, str]:
        """Every process of this browser, by the runtime folder in its environment or by its parents."""
        parents, names, mine = {}, {}, {self.process.pid}
        marker = f"XDG_RUNTIME_DIR={self.desktop.runtime}".encode()
        for entry in Path("/proc").iterdir():
            if not entry.name.isdigit():
                continue
            pid = int(entry.name)
            try:
                stat = (entry / "stat").read_text()
                parents[pid] = int(stat.rpartition(")")[2].split()[1])
                names[pid] = os.path.basename(os.readlink(entry / "exe"))
                if marker in (entry / "environ").read_bytes().split(b"\0"):
                    mine.add(pid)
            except (OSError, ValueError):
                continue
        for pid in parents:
            chain, walk = [], pid
            while walk in parents and walk not in mine:
                chain.append(walk)
                walk = parents[walk]
            if walk in mine:
                mine.update(chain)
        return {pid: names[pid] for pid in mine if "zendia" in names.get(pid, "") or "ladybird" in names.get(pid, "")}

    def kill(self) -> None:
        for pid in self.processes():
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        self.process.wait()
        self.output.close()

    def close(self) -> dict[str, float] | None:
        """Closes the window as a person does. Returns how long that took, or None when it had to be killed."""
        sent = self.desktop.input.press("ctrl+shift+w")
        # NB: `Popen.wait` with a time limit looks only now and then, up to 50 ms late.
        ended_file = os.pidfd_open(self.process.pid)
        has_ended = select.select([ended_file], [], [], 10)[0]
        ended = time.monotonic_ns()
        os.close(ended_file)
        if not has_ended:
            self.kill()
            return None
        marks = {r["name"]: r["t"] for r in self.read() if r["e"] == "mark"} | {"process_ended": ended}
        self.kill()
        steps = ("windows_closed", "services_stopped", "hub_stopped", "process_ended")
        return {step: (marks[step] - sent) / 1e6 for step in steps if step in marks}


class Session:
    def __init__(self, desktop: Desktop, server: Server, prefix: Path, scratch: Path):
        self.desktop, self.server, self.prefix, self.scratch = desktop, server, prefix, scratch
        self.homes = 0

    def new_home(self) -> Path:
        self.homes += 1
        return self.scratch / f"home{self.homes}"

    def open(self, urls: list[str], home: Path | None = None) -> Browser:
        browser = Browser(self.desktop, self.prefix, home or self.new_home(), urls)
        try:
            if not browser.wait("frame"):
                raise RuntimeError("Zendia drew no frame")
        except BaseException:
            browser.kill()
            raise
        return browser


def install_ad_blocker(session: Session) -> Path:
    """A home whose profile has uBlock Origin, which Zendia itself installs at its first start."""
    home = session.new_home()
    browser = session.open([], home)
    try:
        deadline = time.monotonic() + 40
        while "installed uBlock Origin" not in (home / "browser.log").read_text():
            if time.monotonic() > deadline:
                raise RuntimeError(f"uBlock Origin was not installed; see {home / 'browser.log'}")
            time.sleep(0.1)
        time.sleep(6)  # It reads its filter lists now, and keeps the result for the next start.
        browser.close()
    except BaseException:
        browser.kill()
        raise
    return home


def drop_from_memory(folder: Path) -> None:
    for path in folder.rglob("*"):
        if path.is_file() and not path.is_symlink():
            descriptor = os.open(path, os.O_RDONLY)
            os.posix_fadvise(descriptor, 0, 0, os.POSIX_FADV_DONTNEED)
            os.close(descriptor)


def folder_bytes(path: Path) -> int:
    files = [path] if path.is_file() else [p for p in path.rglob("*") if p.is_file() and not p.is_symlink()]
    return sum(file.stat().st_size for file in files)


def suite_size(session: Session, results: Results) -> None:
    megabyte = 1024 * 1024
    results.add("size.installed", "MB", folder_bytes(session.prefix) / megabyte)
    results.add("size.zendia_binary", "MB", folder_bytes(session.prefix / "bin" / "zendia") / megabyte)
    for part in ("bin", "libexec", "lib", "share"):
        if (session.prefix / part).is_dir():
            results.add(f"size.{part}", "MB", folder_bytes(session.prefix / part) / megabyte)


def suite_startup(session: Session, results: Results) -> None:
    url = session.server.url("/tab.html")

    def once(home: Path, urls: list[str], cold: bool, close: bool = False) -> dict[str, float]:
        if cold:
            drop_from_memory(session.prefix)
        browser = session.open(urls, home)
        try:
            marks = {r["name"]: r["t"] for r in browser.read() if r["e"] == "mark"}
            times = {name: marks[name] for name in ("main", "hub_spawned", "hub_ready")}
            times["window"] = browser.wait("window")["t"]
            times["first_frame"] = browser.wait("frame")["t"]
            if urls:
                page = browser.wait("page_frame", first=True)
                shown = browser.wait("frame", since=page["t"]) if page else None
                times["page_shown"] = shown["t"] if shown else None
            else:
                # A key pressed before the window has the keyboard is lost, so press until one arrives.
                key, deadline = None, time.monotonic() + 5
                while not key and time.monotonic() < deadline:
                    session.desktop.input.press("shift")
                    key = browser.wait("key", timeout=0.005)
                times["answers_keys"] = key["t"] if key else None
            time.sleep(0.8)
            out = {name: (t - browser.started) / 1e6 for name, t in times.items() if t}
            out["longest_stall"] = max([r["us"] / 1000 for r in browser.since(0, "stall")], default=0)
            if close and (closed := browser.close()):
                out |= closed
            return out
        finally:
            if browser.process.poll() is None:
                browser.kill()

    def record(kind: str, runs: list[dict], names: list[str]) -> None:
        for name in names:
            results.add(f"startup.{kind}.{name}", "ms", [run[name] for run in runs if name in run])

    names = ["main", "hub_spawned", "hub_ready", "window", "first_frame", "answers_keys", "longest_stall"]
    record("first_ever", [once(session.new_home(), [], cold=True) for _ in range(3)], names)
    home = session.new_home()
    once(home, [], cold=False)
    record("cold", [once(home, [], cold=True) for _ in range(5)], names)
    warm = [once(home, [], cold=False, close=run < 5) for run in range(10)]
    record("warm", warm, names)
    record("warm_with_page", [once(home, [url], cold=False) for _ in range(5)], ["first_frame", "page_shown"])
    record("quit", warm, ["windows_closed", "services_stopped", "hub_stopped", "process_ended"])


def intervals(frames: list[dict]) -> list[float]:
    return [(b["t"] - a["t"]) / 1e6 for a, b in zip(frames, frames[1:])]


def cost(frame: dict) -> float:
    """The UI thread's own work for a frame, in ms: all but waiting for the display."""
    return sum(frame[part] for part in ("tasks", "tree", "layout", "render", "present")) / 1000


def was_working(gap: float, frame: dict) -> bool:
    """Whether the UI spent the `gap` (ms) before `frame` on it. If not, there was nothing to draw and no frame was
    dropped: the text cursor begins to fade a while after a key, for one."""
    return cost(frame) + frame["wait"] / 1000 >= gap / 2


def animation(frames: list[dict]) -> tuple[list[dict], bool]:
    """The frames up to the first pause, and whether there was one. A pause is a gap the UI did not spend working: a gap
    it did spend working is a dropped frame of the same animation."""
    for index in range(1, len(frames)):
        gap = (frames[index]["t"] - frames[index - 1]["t"]) / 1e6
        if gap > 40 and not was_working(gap, frames[index]):
            return frames[:index], True
    return frames, bool(frames) and time.monotonic_ns() - frames[-1]["t"] > 80e6


def wait_for_animation(browser: Browser, sent: int, timeout: float = 2.5) -> tuple[list[dict], bool]:
    # NB: From when the key arrived, so that a frame already on its way does not pass for the answer.
    key = browser.wait("key", since=sent, timeout=1)
    if not key:
        return [], False
    sent = key["t"]
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        frames, ended = animation(browser.since(sent))
        if ended:
            return frames, True
        time.sleep(0.01)
    return frames, False


def add_animation(results: Results, name: str, runs: list[list[dict]]) -> None:
    gaps = [gap for frames in runs for gap in intervals(frames)]
    late = [gap > 1.5 * FRAME_MS and was_working(gap, frame) for frames in runs
            for gap, frame in zip(intervals(frames), frames[1:])]  # fmt: skip
    costs = [cost(frame) for frames in runs for frame in frames]
    if len(gaps) < 5:
        return
    results.add(f"{name}.frame_p95", "ms", percentile(gaps, 95))
    results.add(f"{name}.late_frames", "%", 100 * sum(late) / len(late))
    results.add(f"{name}.frame_work_median", "ms", statistics.median(costs))
    results.add(f"{name}.frame_work_p95", "ms", percentile(costs, 95))
    results.add(f"{name}.slowest_frame", "ms", [max(cost(frame) for frame in frames) for frames in runs])


def suite_ui(session: Session, results: Results) -> None:
    urls = [session.server.url("/tab.html", host) for host in (1, 2)]
    browser = session.open(urls)
    press = session.desktop.input.press
    try:
        for _ in urls:
            session.server.wait("ready", 20)
        time.sleep(3)

        def measure(name: str, combo: str, undo: str | None, times: int = 6) -> None:
            answers, lengths, runs = [], [], []
            for _ in range(times):
                sent = press(combo)
                frames, ended = wait_for_animation(browser, sent)
                if frames:
                    answers.append((frames[0]["t"] - sent) / 1e6)
                    runs.append(frames)
                    if ended:
                        lengths.append((frames[-1]["t"] - sent) / 1e6)
                if undo:
                    wait_for_animation(browser, press(undo))
                time.sleep(0.15)
            results.add(f"ui.{name}.answer", "ms", answers)
            results.add(f"ui.{name}.done", "ms", lengths)
            add_animation(results, f"ui.{name}", runs)

        started = time.monotonic_ns()
        measure("palette_open", "ctrl+k", "esc")
        # Words that leave fewer and fewer results: the palette's glass is drawn anew at each height. That is only the
        # first time, so this comes before other typing.
        answers, slowest = [], []
        for word in ("reload", "screenshot", "print", "zoomin"):
            wait_for_animation(browser, press("ctrl+k"))
            for letter in word:
                sent = press(letter)
                frames, _ended = wait_for_animation(browser, sent)
                if frames:
                    answers.append((frames[0]["t"] - sent) / 1e6)
                    slowest.append(max(cost(frame) for frame in frames))
                time.sleep(0.15)
            wait_for_animation(browser, press("esc"))
        results.add("ui.palette_search.answer", "ms", answers)
        results.add("ui.palette_search.slowest_frame", "ms", slowest)
        over = sum(ms > FRAME_MS for ms in slowest)
        results.add("ui.palette_search.keys_over_budget", "%", 100 * over / max(len(slowest), 1))

        wait_for_animation(browser, press("ctrl+k"))
        measure("palette_type", "a", None, 10)
        wait_for_animation(browser, press("esc"))
        measure("new_tab_bar_open", "ctrl+t", "esc")
        measure("app_menu_open", "f10", "esc")
        # A panel that grows out of its button, over the see-through sidebar.
        measure("bookmark_panel_open", "ctrl+d", "esc")
        measure("library_open", "alt+shift+l", "alt+shift+l")
        measure("compact_toggle", "ctrl+s", None, 8)
        measure("tab_switch", "ctrl+tab", None, 8)

        # A second window, and closing it again.
        opened, shown = [], []
        for _ in range(4):
            sent = press("ctrl+n")
            window = browser.wait("window", since=sent, timeout=5)
            frame = browser.wait("frame", since=sent, timeout=5, w=window["w"]) if window else None
            if frame:
                opened.append((window["t"] - sent) / 1e6)
                shown.append((frame["t"] - sent) / 1e6)
            time.sleep(0.6)
            press("ctrl+shift+w")
            time.sleep(0.6)
        results.add("ui.new_window.created", "ms", opened)
        results.add("ui.new_window.first_frame", "ms", shown)

        # The mouse going up and down the sidebar's rows (the sidebar is on the right) for 2 s.
        begin = time.monotonic_ns()
        for step in range(250):
            session.desktop.input.move(Desktop.WIDTH - 110, 200 + abs(step * 4 % 240 - 120))
            time.sleep(0.008)
        frames = browser.since(begin)
        results.add("ui.hover_sidebar.frames_per_second", "fps", len(frames) / 2, "higher")
        add_animation(results, "ui.hover_sidebar", [frames])
        stalls = [r["us"] / 1000 for r in browser.since(started, "stall")]
        results.add("ui.stalls_over_50ms", "count", len(stalls))
        results.add("ui.longest_stall", "ms", max(stalls, default=0))
    finally:
        browser.kill()


def suite_page(session: Session, results: Results) -> None:
    server, press = session.server, session.desktop.input.press
    middle = (Desktop.WIDTH / 2, Desktop.HEIGHT / 2)
    browser = session.open([server.url("/key.html")])
    try:
        server.wait("ready", 20)
        browser.settle(0.8, 6)
        session.desktop.input.move(*middle)
        time.sleep(0.2)
        # NB: The page is focused by a click, as a person would.
        session.desktop.input._send(4, 2, b"\x10\x01\0\0\x01\0\0\0")
        session.desktop.input._send(4, 2, b"\x10\x01\0\0\0\0\0\0")
        browser.settle(0.5)
        page, screen = [], []
        for _ in range(30):
            sent = press("a")
            frame = browser.wait("page_frame", since=sent, timeout=1)
            if frame:
                page.append((frame["t"] - sent) / 1e6)
                shown = browser.wait("frame", since=frame["t"], timeout=1)
                screen.append((shown["t"] - sent) / 1e6)
            time.sleep(0.15)
        results.add("page.key_to_page_frame", "ms", page)
        results.add("page.key_to_screen", "ms", screen)
    finally:
        browser.kill()

    browser = session.open([server.url("/scroll.html")])
    try:
        server.wait("ready", 30)
        browser.settle(0.8, 6)
        session.desktop.input.move(*middle)
        time.sleep(0.2)
        begin = time.monotonic_ns()
        # NB: As often as a real wheel or touchpad reports. At the display's own rate the two drift past each other, and a
        #     frame without a new position in time for it counts as late.
        for step in range(1, 376):
            session.desktop.input.scroll(7.2)
            time.sleep(max(0, begin / 1e9 + step / 125 - time.monotonic()))
        end = time.monotonic_ns()
        report = server.wait("scroll", 5)
        if report and report["y"] > 0:
            frames = [r for r in browser.since(begin, "page_frame") if r["t"] <= end]
            gaps = intervals(frames)
            results.add("page.scroll.frames_per_second", "fps", len(frames) / ((end - begin) / 1e9), "higher")
            results.add("page.scroll.frame_p95", "ms", percentile(gaps, 95))
            results.add("page.scroll.late_frames", "%", 100 * sum(g > 1.5 * FRAME_MS for g in gaps) / len(gaps))
            script = [b - a for a, b in zip(report["times"], report["times"][1:])]
            results.add("page.scroll.script_frame_p95", "ms", percentile(script, 95))
        else:
            results.add("page.scroll.frames_per_second", "fps", [], "higher")
    finally:
        browser.kill()

    browser = session.open([server.url("/load.html?n=12")])
    try:
        loads = [report for _ in range(13) if (report := server.wait("load", 20))]
        for name in ("response", "fcp", "dcl", "load"):
            # NB: The first load starts the page's process as well; it is part of `startup.warm_with_page`.
            results.add(f"page.load.{name}", "ms", [load[name] for load in loads[1:] if load.get(name)])
    finally:
        browser.kill()


def proportional_memory(pid: int) -> float:
    # NB: What is swapped out counts too: without it, the same build seems a fifth smaller on a machine short of memory.
    text = Path(f"/proc/{pid}/smaps_rollup").read_text()
    return sum(int(re.search(rf"^{field}:\s+(\d+)", text, re.MULTILINE)[1]) for field in ("Pss", "SwapPss")) / 1024


def gpu_state(pids: list[int]) -> tuple[float, int]:
    """GPU memory in MB and GPU time in ns, from the DRM counters, each DRM client counted once."""
    clients = {}
    for pid in pids:
        try:
            for info in Path(f"/proc/{pid}/fdinfo").iterdir():
                text = info.read_text()
                if client := re.search(r"^drm-client-id:\s+(\d+)", text, re.MULTILINE):
                    # NB: "resident" only: "total" counts what is not in memory, and "memory" is an older name of it.
                    memory = sum(int(m) for m in re.findall(r"^drm-resident-(?:vram|gtt):\s+(\d+) KiB", text, re.M))
                    clients[client[1]] = (
                        memory / 1024,
                        sum(int(ns) for ns in re.findall(r"^drm-engine-\w+:\s+(\d+) ns", text, re.MULTILINE)),
                    )
        except OSError:
            continue
    return sum(c[0] for c in clients.values()), sum(c[1] for c in clients.values())


def role(name: str) -> str:
    return name.removeprefix("ladybird-").removeprefix("zendia-") or name


def suite_memory(session: Session, results: Results) -> None:
    def snapshot(browser: Browser, name: str) -> None:
        by_role: dict[str, float] = {}
        unreadable = []
        processes = browser.processes()
        for pid, program in processes.items():
            try:
                by_role[role(program)] = by_role.get(role(program), 0) + proportional_memory(pid)
            except (OSError, TypeError):
                unreadable.append(program)
        if unreadable:
            print(f"  (could not read the memory of {', '.join(unreadable)})")
        results.add(f"memory.{name}.total", "MB", sum(by_role.values()))
        for program, size in sorted(by_role.items(), key=lambda item: -item[1]):
            if size >= 5:
                results.add(f"memory.{name}.{program}", "MB", size)
        results.add(f"memory.{name}.on_gpu", "MB", gpu_state(list(processes))[0])
        results.add(f"memory.{name}.processes", "count", len(processes))

    browser = session.open([])
    try:
        time.sleep(5)
        snapshot(browser, "empty")
    finally:
        browser.kill()

    tabs = 10
    browser = session.open([session.server.url("/tab.html", 1 + index % HOSTS) for index in range(tabs)])
    try:
        ready = sum(session.server.wait("ready", 10) is not None for _ in range(tabs))
        print(f"  {ready} of {tabs} tabs loaded")
        time.sleep(5)
        snapshot(browser, "ten_tabs")
        for _ in range(tabs - 1):
            session.desktop.input.press("ctrl+w")
            time.sleep(0.4)
        time.sleep(8)
        snapshot(browser, "nine_closed")
    finally:
        browser.kill()


def suite_idle(session: Session, results: Results) -> None:
    seconds = 10
    ticks = os.sysconf("SC_CLK_TCK")

    def counters(pids: list[int]) -> tuple[dict[int, float], int]:
        cpu, switches = {}, 0
        for pid in pids:
            try:
                fields = Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
                cpu[pid] = (int(fields[11]) + int(fields[12])) / ticks
                for task in Path(f"/proc/{pid}/task").iterdir():
                    text = (task / "status").read_text()
                    switches += int(re.search(r"^voluntary_ctxt_switches:\s+(\d+)", text, re.MULTILINE)[1])
            except OSError:
                continue
        return cpu, switches

    server = session.server
    page = [server.url("/tab.html")]

    def play() -> None:
        session.desktop.input.click(Desktop.WIDTH / 2, Desktop.HEIGHT / 2)
        if not server.wait("playing", 10):
            raise RuntimeError("the page did not play its sound")

    def play_and_leave() -> None:
        play()
        session.desktop.input.press("ctrl+tab")

    for name, urls, act in (
        ("empty", [], None),
        ("page", page, None),
        ("palette_left_open", page, lambda: session.desktop.input.press("ctrl+k")),
        # NB: A tab that plays shows it in the sidebar. That must not have the window drawn at the display's full rate.
        ("playing_sound", [server.url("/sound.html")], play),
        ("playing_film", [server.url("/film.html")], play),
        # The media card in the sidebar asks the page how far it is, once a second.
        ("playing_in_background", [*page, server.url("/sound.html")], play_and_leave),
    ):
        browser = session.open(urls)
        try:
            time.sleep(6)
            if act:
                act()
                time.sleep(2)
            processes = browser.processes()
            begin = time.monotonic_ns()
            cpu, switches = counters(list(processes))
            gpu = gpu_state(list(processes))[1]
            time.sleep(seconds)
            cpu_after, switches_after = counters(list(processes))
            gpu_after = gpu_state(list(processes))[1]
            used = {pid: cpu_after.get(pid, before) - before for pid, before in cpu.items()}
            results.add(f"idle.{name}.cpu", "% of a core", 100 * sum(used.values()) / seconds)
            by_role: dict[str, float] = {}
            for pid, value in used.items():
                by_role[role(processes[pid])] = by_role.get(role(processes[pid]), 0) + value
            for program, value in sorted(by_role.items(), key=lambda item: -item[1]):
                if value > 0:
                    results.add(f"idle.{name}.cpu.{program}", "% of a core", 100 * value / seconds)
            results.add(f"idle.{name}.wakeups", "per second", (switches_after - switches) / seconds)
            results.add(f"idle.{name}.gpu", "% busy", 100 * (gpu_after - gpu) / (seconds * 1e9))
            results.add(f"idle.{name}.frames", "per second", len(browser.since(begin)) / seconds)
        finally:
            browser.kill()


def suite_engine(session: Session, results: Results) -> None:
    if not session.speedometer:
        sys.exit("the engine suite needs --speedometer DIR (github.com/WebKit/Speedometer, branch release/3.1)")
    url = session.server.url(f"/speedometer/index.html?startAutomatically=true&iterationCount={session.iterations}")
    home = install_ad_blocker(session) if Browser.ad_blocker else None
    browser = session.open([url], home)
    try:
        begin = time.monotonic()
        report = session.server.wait("speedometer", 900)
        if not report:
            results.add("engine.speedometer3", "score", [], "higher")
            return
        print(f"  took {time.monotonic() - begin:.0f} s")
        results.add("engine.speedometer3", "score", report["values"], "higher")
        for test, value in report["tests"].items():
            results.add(f"engine.speedometer3.{test}", "ms", value)
    finally:
        browser.kill()


SUITES = {
    "size": suite_size, "startup": suite_startup, "ui": suite_ui, "page": suite_page, "memory": suite_memory,
    "idle": suite_idle, "engine": suite_engine,
}  # fmt: skip


def read_first(pattern: str) -> str | None:
    for path in sorted(Path("/").glob(pattern.lstrip("/"))):
        try:
            return path.read_text().strip()
        except OSError:
            continue
    return None


def machine() -> dict:
    def output(*command: str) -> str | None:
        try:
            return subprocess.run(command, capture_output=True, text=True, cwd=SOURCE_ROOT).stdout.strip()
        except OSError:
            return None

    cpu = re.search(r"model name\s*:\s*(.+)", Path("/proc/cpuinfo").read_text())
    return {
        "date": datetime.datetime.now().astimezone().isoformat(timespec="seconds"),
        "commit": output("git", "rev-parse", "HEAD"),
        "uncommitted_changes": bool(output("git", "status", "--porcelain", "--untracked-files=no")),
        "cpu": cpu[1] if cpu else None,
        "kernel": platform.release(),
        "memory_mb": os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") // 1024**2,
        "power_profile": output("powerprofilesctl", "get"),
        "on_mains": read_first("/sys/class/power_supply/A*/online") == "1",
        "governor": read_first("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor"),
        "screen": f"virtual {Desktop.WIDTH}x{Desktop.HEIGHT} at 60 Hz (KWin)",
        "load_average": round(os.getloadavg()[0], 2),
    }


def leave_the_internet() -> None:
    """Starts this script again where only the loopback network exists: a new profile downloads helpers and lists as it
    starts, and how the internet is doing today must not show in the results."""
    if os.environ.get("ZENDIA_PERF_OFFLINE"):
        return
    script = 'ip link set lo up && exec setpriv --ambient-caps=-all --inh-caps=-all "$0" "$@"'
    os.execvpe(
        "unshare",
        ["unshare", "--map-current-user", "--net", "--keep-caps", "sh", "-c", script, sys.executable, *sys.argv],
        os.environ | {"ZENDIA_PERF_OFFLINE": "1"},
    )


def command_run(args: argparse.Namespace) -> None:
    signal.signal(signal.SIGTERM, lambda *_: sys.exit("stopped"))  # So that the browser and the desktop end too.
    if unknown := set(args.suites) - SUITES.keys():
        sys.exit(f"no such suite: {', '.join(sorted(unknown))}")
    leave_the_internet()
    prefix = args.prefix.resolve()
    data = json.loads(args.out.read_text()) if args.out.exists() else {"runs": {}, "metrics": {}}
    scratch = Path(tempfile.mkdtemp(prefix="zendia-perf-", dir=os.environ.get("TMPDIR")))
    server = Server(args.speedometer)
    if args.ad_blocker:
        if args.suites != ["engine"]:
            sys.exit("--ad-blocker is for the engine suite")
        server.pages["/ublock.xpi"] = args.ad_blocker.read_bytes()
        Browser.ad_blocker = server.url("/ublock.xpi")
    failed = []
    try:
        for name in args.suites or [suite for suite in SUITES if suite != "engine" or args.speedometer]:
            print(f"{name}:", flush=True)
            before, begin, results = machine(), time.monotonic(), Results()
            try:
                with Desktop() as desktop:
                    session = Session(desktop, server, prefix, scratch)
                    session.speedometer, session.iterations = args.speedometer, args.iterations
                    SUITES[name](session, results)
            except Exception as error:
                failed.append(name)
                print(f"  FAILED: {type(error).__name__}: {error}", flush=True)
                continue
            data["runs"][name] = before | {
                "seconds": round(time.monotonic() - begin),
                "load_average_after": round(os.getloadavg()[0], 2),
            }
            data["metrics"] = {
                key: value for key, value in data["metrics"].items() if not key.startswith(f"{name}.")
            } | results.metrics
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(json.dumps(data, indent=1) + "\n")
    finally:
        server.close()
        if args.keep:
            print("kept", scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    if failed:
        sys.exit(f"FAILED suites: {', '.join(failed)}")


def command_install(args: argparse.Namespace) -> None:
    # NB: Every path is given: the packager's defaults replace the person's own Zendia in ~/.local.
    prefix = args.folder.resolve()
    if prefix.exists() and not (prefix / "bin" / "zendia").is_file():
        sys.exit(f"{prefix} is there already and is not a Zendia; it would be replaced")
    with tempfile.TemporaryDirectory() as other:
        subprocess.run(
            [sys.executable, str(SOURCE_ROOT / "Zendia" / "Meta" / "zendia.py"), "package", "local", "--prefix",
             str(prefix), "--bin-dir", f"{other}/bin", "--xdg-data-home", f"{other}/data", "--xdg-config-home",
             f"{other}/config"],
            check=True, stdout=subprocess.DEVNULL,
        )  # fmt: skip
    print("installed", prefix)


def command_show(args: argparse.Namespace) -> None:
    for name, metric in json.loads(args.file.read_text())["metrics"].items():
        p95 = f"  p95 {metric['p95']}" if "p95" in metric else ""
        print(f"{name:46} {metric.get('median', '-'):>10} {metric['unit']}{p95}")


# How far the median of one build moves between runs, in the metric's own unit: less than this is noise. Measured on
# 2026-12-22 by comparing runs of the same build.
NOISE_BY_UNIT = {
    "ms": 4, "%": 6, "% of a core": 5, "% busy": 3, "per second": 6, "fps": 4, "MB": 10, "count": 1, "score": 0.4,
}  # fmt: skip


def noise(name: str, metric: dict) -> float:
    """The least change of `metric` that counts."""
    if name.startswith("size."):
        return 0.5  # Not a measurement: the same build is always the same size.
    if name.endswith("longest_stall"):
        return max(70, metric["median"])  # One moment decides it.
    if name.startswith(("startup.cold.", "startup.first_ever.")):
        share = 0.35  # What else the machine has read from the disk lately.
    elif name.startswith("engine.speedometer3."):
        share = 0.5  # One test of the twenty; the score is steadier.
    elif re.search(r"_p95$|slowest_frame$|_over_budget$|palette_type", name):
        share = 0.6  # The slowest few of a few hundred frames.
    else:
        share = 0.1
    return max(NOISE_BY_UNIT[metric["unit"]], share * metric["median"])


def command_compare(args: argparse.Namespace) -> None:
    before, after = json.loads(args.before.read_text()), json.loads(args.after.read_text())
    for suite in before["runs"].keys() & after["runs"].keys():
        for key in ("cpu", "power_profile", "on_mains", "screen"):
            if (a := before["runs"][suite].get(key)) != (b := after["runs"][suite].get(key)):
                print(f"WARNING: {suite}: {key} differs ({a} / {b}); the numbers do not compare")
    flagged = 0
    for name, old in before["metrics"].items():
        new = after["metrics"].get(name)
        if not new or not old["samples"] or not new["samples"]:
            continue
        a, b = old["median"], new["median"]
        change = 100 * (b - a) / a if a else 0.0
        # A change counts when it is more than noise and the middle halves of the two sets of samples do not overlap.
        apart = percentile(old["samples"], 75) < percentile(new["samples"], 25) or percentile(
            new["samples"], 75
        ) < percentile(old["samples"], 25)
        verdict = ""
        if abs(b - a) > noise(name, old) and apart:
            verdict = "BETTER" if (b < a) == (old["better"] == "lower") else "WORSE"
        flagged += bool(verdict)
        if verdict or args.all:
            print(f"{name:46} {a:>10} -> {b:>10} {old['unit']:12} {change:+7.1f}%  {verdict}")
    print(f"{flagged} metrics changed by more than noise")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    install = commands.add_parser("install")
    install.add_argument("folder", type=Path)
    install.set_defaults(command=command_install)
    run = commands.add_parser("run")
    run.add_argument("--prefix", type=Path, required=True)
    run.add_argument("--out", type=Path, required=True)
    run.add_argument("--speedometer", type=Path)
    run.add_argument("--ad-blocker", type=Path, metavar="XPI", help="run `engine` with this uBlock Origin installed")
    run.add_argument("--iterations", type=int, default=10)
    run.add_argument("--keep", action="store_true", help="keep the throwaway homes and the browser's output")
    run.add_argument("suites", nargs="*", metavar="suite", help=f"any of: {', '.join(SUITES)} (default: all)")
    run.set_defaults(command=command_run)
    show = commands.add_parser("show")
    show.add_argument("file", type=Path)
    show.set_defaults(command=command_show)
    compare = commands.add_parser("compare")
    compare.add_argument("before", type=Path)
    compare.add_argument("after", type=Path)
    compare.add_argument("--all", action="store_true", help="list what did not change too")
    compare.set_defaults(command=command_compare)
    args = parser.parse_args()
    args.command(args)


if __name__ == "__main__":
    main()
