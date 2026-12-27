#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Stands in for `llvm-nm` when CMake asks what a C++ library for Windows should export and its objects are to be
optimized at link time.

CMake reads ordinary objects itself, and exports every function and every variable that isn't constant. Of the others it
asks llvm-nm, without what several objects may define, and so misses the functions of templates. llvm-nm calls all of
those "W", but their names tell what they are."""

import re
import subprocess
import sys

CONSTANT_ARRAY = re.compile(r"@@[0-4]QA.*\$\$CB")
LEFT_OUT = ("_CT", "_TI", "_Fenv1", "??_G", "??_E", "??_S", "??_C@", "?__global_delete@@", "__real@", "__xmm@", "__ymm@")


def kind(symbol: str, found: str) -> str | None:
    """"T" for what is exported like a function, "D" for variables, None for what isn't exported."""
    if "." in symbol or symbol.startswith(LEFT_OUT):
        return None
    if symbol.startswith("??_7"):
        return "T"  # The table of virtual functions, which CMake takes for one.
    if symbol.startswith("??_R"):
        return "D" if symbol.startswith("??_R0") else None  # Only what describes a type itself can change.
    if symbol.startswith("?"):
        if symbol.endswith("Z"):
            return "T"
        return None if symbol.endswith("B") or CONSTANT_ARRAY.search(symbol) else "D"
    if symbol == "_Avx2WmemEnabledWeakValue":
        return "D"  # The C library's.
    return "T" if found in "TW" else "D"


def main() -> None:
    arguments = [argument for argument in sys.argv[1:] if argument != "--no-weak"]
    listing = subprocess.run(["/usr/bin/llvm-nm", *arguments], stdout=subprocess.PIPE, text=True)
    if "--format=posix" not in arguments or "--no-weak" not in sys.argv:
        sys.stdout.write(listing.stdout)
        sys.exit(listing.returncode)
    for line in listing.stdout.splitlines():
        file, colon, line = line.rpartition(": ")  # with --print-file-name
        symbol, _, rest = line.partition(" ")
        found, _, numbers = rest.partition(" ")
        if found.isupper() and (new := kind(symbol, found)):
            print(f"{file}{colon}{symbol}", new, numbers)
    sys.exit(listing.returncode)


if __name__ == "__main__":
    main()
