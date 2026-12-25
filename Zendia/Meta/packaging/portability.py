# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Stops a package that would not start on every computer we support, or that names the folders it was built in.

Zendia 0.1.0 worked on the computer that built it and on few others: its programs asked for a newer Linux, and its
engine held instructions that only the newest processors have. Neither shows on the computer that builds, so this looks
in the programs themselves.

The oldest systems we support are Ubuntu 22.04 and Windows 10, on processors with x86-64-v2 (SSE4.2, no AVX).
"""

from __future__ import annotations

import os
import re
import shutil
import struct
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Iterable

OLDEST_LINUX = "Ubuntu 22.04"
# The newest version of each that Ubuntu 22.04 has: glibc 2.35, and the C++ libraries of GCC 12.
_NEWEST_VERSIONS: dict[str, tuple[int, ...]] = {
    "GLIBC": (2, 35),
    "GLIBCXX": (3, 4, 30),
    "CXXABI": (1, 3, 13),
    "GCC": (12, 0, 0),
}
# The `SYSTEM_LIB_PREFIXES` in `linux.py` are left to the system too.
_DESKTOP_LIBS: tuple[str, ...] = ("libudev.so.1", "libpipewire-0.3.so.0")
_WEAK = 0x2

_OLDEST_WINDOWS = (10, 0)

# How much of a program may be instructions that x86-64-v2 doesn't have. Libraries that ask the processor first bring a
# few along: the portable programs of 0.1.1 have up to 0.8%. In those built for one processor it is 1.1% to 15%.
_NEW_INSTRUCTIONS_LIMIT = 0.01
# These have several versions of their fastest code and pick one while they run, so the share says nothing about them.
# The programs built together with them, by the same settings, are checked.
_PICKS_WHILE_RUNNING: tuple[str, ...] = (
    "avcodec-",
    "avutil-",
    "crypto",
    "dav1d",
    "jpeg",
    "lagom-gfx",
    "lagom-imagedecoders",
    "simdjson",
    "simdutf",
    "sk",
    "swresample-",
    "turbojpeg",
    "vpx",
    "webp",
    "yuv",
    "zendia-sync-server",
    "zendia-torrent-server",
)
# Counts the instructions, and those of AVX (`v…`), BMI, LZCNT and MOVBE. `tzcnt` is not one of them: older processors
# run it as `bsf`, and compilers use it knowing that.
_COUNT_INSTRUCTIONS = r"""
NF > 1 && !/>:$/ {
    all++
    if ($2 ~ /^v[a-z]/ && $2 !~ /^ver[rw]/)
        new++
    else if ($2 ~ /^(andn|bextr|blsi|blsr|blsmsk|bzhi|mulx|pdep|pext|rorx|sarx|shlx|shrx|lzcnt|movbe)$/)
        new++
}
END { print all + 0, new + 0 }
"""


class NotPortable(RuntimeError):
    """The package would not start on every computer we support."""


def _tool(name: str) -> str:
    if not (path := shutil.which(name)):
        raise RuntimeError(f"`{name}` is needed to check that the package starts on other computers")
    return path


def linux_needs(path: Path) -> tuple[list[str], list[str]]:
    """The libraries an ELF file can't start without, and the versions of their contents it asks for."""
    text = subprocess.run(
        [_tool("objdump"), "-p", str(path)],
        env={**os.environ, "LC_ALL": "C"},
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    ).stdout
    libraries = re.findall(r"^\s+NEEDED\s+(\S+)$", text, re.MULTILINE)
    references = text.partition("Version References:")[2]
    versions = [
        name
        for flags, name in re.findall(r"^\s+0x[0-9a-f]+ 0x([0-9a-f]+) \d+ (\S+)$", references, re.MULTILINE)
        # Without a weak one a program starts all the same.
        if not int(flags, 16) & _WEAK
    ]
    return libraries, versions


def is_too_new(version: str) -> bool:
    """Whether Ubuntu 22.04 lacks `version`, such as `GLIBC_2.36`."""
    family, _, number = version.partition("_")
    if family not in _NEWEST_VERSIONS:
        return False
    if not re.fullmatch(r"\d+(\.\d+)*", number):
        # `GLIBC_ABI_DT_RELR` and the like, which came after 2.35.
        return True
    return tuple(int(part) for part in number.split(".")) > _NEWEST_VERSIONS[family]


def _new_instructions(path: Path) -> float:
    """How much of a program is instructions that x86-64-v2 doesn't have, from 0 to 1."""
    environment = {**os.environ, "LC_ALL": "C"}
    objdump = subprocess.Popen(
        [_tool("objdump"), "-d", "--no-show-raw-insn", str(path)], env=environment, stdout=subprocess.PIPE
    )
    counts = subprocess.run(
        [_tool("awk"), _COUNT_INSTRUCTIONS], env=environment, stdin=objdump.stdout, stdout=subprocess.PIPE, text=True
    )
    objdump.stdout.close()
    if objdump.wait() or counts.returncode:
        raise RuntimeError(f"Could not read the instructions of {path}")
    every, new = (int(count) for count in counts.stdout.split())
    return new / every if every else 0.0


def _picks_while_running(name: str) -> bool:
    return name.lower().removeprefix("lib").startswith(_PICKS_WHILE_RUNNING)


def _new_processor_problem(files: Iterable[Path]) -> str | None:
    checked = [path for path in files if not _picks_while_running(path.name)]
    # Half the processors, as this reads every program from start to end.
    with ThreadPoolExecutor(max(1, min(8, (os.cpu_count() or 2) // 2))) as pool:
        shares = list(pool.map(_new_instructions, checked))
    found = [(share, path.name) for share, path in zip(shares, checked) if share > _NEW_INSTRUCTIONS_LIMIT]
    if not found:
        return None
    return (
        f"{_names(f'{name} ({share:.1%})' for share, name in sorted(found, reverse=True))} use instructions that older "
        "processors don't have. Build the engine with LADYBIRD_BASELINE_CPU_TARGET=ON, and Zendia without "
        "`target-cpu=native`. If a library asks the processor before it uses them, add it to `_PICKS_WHILE_RUNNING`."
    )


def _names(names: Iterable[str]) -> str:
    names = list(names)
    return ", ".join(names[:6]) + (f" and {len(names) - 6} more" if len(names) > 6 else "")


def _stop_if(problems: list[str | None]) -> None:
    if found := [problem for problem in problems if problem]:
        listed = "".join(f"\n- {problem}" for problem in found)
        raise NotPortable(f"This package would not start on every computer we support:{listed}")


def _is_elf(path: Path) -> bool:
    if path.is_symlink() or not path.is_file():
        return False
    with path.open("rb") as file:
        return file.read(4) == b"\x7fELF"


def check_linux_package(root: Path, *, arch: str, system_libs: tuple[str, ...]) -> None:
    """Raises `NotPortable` if a program in `root` needs what the oldest Linux we support doesn't have."""
    folders = [root / name for name in ("bin", "libexec", "lib")]
    entries = [entry for folder in folders if folder.is_dir() for entry in sorted(folder.iterdir())]
    packaged = {entry.name for entry in entries}
    files = [entry for entry in entries if _is_elf(entry)]
    too_new: list[str] = []
    missing: dict[str, str] = {}
    for path in files:
        libraries, versions = linux_needs(path)
        if newer := sorted({version for version in versions if is_too_new(version)}):
            too_new.append(f"{path.name} ({', '.join(newer)})")
        for library in libraries:
            if library not in packaged and not library.startswith((*system_libs, *_DESKTOP_LIBS)):
                missing.setdefault(library, path.name)
    _stop_if(
        [
            f"{_names(too_new)} need a newer Linux than {OLDEST_LINUX}. Build Zendia, the engine and its libraries on "
            f"{OLDEST_LINUX}, in a container for example."
            if too_new
            else None,
            f"{_names(f'{library} (for {name})' for library, name in sorted(missing.items()))} is not in the package, "
            "and not every Linux has it."
            if missing
            else None,
            _new_processor_problem(files) if arch == "x86_64" else None,
        ]
    )


def _oldest_windows_for(path: Path) -> tuple[int, int] | None:
    """The oldest Windows that a program says it runs on, or `None` if it isn't a Windows program."""
    with path.open("rb") as file:
        start = file.read(0x40)
        if len(start) < 0x40 or start[:2] != b"MZ":
            return None
        file.seek(struct.unpack_from("<I", start, 0x3C)[0])
        header = file.read(24 + 52)
    if len(header) < 24 + 52 or header[:4] != b"PE\0\0":
        return None
    return struct.unpack_from("<HH", header, 24 + 48)


def check_windows_package(bin_dir: Path, *, arch: str) -> None:
    """Raises `NotPortable` if a program in `bin_dir` needs a newer Windows or processor than we support."""
    programs = [path for path in sorted(bin_dir.iterdir()) if path.suffix.lower() in (".exe", ".dll")]
    systems = {path: system for path in programs if (system := _oldest_windows_for(path)) is not None}
    too_new = [f"{path.name} ({system[0]}.{system[1]})" for path, system in systems.items() if system > _OLDEST_WINDOWS]
    _stop_if(
        [
            f"{_names(too_new)} need a newer Windows than 10." if too_new else None,
            _new_processor_problem(systems) if arch == "x86_64" else None,
        ]
    )


def _folder_patterns(folder: Path) -> list[bytes]:
    """Matches `folder` as programs hold it: in bytes or UTF-16, with either separator."""
    parts = folder.parts[1:]
    narrow = rb"".join(rb"[/\\]+" + re.escape(part.encode()) for part in parts)
    wide = rb"".join(rb"(?:[/\\]\x00)+" + re.escape(part.encode("utf-16-le")) for part in parts)
    return [narrow, wide]


_BLANK_NON_SEP = re.compile(rb"[^/\\\x00]")


def remove_build_paths(files: Iterable[Path], folders: Iterable[Path]) -> None:
    """Blanks out `folders`, which name this computer and its user, wherever a file holds them.

    Compilers put the path of a source file into the programs they build, for panic and crash messages: ours, the
    engine's and every library's. Those paths mean nothing on another computer, so the names become underscores, and
    each file keeps its size. Raises `NotPortable` if one can still be found.
    """
    # NB: The longest first, as the source folder is usually inside the home folder.
    folders = sorted(folders, key=lambda folder: len(folder.parts), reverse=True)
    # NB: A folder as short as `/root` would also match web addresses and the like, and it names nobody.
    raw_patterns = [raw for folder in folders if len(folder.parts) > 2 for raw in _folder_patterns(folder)]
    if not raw_patterns:
        return
    combined = re.compile(b"|".join(raw_patterns))
    left: list[str] = []
    for path in files:
        before = path.read_bytes()
        if combined.search(before) is None:
            continue
        after = combined.sub(lambda found: _BLANK_NON_SEP.sub(b"_", found[0]), before)
        if after != before:
            path.write_bytes(after)
        if combined.search(after) is not None:
            left.append(path.name)
    if left:
        raise NotPortable(f"{_names(left)} still name folders of the computer that built them.")
