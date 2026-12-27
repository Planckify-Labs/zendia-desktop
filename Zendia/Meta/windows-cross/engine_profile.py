#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Makes the engine's Linux profile (../record_engine_profile.py) one that its Windows build can use.

    engine_profile.py LINUX.profdata BUILD_FOLDER WINDOWS.profdata

A profile finds a function by its name, and checks that the function still has the same shape. Rust functions have the
same shape for Windows, but their names hold a number for each crate, and those numbers differ between the two. BUILD_FOLDER
is an engine built for Windows, with or without a profile, that the numbers are read from. C++ names differ altogether and
are left out: C++ is compiled as without a profile.

LLVM_PROFDATA is the command that writes the result. It has to be of the LLVM that rustc is built on (`rustc -vV`), or
rustc can't read it; the container of the Linux release has that one."""

import collections
import itertools
import os
import re
import shlex
import subprocess
import sys
from pathlib import Path

DIGITS = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
MODULE = re.compile(r"^(?P<crate>\w+)\.(?P<hash>[0-9a-f]{16})-cgu\.(?P<unit>\d+)$")
OBJECT = re.compile(r"(?P<crate>\w+)\.(?P<hash>[0-9a-f]{16})-cgu\.(?P<unit>\d+)\.rcgu\.o")
# A function gets a copy for each crate of the same name in its own; more than this is not worth the room.
MOST_COPIES = 8


def number(text: str) -> int:
    """The base 62 numbers of Rust names: "_" is 0, "0_" is 1."""
    value = 0
    for digit in text:
        value = value * 62 + DIGITS.index(digit)
    return value + 1 if text else 0


def digits(value: int) -> str:
    if value == 0:
        return ""
    value -= 1
    text = ""
    while True:
        text = DIGITS[value % 62] + text
        value //= 62
        if value == 0:
            return text


class NotUnderstood(Exception):
    pass


class Name:
    """A Rust name (the "v0" format, rustc's book describes it), taken apart to where its crates and references are."""

    def __init__(self, symbol: str):
        if not symbol.startswith("_R"):
            raise NotUnderstood(symbol)
        # What LLVM adds, such as ".llvm.123", follows a dot.
        self.symbol, dot, suffix = symbol[2:].partition(".")
        self.suffix = dot + suffix
        self.at = 0
        self.crates: list[tuple[int, int, str]] = []  # begin and end of the number, and the crate's name
        self.references: list[tuple[int, int, int]] = []  # begin, end, target
        self.path()
        if self.at < len(self.symbol):
            self.path()
        if self.at != len(self.symbol):
            raise NotUnderstood(symbol)

    def peek(self) -> str:
        return self.symbol[self.at : self.at + 1]

    def take(self) -> str:
        character = self.peek()
        if not character:
            raise NotUnderstood(self.symbol)
        self.at += 1
        return character

    def base62(self) -> int:
        end = self.symbol.find("_", self.at)
        if end < 0:
            raise NotUnderstood(self.symbol)
        text = self.symbol[self.at : end]
        self.at = end + 1
        return number(text)

    def disambiguator(self) -> None:
        if self.peek() == "s":
            self.at += 1
            self.base62()

    def identifier(self) -> str:
        if self.peek() == "u":
            self.at += 1
        length = re.compile(r"0|[1-9][0-9]*").match(self.symbol, self.at)
        if not length:
            raise NotUnderstood(self.symbol)
        self.at = length.end()
        if self.peek() == "_":
            self.at += 1
        text = self.symbol[self.at : self.at + int(length[0])]
        self.at += int(length[0])
        return text

    def reference(self) -> None:
        begin = self.at - 1
        target = self.base62()
        self.references.append((begin, self.at, target))

    def path(self) -> None:
        kind = self.take()
        if kind == "C":
            begin = self.at
            self.disambiguator()
            end = self.at
            self.crates.append((begin, end, self.identifier()))
        elif kind == "M":
            self.disambiguator()
            self.path()
            self.type()
        elif kind == "X":
            self.disambiguator()
            self.path()
            self.type()
            self.path()
        elif kind == "Y":
            self.type()
            self.path()
        elif kind == "N":
            self.take()
            self.path()
            self.disambiguator()
            self.identifier()
        elif kind == "I":
            self.path()
            while self.peek() != "E":
                self.argument()
            self.take()
        elif kind == "B":
            self.reference()
        else:
            raise NotUnderstood(self.symbol)

    def argument(self) -> None:
        if self.peek() == "L":
            self.take()
            self.base62()
        elif self.peek() == "K":
            self.take()
            self.constant()
        else:
            self.type()

    def binder(self) -> None:
        if self.peek() == "G":
            self.take()
            self.base62()

    def type(self) -> None:
        kind = self.peek()
        if kind and kind in "CMXYNI":
            self.path()
            return
        self.take()
        if kind in "abcdefhijlmnopstuvxyz":
            return
        if kind == "A":
            self.type()
            self.constant()
        elif kind in "SPO":
            self.type()
        elif kind in "RQ":
            if self.peek() == "L":
                self.take()
                self.base62()
            self.type()
        elif kind == "T":
            while self.peek() != "E":
                self.type()
            self.take()
        elif kind == "F":
            self.binder()
            if self.peek() == "U":
                self.take()
            if self.peek() == "K":
                self.take()
                if self.peek() == "C":
                    self.take()
                else:
                    self.identifier()
            while self.peek() != "E":
                self.type()
            self.take()
            self.type()
        elif kind == "D":
            self.binder()
            while self.peek() != "E":
                self.path()
                while self.peek() == "p":
                    self.take()
                    self.identifier()
                    self.type_or_constant()
            self.take()
            if self.take() != "L":
                raise NotUnderstood(self.symbol)
            self.base62()
        elif kind == "B":
            self.reference()
        else:
            raise NotUnderstood(self.symbol)

    def type_or_constant(self) -> None:
        if self.peek() == "K":
            self.take()
            self.constant()
        else:
            self.type()

    def constant(self) -> None:
        kind = self.take()
        if kind == "B":
            self.reference()
        elif kind == "p":
            return
        elif kind in "ahstmyxnlijobce":
            if self.peek() == "n":
                self.take()
            end = self.symbol.find("_", self.at)
            if end < 0:
                raise NotUnderstood(self.symbol)
            self.at = end + 1
        elif kind in "RQ":
            self.constant()
        elif kind in "AT":
            while self.peek() != "E":
                self.constant()
            self.take()
        elif kind == "V":
            self.path()
            shape = self.take()
            if shape == "T":
                while self.peek() != "E":
                    self.constant()
                self.take()
            elif shape == "S":
                while self.peek() != "E":
                    self.disambiguator()
                    self.identifier()
                    self.constant()
                self.take()
            elif shape != "U":
                raise NotUnderstood(self.symbol)
        else:
            raise NotUnderstood(self.symbol)

    def with_crates(self, numbers: tuple[str, ...]) -> str:
        """The name with these numbers for its crates, and references to where things are then."""
        parts = [(begin, end, new) for (begin, end, _), new in zip(self.crates, numbers)]
        parts += [(begin, end, target) for begin, end, target in self.references]
        text, last, moved = "", 0, []  # `moved`: from which old position on, by how much
        for begin, end, new in sorted(parts, key=lambda part: part[0]):
            text += self.symbol[last:begin]
            if isinstance(new, int):
                target = new + next((by for at, by in reversed(moved) if at <= new), 0)
                text += f"B{digits(target)}_"
            else:
                text += new
            last = end
            moved.append((end, len(text) - end))
        return "_R" + text + self.symbol[last:] + self.suffix


def crates_of(symbols: set[str]) -> dict[str, collections.Counter]:
    """The numbers each crate name comes with, and how often."""
    crates: dict[str, collections.Counter] = collections.defaultdict(collections.Counter)
    for symbol in symbols:
        try:
            name = Name(symbol)
        except NotUnderstood:
            continue
        for begin, end, crate in name.crates:
            crates[crate][name.symbol[begin:end]] += 1
    return crates


def built_for_windows(folder: Path) -> tuple[set[str], dict[str, set[str]], dict[str, set[str]]]:
    """The Rust symbols in the static libraries of an engine, each local one's modules, and each crate's modules."""
    symbols: set[str] = set()
    local: dict[str, set[str]] = collections.defaultdict(set)
    modules: dict[str, set[str]] = collections.defaultdict(set)
    libraries = sorted((folder / "cargo").glob("*/x86_64-pc-windows-msvc/release/*.lib"))
    if not libraries:
        sys.exit(f"{folder} holds no engine built for Windows")
    for library in libraries:
        listing = subprocess.Popen(
            ["llvm-nm", "--defined-only", "--print-file-name", "--no-sort", library],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )  # fmt: skip
        assert listing.stdout
        for line in listing.stdout:
            if " _R" not in line:
                continue
            file, _, rest = line.rpartition(": ")
            *_, kind, symbol = rest.split()
            symbols.add(symbol)
            if part := OBJECT.search(file):
                module = f"{part['crate']}.{part['hash']}-cgu.{part['unit']}"
                modules[part["crate"]].add(module)
                if kind == "t":
                    local[symbol].add(module)
        listing.wait()
    return symbols, local, modules


def main() -> None:
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    linux, folder, windows = map(Path, sys.argv[1:])
    symbols, local, modules = built_for_windows(folder)
    crates = crates_of(symbols)
    print(f"{len(symbols)} Rust functions of {len(crates)} crates in {folder}")

    text = windows.with_suffix(".proftext")
    dump = subprocess.Popen(
        ["llvm-profdata", "merge", "--text", linux, "-o", "/dev/stdout"], stdout=subprocess.PIPE, text=True
    )
    assert dump.stdout
    seen: collections.Counter = collections.Counter()
    known: dict[str, list[str]] = {}

    def renamed(symbol: str) -> list[str]:
        """What `symbol` can be called in the Windows build."""
        if symbol not in known:
            try:
                name = Name(symbol)
            except NotUnderstood:
                seen["not understood"] += 1
                known[symbol] = []
                return []
            in_order = list(dict.fromkeys(crate for _, _, crate in name.crates))
            choices = [list(crates.get(crate, ())) for crate in in_order]
            every = itertools.islice(itertools.product(*choices), 64)
            names = [name.with_crates(tuple(dict(zip(in_order, pick))[c] for _, _, c in name.crates)) for pick in every]
            there = [new for new in names if new in symbols]
            known[symbol] = there or names[:MOST_COPIES]
        return known[symbol]

    def names_of(line: str) -> list[str]:
        module, separator, symbol = line.rpartition(";")
        if not symbol.startswith("_R"):
            return []
        if not separator:
            return renamed(symbol)
        part = MODULE.match(module)
        if not part:
            return []
        # Which part of its crate a local function ends up in differs too. One that is gone from the finished library
        # was inlined, so it may have been in any.
        return [
            f"{module};{new}"
            for new in renamed(symbol)
            for module in sorted(local.get(new) or modules.get(part["crate"], ()))
        ]

    with text.open("w") as output:
        record: list[str] = []

        def finish() -> None:
            while record and record[0].startswith((":", "#")):
                output.write(record.pop(0) + "\n")
            if not record:
                return
            seen["all"] += 1
            names = names_of(record[0])
            if names:
                seen["renamed"] += 1
            body = "\n".join(translated_targets(record[1:]))
            for name in names:
                output.write(f"{name}\n{body}\n\n")
                seen["written"] += 1

        def translated_targets(lines: list[str]) -> list[str]:
            """Which functions a pointer led to are names as well. One that has no name here led somewhere unknown."""
            result = []
            for line in lines:
                target, separator, count = line.rpartition(":")
                if separator and count.isdecimal() and not target.isdecimal():
                    names = names_of(target)
                    line = f"{names[0] if names else '** External Symbol **'}:{count}"
                result.append(line)
            return result

        for line in dump.stdout:
            line = line.rstrip("\n")
            if line.startswith("# ") and record:
                continue
            if line:
                record.append(line)
            else:
                finish()
                record = []
        finish()
    if dump.wait():
        sys.exit("llvm-profdata could not read the profile")
    writer = shlex.split(os.environ.get("LLVM_PROFDATA", "llvm-profdata"))
    subprocess.run([*writer, "merge", text, "-o", windows], check=True)
    text.unlink()
    print(f"{seen['renamed']} of {seen['all']} functions renamed, {seen['written']} names, "
          f"{seen['not understood']} names not understood")  # fmt: skip


if __name__ == "__main__":
    main()
