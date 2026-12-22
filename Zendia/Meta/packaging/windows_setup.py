# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""The one file people download to install Zendia on Windows.

It is the launcher (`UI/SetupLauncher`) with an archive after its last section: the setup program (`UI/Setup`) with the
libraries it needs, and the `.msi`. `UI/SetupLauncher/src/lib.rs` reads it and describes how it is laid out. A signature
goes after the archive, so sign the finished file.

The setup program is in Zendia's own folder as well, for removing Zendia. It runs from a copy then, and
`zendia-setup.files` next to it lists the libraries to copy.
"""

from __future__ import annotations

import hashlib
import json
import os
import struct
import zlib
from pathlib import Path

MAGIC = b"ZENDIASETUP\x01"
SETUP_PROGRAM = "zendia-setup.exe"
LAUNCHER_PROGRAM = "zendia-setup-launcher.exe"
LIBRARY_LIST = "zendia-setup.files"

# Loaded by name while the program runs, so no import table names them: ANGLE, which draws see-through windows.
_LOADED_LIBRARIES = ("libEGL.dll", "libGLESv2.dll")
# Microsoft's C++ runtime. Windows does not come with it, and it may be next to a program ("app-local").
_VC_RUNTIME_PREFIXES = ("msvcp140", "vcruntime140", "concrt140", "vccorlib140")


class _Program:
    """A PE32+ program or library: where its sections are, and which libraries it imports."""

    def __init__(self, data: bytes) -> None:
        self.data = data
        if len(data) < 0x40 or data[:2] != b"MZ":
            raise ValueError("not a Windows program")
        header = struct.unpack_from("<I", data, 0x3C)[0]
        if data[header : header + 4] != b"PE\0\0":
            raise ValueError("not a Windows program")
        count = struct.unpack_from("<H", data, header + 6)[0]
        optional_size = struct.unpack_from("<H", data, header + 20)[0]
        self.optional = header + 24
        table = self.optional + optional_size
        # (address, size in memory, size in the file, where in the file)
        self.sections = []
        for index in range(count):
            size, address, stored, at = struct.unpack_from("<IIII", data, table + index * 40 + 8)
            self.sections.append((address, size, stored, at))
        self.end = max(
            [table + count * 40, *(at + stored for _, _, stored, at in self.sections if stored)],
        )

    def _offset(self, address: int) -> int:
        for start, size, stored, at in self.sections:
            if start <= address < start + max(size, stored):
                return at + address - start
        raise ValueError(f"no section has address {address:#x}")

    def _text(self, address: int) -> str:
        at = self._offset(address)
        return self.data[at : self.data.index(b"\0", at)].decode("ascii")

    def imports(self) -> list[str]:
        """The libraries it can't start without, and those it loads when it first calls them."""
        if struct.unpack_from("<H", self.data, self.optional)[0] != 0x20B:
            raise ValueError("not a 64-bit program")
        directories = struct.unpack_from("<I", self.data, self.optional + 108)[0]
        names = []
        # (which directory, how long an entry is, where in it the name is)
        for directory, length, name_at in ((1, 20, 12), (13, 32, 4)):
            if directory >= directories:
                continue
            address = struct.unpack_from("<I", self.data, self.optional + 112 + directory * 8)[0]
            if not address:
                continue
            at = self._offset(address)
            while name := struct.unpack_from("<I", self.data, at + name_at)[0]:
                names.append(self._text(name))
                at += length
        return names


def imports_of(path: Path) -> list[str]:
    """The libraries `path` imports, or none if it is not a 64-bit Windows program."""
    try:
        return _Program(path.read_bytes()).imports()
    except (OSError, ValueError, struct.error):
        return []


def _files_of(folder: Path) -> dict[str, Path]:
    return {item.name.lower(): item for item in folder.iterdir() if item.is_file()}


def libraries_for(program: Path, folder: Path) -> list[Path]:
    """The libraries in `folder` that `program` needs to run. What isn't there is Windows' own."""
    there = _files_of(folder)
    found: dict[str, Path] = {}
    waiting = [*imports_of(program), *_LOADED_LIBRARIES]
    while waiting:
        name = waiting.pop().lower()
        if name in there and name not in found:
            found[name] = there[name]
            waiting += imports_of(there[name])
    return sorted(found.values(), key=lambda path: path.name.lower())


def _vc_runtime_folders(arch: str) -> list[Path]:
    machine = "arm64" if arch == "aarch64" else "x64"
    folders = []
    if given := os.environ.get("ZENDIA_VC_REDIST_DIR"):
        folders.append(Path(given))
    if tools := os.environ.get("VCToolsRedistDir"):
        folders += sorted(Path(tools).glob(f"{machine}/Microsoft.VC*.CRT"), reverse=True)
    if visual_studio := os.environ.get("VCINSTALLDIR"):
        folders += sorted(Path(visual_studio).glob(f"Redist/MSVC/*/{machine}/Microsoft.VC*.CRT"), reverse=True)
    return [folder for folder in folders if folder.is_dir()]


def add_vc_runtime(bin_dir: Path, arch: str) -> list[str]:
    """Copies what the programs in `bin_dir` need of Microsoft's C++ runtime next to them. Returns what is missing."""

    def needed() -> set[str]:
        there = _files_of(bin_dir)
        imported = {
            name.lower() for item in there.values() if item.suffix.lower() in (".exe", ".dll") for name in imports_of(item)
        }
        return {name for name in imported if name.startswith(_VC_RUNTIME_PREFIXES) and name not in there}

    folders = [_files_of(folder) for folder in _vc_runtime_folders(arch)]
    while missing := needed():
        # One part of the runtime imports another.
        found = [(name, folder[name]) for name in sorted(missing) for folder in folders[:1] if name in folder]
        if not found:
            return sorted(missing)
        for name, source in found:
            (bin_dir / name).write_bytes(source.read_bytes())
    return []


def write_setup(
    output: Path,
    *,
    launcher: Path,
    program: Path,
    libraries: list[Path],
    package: Path,
    version: str,
    installed_bytes: int,
) -> Path:
    """Puts the launcher, the setup program with its libraries, and the package into one file."""
    entries = []
    stored_files: list[bytes | Path] = []
    offset = 0
    for path, part in [(program, "setup"), *((library, "setup") for library in libraries)]:
        data = path.read_bytes()
        deflate = zlib.compressobj(9, zlib.DEFLATED, -zlib.MAX_WBITS)
        stored = deflate.compress(data) + deflate.flush()
        entries.append(
            {
                "name": path.name,
                "part": part,
                "offset": offset,
                "stored": len(stored),
                "size": len(data),
                "sha256": hashlib.sha256(data).hexdigest(),
                "deflated": True,
            }
        )
        stored_files.append(stored)
        offset += len(stored)

    size = package.stat().st_size
    with open(package, "rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    entries.append(
        {"name": package.name, "part": "package", "offset": offset, "stored": size, "size": size, "sha256": digest}
    )
    stored_files.append(package)

    table = json.dumps({"version": version, "installed_bytes": installed_bytes, "files": entries}).encode()
    start = launcher.read_bytes()
    with open(output, "wb") as file:
        file.write(start[: _Program(start).end])
        file.write(MAGIC + struct.pack("<I", len(table)) + table)
        for stored in stored_files:
            if isinstance(stored, bytes):
                file.write(stored)
                continue
            with open(stored, "rb") as source:
                while chunk := source.read(1 << 20):
                    file.write(chunk)
    return output
