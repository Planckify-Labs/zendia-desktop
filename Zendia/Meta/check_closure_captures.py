#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Finds Rust closures that outlive what they use, because they copied a field out of its owner.

Since Rust 2021 a `move` closure captures only the fields it reads, and copies the ones that are `Copy`. When the owner
frees something as it is dropped, the closure does not keep it alive:

    let context = CppCallbackContext { context, destroy };
    Rc::new(move || unsafe { invoke(context.context) })     // `context` is dropped here, and the pointer dangles.
    Rc::new(move || unsafe { invoke(context.get()) })       // Calling a method takes the whole owner.

The compiler accepts the first one, and it often seems to work, as freed memory tends to keep its contents for a while.
It crashed tabs that played protected music for days. Our lints cannot see it either, so this check looks for it in all
Rust code of the repository, upstream's too:

    Zendia/Meta/check_closure_captures.py [FOLDER...]

It takes seconds and needs no build. `merge-upstream.sh`, `zendia.py build`, `check` and `check-engine`, and the release
builds for Linux and Windows run it. It reads the text of the code, so it knows the types of variables that are made with
`Type { .. }`, `Type(..)` or `Type::name(..)`, or are declared with their type, and not those that a macro or another
function hands over.
"""

from __future__ import annotations

import os
import re
import sys

from bisect import bisect_right
from collections import defaultdict
from concurrent.futures import ProcessPoolExecutor
from dataclasses import dataclass
from dataclasses import field
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SKIPPED_FOLDERS = {"target", "Build", "node_modules", ".git"}

# Comments and literals, which are blanked out so that offsets and lines stay.
NOISE = re.compile(
    r"""//[^\n]* | /\*.*?\*/ | b?r(?P<hashes>\#*)".*?"(?P=hashes) | b?"(?:[^"\\]|\\.)*" | b?'(?:[^'\\\n]|\\[^\n][^'\n]*)'""",
    re.VERBOSE | re.DOTALL,
)
STRUCT = re.compile(r"\bstruct\s+(\w+)")
DROP = re.compile(r"\bDrop\s+for\s+(?:\w+::)*(\w+)")
COPY = re.compile(
    r"#\[derive\([^)]*\bCopy\b[^)]*\)\](?:\s*#\[[^\]]*\])*\s*(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|union)\s+(\w+)"
)
ALIAS = re.compile(r"\btype\s+(\w+)\s*=\s*([^;]+);")
CLOSURE = re.compile(r"\bmove\s*(\||\{)")
FUNCTION = re.compile(r"\bfn\s+\w+")
IMPL = re.compile(r"\bimpl\b([^;{}]*)\{")
COPY_TYPE = re.compile(
    r"""\*\s*(?:const|mut)\b | &(?!\s*(?:'\w+\s+)?mut\b) | (?:unsafe\s+)?(?:extern\s+)?fn\s*\( |
    (?:\w+::)*NonNull\s*< | (?:[iu](?:8|16|32|64|128|size)|f32|f64|bool|char|c_\w+)\s*$""",
    re.VERBOSE,
)
CLOSING = {"{": "}", "(": ")", "[": "]"}


@dataclass
class Struct:
    file: Path
    fields: dict[str, str]


@dataclass
class Code:
    path: Path
    text: str
    structs: dict[str, Struct] = field(default_factory=dict)
    drops: list[str] = field(default_factory=list)
    copies: list[str] = field(default_factory=list)
    aliases: dict[str, str] = field(default_factory=dict)
    closures: list[tuple[int, int]] = field(default_factory=list)
    # Where each block starts and ends, by its start.
    blocks: list[tuple[int, int]] = field(default_factory=list)


@dataclass(frozen=True)
class Finding:
    path: Path
    line: int
    variable: str
    used: str
    owner: str

    def __str__(self) -> str:
        return (
            f"{self.path}:{self.line}: this closure only copies `{self.used}`, so `{self.variable}` does not live as long"
            f" as it, and `{self.owner}` frees what it owns too early"
        )


def without_noise(text: str) -> str:
    return NOISE.sub(lambda match: re.sub(r"[^\n]", " ", match[0]), text)


def end_of_group(text: str, start: int) -> int:
    """Where the bracket at `start` is closed."""
    depth = 0
    for match in re.compile(r"[{}()\[\]]").finditer(text, start):
        depth += 1 if match[0] in CLOSING else -1
        if not depth:
            return match.start()
    return len(text)


def split_list(text: str) -> list[str]:
    """The parts between the commas that are in no brackets."""
    parts, depth, start = [], 0, 0
    for index, char in enumerate(text):
        if char in "{([<":
            depth += 1
        elif char in "})]" or (char == ">" and text[index - 1] not in "-="):
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(text[start:index])
            start = index + 1
    return [part.strip() for part in [*parts, text[start:]] if part.strip()]


def after_generics(text: str, start: int) -> int:
    depth = 0
    for index in range(start, len(text)):
        char = text[index]
        if char == "<":
            depth += 1
        elif char == ">" and text[index - 1] not in "-=":
            depth -= 1
        elif depth == 0 and char in "{(;":
            return index
    return len(text)


def read_struct(text: str, name_end: int) -> dict[str, str]:
    start = after_generics(text, name_end)
    if start >= len(text) or text[start] == ";":
        return {}
    parts = split_list(text[start + 1 : end_of_group(text, start)])
    parts = [re.sub(r"^(?:#\[[^\]]*\]\s*)*(?:pub(?:\s*\([^)]*\))?\s+)?", "", part) for part in parts]
    if text[start] == "(":
        return {str(index): part for index, part in enumerate(parts)}
    return {name.strip(): type_.strip() for name, colon, type_ in (part.partition(":") for part in parts) if colon}


def type_name(type_: str) -> str:
    match = re.match(r"(?:\w+::)*(\w+)", type_)
    return match[1] if match else ""


def find_blocks(text: str) -> list[tuple[int, int]]:
    blocks, open_ = [], []
    for match in re.finditer(r"[{}]", text):
        if match[0] == "{":
            open_.append(match.start())
        elif open_:
            blocks.append((open_.pop(), match.start()))
    return sorted(blocks)


def read_code(path: Path, text: str) -> Code:
    code = Code(path, without_noise(text))
    for match in STRUCT.finditer(code.text):
        code.structs[match[1]] = Struct(path, read_struct(code.text, match.end()))
    code.drops = DROP.findall(code.text)
    code.copies = COPY.findall(code.text)
    code.aliases = {name: type_.strip() for name, type_ in ALIAS.findall(code.text)}
    code.closures = [(match.start(), match.start(1)) for match in CLOSURE.finditer(code.text)]
    if code.closures:
        code.blocks = find_blocks(code.text)
    else:
        code.text = ""  # Nothing looks at it again.
    return code


def read_file(path: Path) -> Code:
    shown = path.relative_to(REPO) if path.is_relative_to(REPO) else path
    return read_code(shown, path.read_text(errors="replace"))


class Checker:
    def __init__(self, files: list[Code]):
        self.files = files
        self.structs: dict[str, list[Struct]] = defaultdict(list)
        self.drops: set[str] = set()
        self.copies: set[str] = set()
        self.aliases: dict[str, str] = {}
        for code in self.files:
            for name, struct in code.structs.items():
                self.structs[name].append(struct)
            self.drops.update(code.drops)
            self.copies.update(code.copies)
            self.aliases.update(code.aliases)
        self.copies -= self.drops
        self.watched = self.types_that_hold_a_drop()

    def types_that_hold_a_drop(self) -> set[str]:
        watched = set(self.drops)
        while True:
            more = {
                name
                for name, structs in self.structs.items()
                if name not in watched and any(type_name(t) in watched for s in structs for t in s.fields.values())
            }
            if not more:
                return watched
            watched |= more

    def is_copy(self, type_: str) -> bool:
        if option := re.fullmatch(r"(?:\w+::)*Option\s*<(.*)>", type_, re.DOTALL):
            return self.is_copy(option[1].strip())
        if COPY_TYPE.match(type_):
            return True
        name = type_name(type_)
        alias = self.aliases.get(name, "")
        return name in self.copies or bool(alias and COPY_TYPE.match(alias))

    def fields_of(self, name: str, code: Code) -> dict[str, str]:
        """The fields of a struct; the nearest one, as different files have structs of the same name."""
        candidates = [code.structs[name]] if name in code.structs else self.structs.get(name, [])

        def distance(struct: Struct) -> int:
            shared = 0
            for a, b in zip(struct.file.parts, code.path.parts):
                if a != b:
                    break
                shared += 1
            return -shared

        return min(candidates, key=distance).fields if candidates else {}

    def check(self) -> list[Finding]:
        findings = []
        for code in self.files:
            for start, opening in code.closures:
                findings += self.check_closure(code, start, opening)
        return sorted(set(findings), key=lambda finding: (str(finding.path), finding.line))

    def body_of(self, text: str, opening: int) -> tuple[str, int, int]:
        """The parameters of a closure, and where its body starts and ends."""
        if text[opening] == "{":
            return "", opening, end_of_group(text, opening)
        parameters_end = text.index("|", opening + 1)
        start = parameters_end + 1
        if arrow := re.compile(r"\s*->[^{]*").match(text, start):
            start = arrow.end()
        while start < len(text) and text[start].isspace():
            start += 1
        depth = 0
        for index in range(start, len(text)):
            char = text[index]
            if char in CLOSING:
                depth += 1
            elif char in "})]":
                depth -= 1
                if depth < 0 or (depth == 0 and text[start] == "{"):
                    return text[opening + 1 : parameters_end], start, index + (depth == 0)
            elif depth == 0 and char in ",;":
                return text[opening + 1 : parameters_end], start, index
        return text[opening + 1 : parameters_end], start, len(text)

    def check_closure(self, code: Code, position: int, opening: int) -> list[Finding]:
        parameters, start, end = self.body_of(code.text, opening)
        body = code.text[start:end]
        findings = []
        for name in dict.fromkeys(re.findall(r"(?<![\w.])([a-z_]\w*)\s*\.\s*\w+", body)):
            if re.search(rf"\b{name}\b", parameters):
                continue
            type_ = self.type_of(code, name, position)
            if type_ not in self.watched:
                continue
            if copied := self.copied_field(code, body, name, type_):
                line = code.text.count("\n", 0, start + copied[0]) + 1
                findings.append(Finding(code.path, line, name, copied[1], copied[2]))
        return findings

    def copied_field(self, code: Code, body: str, name: str, type_: str) -> tuple[int, str, str] | None:
        """The first field the closure copies out of an owner it does not take along."""
        kept: set[str] = set()
        copied: list[tuple[int, str, str, str]] = []
        for use in re.finditer(
            rf"(?<![\w.])(?<!::){name}\b(?!\s*:(?!:))((?:\s*\.\s*\w+)*)(\s*(?:::<[^>]*>)?\s*\()?", body
        ):
            path = re.findall(r"\w+", use[1])
            if use[2] and path:
                path.pop()  # A method, which takes what it is called on.
            owner, owner_path, holder, holder_path = type_, name, None, ""
            for part in path:
                if owner in self.drops and holder is None:
                    holder, holder_path = owner, owner_path
                field_type = self.fields_of(owner, code).get(part)
                owner_path += "." + part
                if field_type is None:
                    break
                if self.is_copy(field_type):
                    if holder:
                        copied.append((use.start(), owner_path, holder, holder_path))
                    break
                owner = type_name(field_type)
            else:
                # What is not copied is moved, and out of a type with a destructor only the whole can be moved.
                kept.add(holder_path or owner_path)
                continue
            if not copied or copied[-1][0] != use.start():
                kept.add(holder_path or owner_path)
        for position, path, holder, holder_path in copied:
            if not any(holder_path == k or holder_path.startswith(k + ".") for k in kept):
                return position, path, holder
        return None

    def type_of(self, code: Code, name: str, position: int) -> str:
        """The type of the variable that `name` stands for at `position`, or nothing when the text does not tell."""
        text = code.text
        enclosing = [block for block in code.blocks[: bisect_right(code.blocks, (position, 0))] if block[1] > position]
        for block_start, _ in reversed(enclosing):
            bindings = [
                match
                for match in re.compile(rf"\blet\b([^=;{{}}]*\b{name}\b[^=;]*)=(?!=)").finditer(
                    text, block_start, position
                )
                if self.innermost_block(code, match.start()) == block_start
                and self.end_of_statement(text, match.end()) <= position
            ]
            if bindings:
                pattern = re.fullmatch(rf"\s*(?:mut\s+)?{name}\s*(?::(.*))?", bindings[-1][1], re.DOTALL)
                if not pattern:
                    return ""
                return type_name(pattern[1].strip()) if pattern[1] else self.type_of_value(text, bindings[-1].end())
            header = self.header_of(text, block_start)
            if FUNCTION.search(header):
                return self.type_of_parameter(code, header, name, block_start)
            # A match arm, a loop, an `if let` or a closure that names something the same.
            if re.search(rf"(?:\blet\b|\bfor\b|\||=>).*\b{name}\b|\b{name}\b[^;]*=>", header, re.DOTALL):
                return ""
        return ""

    @staticmethod
    def innermost_block(code: Code, position: int) -> int:
        for start, end in reversed(code.blocks[: bisect_right(code.blocks, (position, 0))]):
            if end > position:
                return start
        return -1

    @staticmethod
    def end_of_statement(text: str, start: int) -> int:
        depth = 0
        for match in re.compile(r"[{}()\[\];]").finditer(text, start):
            if match[0] == ";":
                if depth == 0:
                    return match.start()
            else:
                depth += 1 if match[0] in CLOSING else -1
                if depth < 0:
                    return match.start()
        return len(text)

    @staticmethod
    def header_of(text: str, block_start: int) -> str:
        """What stands before a block, from the end of the statement or block before it."""
        depth, index = 0, block_start - 1
        while index >= 0:
            char = text[index]
            if char in ")]":
                depth += 1
            elif char in "([":
                if depth == 0:
                    break
                depth -= 1
            elif char in "{};" and depth == 0:
                break
            index -= 1
        return text[index + 1 : block_start]

    def type_of_parameter(self, code: Code, header: str, name: str, block_start: int) -> str:
        function = FUNCTION.search(header)
        start = after_generics(header, function.end())
        parameters = split_list(header[start + 1 : end_of_group(header, start)])
        for parameter in parameters:
            if name == "self" and re.fullmatch(r"(?:mut\s+)?self", parameter):
                for impl in reversed(list(IMPL.finditer(code.text, 0, block_start))):
                    if end_of_group(code.text, impl.end() - 1) > block_start:
                        target = re.sub(r"^\s*<(?:[^<>]|<[^<>]*>)*>", "", impl[1]).split(" for ")[-1]
                        return type_name(target.strip())
            elif declared := re.fullmatch(rf"(?:mut\s+)?{name}\s*:(.*)", parameter, re.DOTALL):
                return type_name(declared[1].strip())
        return ""

    @staticmethod
    def type_of_value(text: str, start: int) -> str:
        value = re.compile(r"\s*(?:unsafe\s*\{\s*)?((?:\w+::)*)(\w+)\s*(?:::<[^;]*?>\s*)?([{(])").match(text, start)
        if not value:
            return ""
        # `Type { .. }` and `Type(..)`, or `Type::name(..)`.
        if value[2][0].isupper():
            return value[2]
        path = [part for part in value[1].split("::") if part]
        return path[-1] if value[3] == "(" and path and path[-1][0].isupper() else ""


def rust_files(roots: list[Path]) -> list[Path]:
    files = []
    for root in roots:
        for folder, folders, names in os.walk(root):
            folders[:] = [name for name in folders if name not in SKIPPED_FOLDERS and not name.startswith(".")]
            files += [Path(folder, name) for name in names if name.endswith(".rs")]
    return sorted(files)


def main() -> int:
    # Zendia's extension host is a repository next to this one.
    default = [path for path in (REPO, REPO.parent / "cgx-webext") if path.is_dir()]
    files = rust_files([Path(argument).resolve() for argument in sys.argv[1:]] or default)
    if not files:
        print("There is no Rust code to check here.")
        return 1
    with ProcessPoolExecutor(min(8, os.cpu_count() or 1)) as pool:
        codes = list(pool.map(read_file, files, chunksize=50))
    findings = Checker(codes).check()
    for finding in findings:
        print(finding)
    if findings:
        print("Call a method of the owner in the closure instead of reading its field: that keeps all of it alive.")
        print("Zendia/Meta/check_closure_captures.py explains why.")
        return 1
    print(f"Closures keep what they use alive ({len(files)} Rust files).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
