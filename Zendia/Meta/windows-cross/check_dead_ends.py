#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause
"""Looks in x86-64 Windows programs for calls after which the code ends, to functions that can return.

    check_dead_ends.py FILE...

The compiler ends the code after a call that it takes never to return, like one to a panic. When it is wrong, the program
runs into the padding between two functions and ends. Link-time optimization did that to every page of the engine once,
and no test here ran that engine.
"""

import bisect
import collections
import re
import struct
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

INSTRUCTION = re.compile(rb"^\s*([0-9a-f]+):\s+(\S+)(?:\s+(.*))?$")
ADDRESS = re.compile(rb"0x([0-9a-f]+)")
# What the compiler has every function with an array on its stack call last: `__security_check_cookie`, by its first
# instructions (cmp rcx, [rip + ...]; jne; rol rcx, 16; test cx, 0xffff).
COOKIE_CHECK = re.compile(rb"\x48\x3b\x0d....\x75.\x48\xc1\xc1\x10\x66\xf7\xc1\xff\xff", re.DOTALL)
# `__report_...` ends the program with `int 0x29`, and has a `ret` after it all the same.
FAST_FAIL = re.compile(rb".{0,4}\xcd\x29\xc3", re.DOTALL)
# An empty function. Rust calls one before it allocates, also on the way to code that it knows can't be reached.
EMPTY = re.compile(rb"\xc3")


class Program:
    def __init__(self, path: Path):
        self.data = path.read_bytes()
        pe = struct.unpack_from("<I", self.data, 0x3C)[0]
        count = struct.unpack_from("<H", self.data, pe + 6)[0]
        table = pe + 24 + struct.unpack_from("<H", self.data, pe + 20)[0]
        self.base = struct.unpack_from("<Q", self.data, pe + 24 + 24)[0]
        self.sections = {}
        for index in range(count):
            at = table + 40 * index
            name = self.data[at : at + 8].rstrip(b"\0").decode()
            self.sections[name] = struct.unpack_from("<IIII", self.data, at + 8)
        # Each function's first and last address, which Windows needs to unwind it. Functions that call nothing and
        # keep nothing on the stack have no entry.
        size, _, _, start = self.sections[".pdata"]
        entries = (struct.unpack_from("<III", self.data, start + 12 * index) for index in range(size // 12))
        self.functions = sorted((begin, end) for begin, end, _ in entries if begin)

    def bytes_at(self, address: int, size: int) -> bytes:
        for virtual_size, virtual, _, raw in self.sections.values():
            if virtual <= address < virtual + virtual_size:
                return self.data[raw + address - virtual :][:size]
        return b""


def dead_ends(path: Path) -> list[tuple[int, int]]:
    """The calls (where, and to what) after which the code ends though the function can return."""
    program = Program(path)
    ends = {end for _, end in program.functions}
    starts = [begin for begin, _ in program.functions]
    last_calls = collections.defaultdict(list)
    returns = []
    call = None
    listing = subprocess.Popen(["llvm-objdump", "-d", "--no-show-raw-insn", path], stdout=subprocess.PIPE)
    for line in listing.stdout:
        if call is None and b"call" not in line and b"ret" not in line:
            continue
        found = INSTRUCTION.match(line)
        if not found:
            continue
        address = int(found[1], 16) - program.base
        if call is not None:
            # A `ud2` is no padding: the program is meant to end there.
            if found[2] != b"ud2" and (address in ends or found[2] == b"int3"):
                last_calls[call[1]].append(call[0])
            call = None
        if found[2].startswith(b"ret"):
            returns.append(address)
        elif found[2].startswith(b"call") and (target := ADDRESS.match(found[3] or b"")):
            call = (address, int(target[1], 16) - program.base)
    if listing.wait() or not returns:
        sys.exit(f"{path}: llvm-objdump read no code in it")
    known = dict(program.functions)
    bad = []
    for target, calls in last_calls.items():
        after = bisect.bisect_right(starts, target)
        end = known.get(target) or (starts[after] if after < len(starts) else target + 4096)
        first_return = bisect.bisect_left(returns, target)
        if first_return == len(returns) or returns[first_return] >= end:
            continue
        code = program.bytes_at(target, 32)
        if COOKIE_CHECK.match(code) or FAST_FAIL.match(code) or EMPTY.match(code):
            continue
        bad += [(call, target) for call in calls]
    return sorted(bad)


def main() -> None:
    paths = [Path(name) for name in sys.argv[1:]]
    if not paths:
        sys.exit(__doc__)
    failed = False
    with ThreadPoolExecutor(4) as pool:
        for path, bad in zip(paths, pool.map(dead_ends, paths)):
            for call, target in bad:
                print(f"{path}: the code ends after the call at {call:#x}, but the function at {target:#x} can return")
            failed |= bool(bad)
    if failed:
        sys.exit("Look at each: if what it calls returns there, the program ends. (A function that panics for the value "
                 "it is given there is fine.)")
    print(f"{len(paths)} programs have no code that ends where it shouldn't")


if __name__ == "__main__":
    main()
