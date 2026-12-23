#!/usr/bin/env python3
# Copyright (c) 2026-present, the Zendia developers.
#
# SPDX-License-Identifier: BSD-2-Clause

"""Frees disk space in the repository without making the next build slower.

By default this deletes only build output that no build can use again. Cargo and ninja both record what every file was
built from, so that is looked up, not guessed from file ages:

- Cargo keeps a fingerprint for each compiled unit, which names the fingerprints of the units it was built from. A unit
  is stale once its dependency list, source file or compiler is no longer the current one, and so is everything built on
  top of it. Units that no recent build reaches are stale too.
- Ninja's log lists every file it ever wrote. The ones the current build.ninja does not produce are left over.

Everything that costs build time to get back needs an option of its own.
"""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import re
import shutil
import stat
import subprocess
import sys
import time

from collections import defaultdict
from collections.abc import Iterable
from collections.abc import Iterator
from dataclasses import dataclass
from dataclasses import field
from pathlib import Path

SOURCE_ROOT = Path(__file__).resolve().parents[2]

BUILD_PROCESS_NAMES = {
    "cargo",
    "cargo-clippy",
    "cc1plus",
    "clang",
    "clang++",
    "clippy-driver",
    "cmake",
    "ld.lld",
    "lld",
    "ninja",
    "rustc",
    "rustdoc",
}
CARGO_LOCK_NAMES = (".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock")

UNIT_HASH = re.compile(r"-([0-9a-f]{16})(?:\.|$)")
UNIT_STEM = re.compile(
    r"^(?:run-build-script|build-script|test-integration-test|bench-bench|(?:test-|doc-)?(?:lib|bin|example))-(.+)$"
)
INCREMENTAL_SESSION = re.compile(r"^(s-([0-9a-z]+)-[0-9a-z]+)-([0-9a-z]+)$")
COMPILER_TEMPORARY = re.compile(r"^(?:rustc|rmeta)[A-Za-z0-9]{6}$")

# rustc opens its incremental session this soon after cargo stamps the unit. Seen: 0.02 to 1.5 seconds.
SESSION_START_WINDOW = 5.0


class CleanError(Exception):
    pass


@dataclass
class Group:
    title: str
    paths: list[Path]


@dataclass(eq=False)
class CargoUnit:
    profile_dir: Path
    directory: str
    stem: str
    info: dict
    fingerprint: int | None
    last_used: float
    started: float | None
    files: list[Path] = field(default_factory=list)

    @property
    def package(self) -> str:
        return self.directory.rpartition("-")[0]

    @property
    def hash(self) -> str:
        return self.directory.rpartition("-")[2]

    @property
    def crate(self) -> str:
        match = UNIT_STEM.match(self.stem)
        return (match.group(1) if match else self.stem).replace("-", "_")


def read_unnoticed(path: Path) -> bytes:
    """Reads a file without changing its access time, which is what tells us when cargo last used a unit."""
    try:
        descriptor = os.open(path, os.O_RDONLY | getattr(os, "O_NOATIME", 0))
    except PermissionError:
        descriptor = os.open(path, os.O_RDONLY)
    with os.fdopen(descriptor, "rb") as file:
        return file.read()


def exists(path: Path) -> bool:
    return os.path.lexists(path)


def existing(paths: Iterable[Path]) -> list[Path]:
    return [path for path in paths if exists(path)]


class CargoTarget:
    """The compiled units of one cargo target directory, over all of its profiles and target triples.

    They are read together because a build for another triple uses the build scripts and macros in the host's profile
    directory.
    """

    def __init__(self, root: Path, workspace: Path, source_root: Path, shared: bool = False) -> None:
        self.root = root
        self.workspace = workspace
        self.source_root = source_root
        # With several checkouts building into one directory, "newest" does not mean "current".
        self.shared = shared
        self.units: list[CargoUnit] = []
        self.profile_dirs = [
            path
            for path in (*sorted(root.glob("*")), *sorted(root.glob("*/*")))
            if (path / ".fingerprint").is_dir() and not path.is_symlink()
        ]
        for profile_dir in self.profile_dirs:
            self._read_profile(profile_dir)

        self.by_fingerprint: dict[int, list[CargoUnit]] = defaultdict(list)
        self.libraries: dict[str, list[CargoUnit]] = defaultdict(list)
        for unit in self.units:
            if unit.fingerprint is not None:
                self.by_fingerprint[unit.fingerprint].append(unit)
            if unit.stem.startswith("lib-"):
                self.libraries[unit.crate].append(unit)

    def _read_profile(self, profile_dir: Path) -> None:
        files_by_hash: dict[str, list[Path]] = defaultdict(list)
        for name in ("build", "deps", "examples"):
            directory = profile_dir / name
            if not directory.is_dir():
                continue
            for entry in os.scandir(directory):
                if match := UNIT_HASH.search(entry.name):
                    files_by_hash[match.group(1)].append(Path(entry.path))

        for directory in sorted((profile_dir / ".fingerprint").iterdir()):
            for info_path in directory.glob("*.json"):
                hash_path = info_path.with_suffix("")
                try:
                    info = json.loads(read_unnoticed(info_path))
                    # Cargo empties this file when it starts to build a unit, so a failed build leaves it empty.
                    fingerprint = read_unnoticed(hash_path).decode().strip()
                    status = hash_path.stat()
                except (OSError, ValueError):
                    continue
                if not isinstance(info, dict) or not isinstance(info.get("deps"), list):
                    raise CleanError(f"{info_path}: this cargo version writes fingerprints this script cannot read")
                stamp = directory / "invoked.timestamp"
                started = stamp.stat().st_mtime if stamp.exists() else None
                self.units.append(
                    CargoUnit(
                        profile_dir=profile_dir,
                        directory=directory.name,
                        stem=hash_path.name,
                        info=info,
                        fingerprint=int.from_bytes(bytes.fromhex(fingerprint), "little") if fingerprint else None,
                        last_used=max(status.st_atime, status.st_mtime, started or 0),
                        started=started,
                        files=[directory, *files_by_hash[directory.name.rpartition("-")[2]]],
                    )
                )

    def dependencies(self, unit: CargoUnit, unusable: set[CargoUnit]) -> Iterator[CargoUnit]:
        for _, name, _, fingerprint in unit.info["deps"]:
            if found := self.by_fingerprint.get(fingerprint):
                yield from found
            else:
                # The dependency was rebuilt after this unit, so this does not say which one it is now. Take every one
                # it could be.
                yield from (library for library in self.libraries.get(name, ()) if library not in unusable)

    def source_path(self, unit: CargoUnit) -> Path | None:
        """The crate's root source file, or None when rustc's list of sources is missing."""
        for path in unit.files:
            lists = [path] if path.suffix == ".d" else sorted(path.glob("*.d")) if path.parent.name == "build" else []
            for dependency_list in lists:
                first_line = read_unnoticed(dependency_list).decode(errors="replace").partition("\n")[0]
                sources = re.split(r"(?<!\\) ", first_line.partition(": ")[2])
                if sources[0]:
                    return self.workspace / sources[0].replace("\\ ", " ")
        return None

    def is_ours(self, unit: CargoUnit) -> bool:
        source = self.source_path(unit)
        return source is not None and source.is_relative_to(self.source_root)

    def outdated_units(self) -> set[CargoUnit]:
        """Units whose own inputs changed in a way that gives the next build a new unit instead of this one."""
        if not self.units:
            return set()
        by_age = sorted(self.units, key=lambda unit: unit.started or 0, reverse=True)
        rustc = by_age[0].info.get("rustc")
        outdated = {unit for unit in self.units if unit.info.get("rustc") != rustc}
        if self.shared:
            return outdated

        current_dependencies: dict[tuple, list] = {}
        for unit in by_age:
            if unit in outdated:
                continue
            source = self.source_path(unit)
            if source is not None and source.is_relative_to(self.source_root) and not source.exists():
                outdated.add(unit)
                continue
            # Cargo leaves the features out of these, so two valid ones can look the same but differ in dependencies.
            if unit.stem.startswith("run-build-script-"):
                continue
            key = (
                unit.profile_dir,
                unit.package,
                unit.stem,
                *(str(unit.info.get(name)) for name in ("path", "target", "profile", "features", "rustflags")),
                *(str(unit.info.get(name)) for name in ("config", "compile_kind")),
            )
            dependencies = sorted((package, name) for package, name, _, _ in unit.info["deps"])
            if current_dependencies.setdefault(key, dependencies) != dependencies:
                outdated.add(unit)
        return outdated

    def _is_linked_outside(self, unit: CargoUnit, installed: set[tuple[int, int]]) -> bool:
        return any(
            (status.st_dev, status.st_ino) in installed
            for status in (path.lstat() for path in unit.files if path.parent.name == "deps")
        )

    def stale_units(self, keep_since: float) -> set[CargoUnit]:
        dependents: dict[CargoUnit, set[CargoUnit]] = defaultdict(set)
        for unit in self.units:
            for _, _, _, fingerprint in unit.info["deps"]:
                for dependency in self.by_fingerprint.get(fingerprint, ()):
                    dependents[dependency].add(unit)

        unusable: set[CargoUnit] = set()
        pending = list(self.outdated_units())
        while pending:
            unit = pending.pop()
            if unit not in unusable:
                unusable.add(unit)
                pending.extend(dependents[unit])

        # The programs next to deps/ are hard links to the ones inside it.
        installed = {
            (status.st_dev, status.st_ino)
            for profile_dir in self.profile_dirs
            for status in (entry.stat(follow_symlinks=False) for entry in os.scandir(profile_dir))
            if stat.S_ISREG(status.st_mode)
        }
        kept: set[CargoUnit] = set()
        newest_of: set[tuple] = set()
        for unit in sorted(self.units, key=lambda unit: unit.last_used, reverse=True):
            is_root = not dependents[unit]
            # An unusable root goes, but the units under it that still work are worth keeping for its replacement.
            if is_root and unit.last_used >= keep_since:
                kept.add(unit)
            if unit in unusable:
                continue
            if is_root and self._is_linked_outside(unit, installed):
                kept.add(unit)
            if not self.is_ours(unit):
                continue
            variant = (unit.profile_dir, unit.package, unit.stem, unit.info.get("path"), unit.info.get("profile"))
            if variant not in newest_of:
                newest_of.add(variant)
                kept.add(unit)

        reached: set[CargoUnit] = set()
        pending = list(kept)
        while pending:
            unit = pending.pop()
            if unit not in reached:
                reached.add(unit)
                pending.extend(self.dependencies(unit, unusable))
        return {unit for unit in self.units if unit in unusable or unit not in reached}

    def stale_incremental(self, stale: set[CargoUnit], keep_since: float) -> tuple[list[Path], list[Path]]:
        """Incremental caches that belong to stale units, and older sessions inside the caches that stay."""
        caches: list[Path] = []
        sessions: list[Path] = []
        by_crate: dict[tuple[Path, str], list[CargoUnit]] = defaultdict(list)
        for unit in self.units:
            if unit.started is not None:
                by_crate[unit.profile_dir, unit.crate].append(unit)

        for profile_dir in self.profile_dirs:
            for cache in sorted((profile_dir / "incremental").glob("*-*")):
                finished: list[tuple[float, str]] = []
                working: list[str] = []
                for name in os.listdir(cache):
                    if match := INCREMENTAL_SESSION.match(name):
                        if match.group(3) == "working":
                            working.append(name)
                        else:
                            finished.append((int(match.group(2), 36) / 1_000_000, name))
                if not finished:
                    if cache.stat().st_mtime < keep_since:
                        caches.append(cache)
                    continue

                finished.sort()
                newest = finished[-1][0]
                candidates = by_crate[profile_dir, cache.name.rpartition("-")[0]]
                owners = [unit for unit in candidates if -0.1 <= newest - unit.started <= SESSION_START_WINDOW]
                if not owners:
                    # A unit that fails to compile leaves no new session, so this may be the cache it continues from.
                    owners = [unit for unit in candidates if unit.fingerprint is None]
                if owners and all(unit in stale for unit in owners) or not owners and newest < keep_since:
                    caches.append(cache)
                    continue
                # rustc continues from the newest finished session only.
                for name in [*(name for _, name in finished[:-1]), *working]:
                    lock = cache / f"{name.rpartition('-')[0]}.lock"
                    sessions.extend(existing([cache / name, lock]))
        return caches, sessions

    def compiler_temporaries(self) -> list[Path]:
        return [
            Path(entry.path)
            for profile_dir in self.profile_dirs
            if (profile_dir / "deps").is_dir()
            for entry in os.scandir(profile_dir / "deps")
            if COMPILER_TEMPORARY.match(entry.name) and entry.is_dir(follow_symlinks=False)
        ]


def cargo_targets(source_root: Path, shared: bool) -> list[CargoTarget]:
    targets = [CargoTarget(source_root / "Zendia/target", source_root / "Zendia", source_root, shared)]
    # CMake builds the engine's Rust crates here, one target directory per group of crates.
    for root in sorted((source_root / "Build").glob("*/cargo/*")):
        targets.append(CargoTarget(root, source_root, source_root, shared))
    return [target for target in targets if target.profile_dirs]


def ninja_leftovers(source_root: Path) -> list[Path]:
    ninja = shutil.which("ninja")
    leftovers: list[Path] = []
    for build_file in sorted((source_root / "Build").glob("*/build.ninja")) if ninja else ():
        build_dir = build_file.parent
        # -n has to come before -t. After the tool name ninja ignores it and deletes the files.
        command = [ninja, "-n", "-v", "-t", "cleandead"]
        result = subprocess.run(command, cwd=build_dir, capture_output=True, text=True)
        if result.returncode != 0:
            print(f"Note: ninja could not list leftovers in {build_dir}: {result.stderr.strip()}", file=sys.stderr)
            continue
        for name in re.findall(r"^Remove (.+)$", result.stdout, re.MULTILINE):
            path = Path(os.path.normpath(build_dir / name))
            if path.is_relative_to(build_dir) and exists(path) and (path.is_symlink() or not path.is_dir()):
                leftovers.append(path)
    return leftovers


def unused_python_environments(source_root: Path) -> list[Path]:
    build_files = sorted((source_root / "Build").glob("*/build.ninja"))
    if not build_files:
        return []
    used = {name for file in build_files for name in re.findall(r"Build/venv/([0-9a-f]+)", file.read_text())}
    if not used:
        return []
    entries = sorted((source_root / "Build/venv").glob("*"))
    return [path for path in entries if path.name.removesuffix(".lock") not in used]


def python_caches(source_root: Path) -> list[Path]:
    caches: list[Path] = []
    skipped = {source_root / ".git", source_root / "Build", source_root / "Zendia/target"}
    for directory, names, _ in os.walk(source_root):
        if "__pycache__" in names:
            caches.append(Path(directory, "__pycache__"))
        names[:] = [name for name in names if name != "__pycache__" and Path(directory, name) not in skipped]
    return caches


def stale_groups(source_root: Path, targets: list[CargoTarget], keep_since: float) -> list[Group]:
    groups: list[Group] = []
    for target in targets:
        name = target.root.relative_to(source_root)
        stale = target.stale_units(keep_since)
        caches, sessions = target.stale_incremental(stale, keep_since)
        # Fingerprints first: if this is interrupted, cargo must not find one that vouches for a deleted file.
        files = sorted(
            {path for unit in stale for path in unit.files}, key=lambda path: path.parent.name != ".fingerprint"
        )
        groups.append(Group(f"{name}: {len(stale)} of {len(target.units)} compiled units", files))
        groups.append(Group(f"{name}: incremental caches of old units", caches))
        groups.append(Group(f"{name}: old sessions in current incremental caches", sessions))
        groups.append(Group(f"{name}: compiler temporaries", target.compiler_temporaries()))

    vcpkg = source_root.glob("Build/vcpkg-*")
    qa = source_root / ".rport/qa-harness"
    groups += [
        Group("Build: files the C++ build no longer makes", ninja_leftovers(source_root)),
        Group("Build/venv: Python environments no build uses", unused_python_environments(source_root)),
        Group("vcpkg: leftovers of installed ports", [d / n for d in vcpkg for n in ("buildtrees", "packages")]),
        Group("Build/dist: unpacked package", [source_root / "Build/dist/Zendia"]),
        Group("Zendia/target/tmp: test scratch files", [source_root / "Zendia/target/tmp"]),
        Group(
            ".rport: QA logs, screenshots and profiles",
            [
                source_root / ".rport/logs",
                *(qa / name for name in ("bin", "shots")),
                *qa.glob("home-*"),
                *qa.glob("*.log"),
            ],
        ),
        Group("Python bytecode", python_caches(source_root)),
    ]
    return groups


@dataclass
class Option:
    flag: str
    cost: str
    paths: list[Path]


def costly_options(source_root: Path) -> list[Option]:
    target = source_root / "Zendia/target"
    release = target / "release"
    build = source_root / "Build"
    debug = [target / "debug"]
    package_suffixes = ("tar.gz", "exe", "msi", "AppImage")
    options = [
        Option("--debug", "the next cargo test, check or clippy compiles every crate again", debug),
        Option(
            "--intermediates",
            "every next build compiles all Rust code again; built programs stay",
            [
                *debug,
                *(path for path in target.glob("*") if path.is_dir() and path != release and path.name != "tmp"),
                *(release / name for name in (".fingerprint", "build", "deps", "examples", "incremental")),
                *release.glob("*.rlib"),
                *release.glob("*.d"),
                *build.glob("*/cargo"),
                *build.glob("*/vcpkg-deps"),
                *build.glob("*/Tests"),
                build / "release-windows",
                build / "win-cross",
            ],
        ),
        Option(
            "--caches",
            "dependencies are downloaded again, and compiled again when one changes (hours)",
            [
                build / "caches",
                *build.glob("vcpkg-*/downloads"),
            ],
        ),
        Option(
            "--dist",
            "the installers in Build/dist have to be packaged again",
            [
                path
                for suffix in package_suffixes
                for pattern in (f"*.{suffix}", f"*.{suffix}.sha256")
                for path in (build / "dist").glob(pattern)
            ],
        ),
        Option("--all", "everything is built from nothing (hours)", [build, target]),
    ]
    for option in options:
        option.paths = existing(option.paths)
    return options


def without_nested(paths: Iterable[Path]) -> list[Path]:
    unique = list(dict.fromkeys(paths))
    chosen = set(unique)
    return [path for path in unique if chosen.isdisjoint(path.parents)]


def freed_bytes(paths: Iterable[Path]) -> int:
    """What deleting these paths frees. A file with a hard link elsewhere frees nothing."""
    seen: dict[tuple[int, int], list[int]] = {}

    def add(status: os.stat_result) -> None:
        entry = seen.setdefault((status.st_dev, status.st_ino), [0, status.st_nlink, status.st_blocks * 512])
        entry[0] += 1

    for path in without_nested(paths):
        status = path.lstat()
        if not stat.S_ISDIR(status.st_mode):
            add(status)
            continue
        directories = [path]
        while directories:
            with os.scandir(directories.pop()) as entries:
                for entry in entries:
                    if entry.is_dir(follow_symlinks=False):
                        directories.append(Path(entry.path))
                    else:
                        add(entry.stat(follow_symlinks=False))
    return sum(size for links, total_links, size in seen.values() if links >= total_links)


def format_size(size: float) -> str:
    for unit in ("B", "KB", "MB"):
        if size < 1024:
            return f"{size:.0f} {unit}"
        size /= 1024
    return f"{size:.1f} GB"


def running_processes(source_root: Path) -> tuple[list[str], list[str]]:
    building: list[str] = []
    running: list[str] = []
    for directory in Path("/proc").glob("[0-9]*"):
        try:
            name = (directory / "comm").read_text().strip()
            executable = os.readlink(directory / "exe")
            if name in BUILD_PROCESS_NAMES:
                working_directory = Path(os.readlink(directory / "cwd"))
                command = (directory / "cmdline").read_bytes().decode(errors="replace")
                if working_directory.is_relative_to(source_root) or str(source_root) in command:
                    building.append(f"{directory.name} ({name})")
        except OSError:
            continue
        if any(Path(executable).is_relative_to(source_root / name) for name in ("Build", "Zendia/target")):
            running.append(f"{directory.name} ({name})")
    return building, running


def lock_cargo(targets: list[CargoTarget]) -> list[int]:
    """Holds cargo's own locks, so that a build started meanwhile waits instead of using files being deleted."""
    descriptors: list[int] = []
    for target in targets:
        for path in existing(profile_dir / name for profile_dir in target.profile_dirs for name in CARGO_LOCK_NAMES):
            descriptor = os.open(path, os.O_RDWR)
            descriptors.append(descriptor)
            try:
                fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise CleanError(f"cargo is using {target.root} right now") from None
    return descriptors


def delete(path: Path) -> None:
    if path.is_dir() and not path.is_symlink():
        shutil.rmtree(path)
    else:
        path.unlink(missing_ok=True)


def shares_target_directory(source_root: Path) -> bool:
    result = subprocess.run(["git", "worktree", "list", "--porcelain"], cwd=source_root, capture_output=True, text=True)
    return result.stdout.count("worktree ") > 1


def parse_arguments(arguments: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="Zendia/Meta/clean-storage.sh",
        description="Delete build output that no build can use again. The next build is as fast as before.",
    )
    parser.add_argument("-n", "--dry-run", action="store_true", help="show what would be deleted, delete nothing")
    parser.add_argument("-v", "--verbose", action="store_true", help="also list every path")
    parser.add_argument("-y", "--yes", action="store_true", help="do not ask for confirmation")
    parser.add_argument("--force", action="store_true", help="go on while a build or, with --all, Zendia is running")
    parser.add_argument(
        "--keep-days",
        type=float,
        default=3,
        metavar="N",
        help=(
            "keep every build variant used in the last N days (default: %(default)s); "
            "0 keeps only the newest variant of each program and test"
        ),
    )
    costly = parser.add_argument_group("also delete things that cost build time to get back")
    costly.add_argument("--debug", action="store_true", help="all of Zendia/target/debug")
    costly.add_argument("--intermediates", action="store_true", help="all compiled Rust code, but not the programs")
    costly.add_argument("--caches", action="store_true", help="downloads and prebuilt dependencies of the C++ build")
    costly.add_argument("--dist", action="store_true", help="finished installers in Build/dist")
    costly.add_argument("--all", "--deep", action="store_true", help="all of Build/ and Zendia/target/")
    return parser.parse_args(arguments)


def print_groups(groups: list[Group], verbose: bool) -> None:
    for group in groups:
        print(f"  {format_size(freed_bytes(group.paths)):>8}  {group.title}")
        for path in group.paths if verbose else ():
            print(f"            {path.relative_to(SOURCE_ROOT)}")


def clean(args: argparse.Namespace) -> None:
    building, running = running_processes(SOURCE_ROOT)
    blocked = args.force or args.dry_run
    if building:
        print(f"A build is running: {', '.join(building)}", file=sys.stderr)
        if not blocked:
            raise CleanError("wait for the build to finish, or pass --force")
    if running and args.all:
        print(f"Zendia is running from this build: {', '.join(running)}", file=sys.stderr)
        if not blocked:
            raise CleanError("close it before --all, or pass --force")

    targets = cargo_targets(SOURCE_ROOT, shares_target_directory(SOURCE_ROOT))
    locks = [] if blocked else lock_cargo(targets)
    try:
        options = costly_options(SOURCE_ROOT)
        chosen = [option for option in options if getattr(args, option.flag.removeprefix("--"))]
        groups = [Group(f"{option.flag}: {option.cost}", option.paths) for option in chosen]
        covered = {path for option in chosen for path in option.paths}
        for group in stale_groups(SOURCE_ROOT, targets, time.time() - args.keep_days * 86400):
            paths = [path for path in existing(group.paths) if covered.isdisjoint((path, *path.parents))]
            groups.append(Group(group.title, paths))
        groups = [group for group in groups if freed_bytes(group.paths) > 0]
        paths = without_nested(path for group in groups for path in group.paths)
        total = freed_bytes(paths)

        if groups:
            print("To delete:")
            print_groups(groups, args.verbose)
            print(f"  {format_size(total):>8}  in total")
        else:
            print("Nothing to delete.")

        others = [(freed_bytes([*paths, *option.paths]) - total, option) for option in options if option not in chosen]
        if any(size > 0 for size, _ in others):
            print("\nKept, because it costs build time to get back:")
            for size, option in others:
                if size > 0:
                    print(f"  {format_size(size):>8}  {option.flag}: {option.cost}")
        print(f"\nFree now: {format_size(shutil.disk_usage(SOURCE_ROOT).free)}")

        if args.dry_run:
            print("Dry run: nothing was deleted.")
            return
        if not paths:
            return
        if not args.yes:
            if not sys.stdin.isatty():
                raise CleanError("pass --yes to delete without a terminal to ask on, or --dry-run to look")
            if input("Delete these files? [y/N] ").strip().lower() not in ("y", "yes"):
                print("Nothing was deleted.")
                return
        for path in paths:
            delete(path)
        print(f"Free after: {format_size(shutil.disk_usage(SOURCE_ROOT).free)}")
    finally:
        for descriptor in locks:
            os.close(descriptor)


def main(arguments: list[str] | None = None) -> int:
    try:
        clean(parse_arguments(arguments))
    except CleanError as error:
        print(f"Error: {error}.", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
